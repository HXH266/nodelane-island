//! 插件包并行下载，商店线程串行复核并写入安装记录。
mod assets;
mod release;
mod source;
#[cfg(test)]
mod tests;

use crate::config_writer::{ConfigEdit, ConfigWriter, read_file, update_file};
use anyhow::{Context, Result, ensure};
use island::feed::{self, Feed};
use island_core::{
    prefs::store::{
        Action, Catalog, DEFAULT_AUTO_UPDATE, DEFAULT_SHOW_SCREENSHOTS, HistoryEntry, Item, Sort,
        Source, Status,
    },
    stage::Input,
};
use island_script::{
    PluginRouter, Supervisor,
    managed::{self, Mode, Record},
    package,
};
use release::{Candidate, select};
use source::Origin;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use toml::{Table, Value};

const CHECK_INTERVAL: Duration = Duration::from_secs(30 * 60);
const QUEUE_LIMIT: usize = 64;
// 每个包最多 64 MiB，商店消费结果后才释放并发名额，避免积压整包内存。
const DOWNLOAD_LIMIT: usize = 2;
const AUTO_UPDATE: &str = "plugin_auto_update";
const EXCLUDED: &str = "plugin_auto_update_excluded";
const SHOW_SCREENSHOTS: &str = "store_show_screenshots";
const IMPORT_CHANGED: &str = "安装记录已变化，请重新导入";

#[derive(PartialEq)]
struct Preferences {
    auto_update: Option<bool>,
    excluded: BTreeSet<String>,
    show_screenshots: bool,
}

impl Preferences {
    fn read(values: &Table) -> Self {
        // 总开关类型错误时停止自动安装；例外逐项读取，互不影响。
        Self {
            auto_update: values
                .get(AUTO_UPDATE)
                .map_or(Some(DEFAULT_AUTO_UPDATE), Value::as_bool),
            excluded: values
                .get(EXCLUDED)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|id| package::validate_id(id).is_ok())
                .map(str::to_owned)
                .collect(),
            show_screenshots: values
                .get(SHOW_SCREENSHOTS)
                .and_then(Value::as_bool)
                .unwrap_or(DEFAULT_SHOW_SCREENSHOTS),
        }
    }

    fn allows(&self, id: &str) -> bool {
        self.auto_update == Some(true) && !self.excluded.contains(id)
    }
}

pub(super) fn bootstrap(config: &ConfigWriter) -> Result<()> {
    let exe = std::env::current_exe()?;
    release::startup(
        &managed::root()?,
        exe.parent().context("程序目录不可用")?,
        config,
    )
}

// 随包初装和用户新装都只清除同 ID 的停用覆盖，保留设置和渠道；更新不调用。
fn enable_new(config: &ConfigWriter, id: &str) -> Result<()> {
    config
        .submit(vec![ConfigEdit::new(
            &["plugins", id, "enabled"],
            None,
            None,
        )])
        .context("插件已安装，启用设置写入失败")
}

enum Request {
    Action(Action),
    Downloaded(String, Result<Vec<u8>>),
    Sync,
    CheckUpdates,
    Wake,
    Drained(mpsc::Sender<()>),
    Stop,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Check {
    Discover { more: bool },
    Refresh,
    Background,
}

#[derive(Default)]
struct Published {
    catalog: Arc<Catalog>,
    queued: usize,
    history: Arc<island_http::Cancellation>,
    // 首帧回执可能晚于下一次刷新，只能记下启动提醒实际对应的版本。
    notice: Option<(PathBuf, String)>,
}

#[derive(Default)]
struct Shared {
    published: Mutex<Published>,
    syncing: AtomicBool,
    draining: AtomicBool,
    stopping: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Published> {
        self.published.lock().expect("store snapshot")
    }

    fn sync(&self, tx: &mpsc::SyncSender<Request>) {
        if !self.syncing.swap(true, Ordering::AcqRel) && tx.try_send(Request::Sync).is_err() {
            self.syncing.store(false, Ordering::Release);
        }
    }
}

pub(super) struct Service {
    shared: Arc<Shared>,
    tx: mpsc::SyncSender<Request>,
    thread: Option<JoinHandle<()>>,
}

// 交接期间即使配置重扫唤醒商店，也只能同步本机状态。取消或失败时恢复到期检查。
pub(super) struct Drain {
    pub ready: mpsc::Receiver<()>,
    shared: Arc<Shared>,
    resume: Option<mpsc::SyncSender<Request>>,
}

impl Drain {
    pub fn commit(mut self) {
        self.resume = None;
    }
}

impl Drop for Drain {
    fn drop(&mut self) {
        if let Some(tx) = &self.resume {
            self.shared.draining.store(false, Ordering::Release);
            self.shared.sync(tx);
        }
    }
}

impl Service {
    pub fn start(
        routes: &PluginRouter,
        config: &Arc<ConfigWriter>,
        supervisor: &Supervisor,
        bootstrap: Result<()>,
        normal_start: bool,
        send: impl FnOnce(Input) -> bool + Send + 'static,
    ) -> Result<Self> {
        let mut state = State::new(routes, config, supervisor.refresher())?;
        let shared = state.shared.clone();
        let tx = state.tx.clone();
        if normal_start {
            // 没有启用源时商店无限等待；关窗后修改或修复配置也要能唤醒它。
            let wake = tx.clone();
            let store = Arc::downgrade(&shared);
            config.on_scan(move || {
                if let Some(store) = store.upgrade() {
                    store.sync(&wake);
                }
            });
        }
        let thread = thread::Builder::new()
            .name("Island plugin store".into())
            .spawn(move || {
                let _ = fs::create_dir_all(state.cache.as_path());
                let mut startup = BTreeSet::new();
                let result = state.rescan().and_then(|_| {
                    // 双击冷启动只读本机记录，不能让慢源把导入确认挡在网络请求后。
                    if normal_start {
                        state.checking = true;
                        state.publish(false);
                        state.check(Check::Refresh);
                    }
                    bootstrap?;
                    // 开发目录、隔离自检和双击导入也会启动商店，只有正常启动才自动更新。
                    if normal_start {
                        let (notice, automatic) = state.startup_tickets();
                        startup = notice;
                        if !automatic.is_empty() {
                            state.update_all(automatic)?;
                        }
                    }
                    Ok(())
                });
                state.checking = false;
                let mut announce = (result.is_ok() && !startup.is_empty()).then_some(send);
                state.finish(result);
                let mut drains = Vec::<mpsc::Sender<()>>::new();
                loop {
                    // 只等启动自动更新，随后手动发起的下载不能拖住提醒。
                    if announce.is_some()
                        && !state.downloads.values().any(|d| d.automatic)
                        && let Some(send) = announce.take()
                        && let Err(error) = state.startup_notice(&startup, send)
                    {
                        tracing::warn!(%error, "无法读取插件更新提醒记录");
                    }
                    if state.downloads.is_empty() {
                        for done in drains.drain(..) {
                            let _ = done.send(());
                        }
                    }
                    let Some(request) = state.receive(normal_start) else {
                        break;
                    };
                    if state.shared.stopping.load(Ordering::Acquire) {
                        break;
                    }
                    match request {
                        Request::Stop => break,
                        Request::Wake => continue,
                        Request::Drained(done) => drains.push(done),
                        Request::Downloaded(id, bytes) => {
                            state.complete(&id, bytes);
                            state.start_downloads();
                            state.publish(false);
                        }
                        Request::CheckUpdates => {
                            if let Ok(local) = state.rescan() {
                                if state.check(Check::Background) || local {
                                    state.publish(false);
                                }
                            } else {
                                // 读取配置失败也要推迟下一次检查，避免到期后空转。
                                state.next_check = Instant::now() + CHECK_INTERVAL;
                            }
                        }
                        Request::Sync => {
                            state.shared.syncing.store(false, Ordering::Release);
                            match state.rescan() {
                                Ok(false) => continue,
                                Ok(true) => state.publish(false),
                                Err(e) if state.error.as_deref() != Some(&format!("{e:#}")) => {
                                    state.finish(Err(e))
                                }
                                Err(_) => {}
                            }
                        }
                        Request::Action(action) => state.action(action),
                    }
                }
            })?;
        Ok(Self {
            shared,
            tx,
            thread: Some(thread),
        })
    }

    pub fn snapshot(&self) -> Arc<Catalog> {
        self.shared.lock().catalog.clone()
    }

    pub fn mark_notified(&self) -> Result<()> {
        let notice = self.shared.lock().notice.take();
        if let Some((path, versions)) = notice {
            update_file(&path, |_| Ok(Some(versions.clone())))?;
        }
        Ok(())
    }

    pub fn send(&self, action: Action) -> Result<()> {
        let mut published = self.shared.lock();
        let busy = !action.quiet();
        self.tx
            .try_send(Request::Action(action))
            .map_err(|_| anyhow::anyhow!("商店正忙，请稍后重试"))?;
        if busy {
            // 偏好服务确认的是转交序号。直到对应命令被消费，较早的快照都必须仍标为忙碌。
            published.queued += 1;
            Arc::make_mut(&mut published.catalog).busy = true;
        } else {
            // 关闭详情排在网络请求之后，入队即唤醒连接池，消费关闭命令时再换代。
            published.history.cancel();
        }
        Ok(())
    }

    pub fn sync(&self) {
        self.shared.sync(&self.tx);
    }

    // 升级交接前等商店检查和安装任务结束。
    pub fn drained(&self) -> Result<Drain> {
        ensure!(
            !self.shared.draining.swap(true, Ordering::AcqRel),
            "正在更新 NodeLane Island"
        );
        let (done, ready) = mpsc::channel();
        let drain = Drain {
            ready,
            shared: self.shared.clone(),
            resume: Some(self.tx.clone()),
        };
        self.tx
            .try_send(Request::Drained(done))
            .map_err(|_| anyhow::anyhow!("商店正忙，请稍后重试"))?;
        Ok(drain)
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::Release);
        self.shared.lock().history.cancel();
        let _ = self.tx.try_send(Request::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Detail {
    selected: Candidate,
    local: Option<Vec<u8>>,
    item: Item,
}

#[derive(Default)]
struct Import {
    item: Item,
    // 坏包只有展示行。有效包只留选中的清单和路径，确认时逐个重读。
    file: Option<(Candidate, PathBuf)>,
}

struct Download {
    candidate: Candidate,
    original: Option<Record>,
    feed: Option<Feed>,
    automatic: bool,
    checked: bool,
}

impl Download {
    fn fetch(&self) -> Result<Vec<u8>> {
        let feed = self.feed.as_ref().context("插件源离线，请刷新")?;
        let r = &self.candidate.package.release;
        // 下架不会删除包文件。静默检查撤销在线确认后，取包前先复查上架状态。
        let refreshed;
        let listing = if self.checked {
            self.candidate.listing()
        } else {
            refreshed = feed.versions(&r.id)?;
            refreshed.iter().find(|v| v.entry.version == r.version)
        }
        .context("发行信息已变化，请刷新")?;
        feed.download(&r.id, listing)
            .with_context(|| format!("从「{}」下载失败", self.candidate.source.name))
    }
}

// 单源直接复用当前线程的连接池，多源才并行分派。
fn each_source(
    origins: &mut BTreeMap<String, Origin>,
    sources: &[Source],
    task: impl Fn(&Source, &mut Origin) + Sync,
) {
    let single = origins.len() == 1;
    thread::scope(|scope| {
        let task = &task;
        for (url, origin) in origins {
            let Some(source) = sources.iter().find(|s| &s.url == url) else {
                continue;
            };
            if single {
                task(source, origin);
            } else {
                scope.spawn(move || task(source, origin));
            }
        }
    });
}

type Refresh = dyn Fn(Option<managed::Release>) -> std::io::Result<()> + Send;

struct State {
    tx: mpsc::SyncSender<Request>,
    rx: mpsc::Receiver<Request>,
    pending: VecDeque<Request>,
    checking: bool,
    routes: PluginRouter,
    refresh: Box<Refresh>,
    config: Arc<ConfigWriter>,
    shared: Arc<Shared>,
    root: PathBuf,
    cache: Arc<PathBuf>,
    sources: Vec<Source>,
    next_check: Instant,
    preferences: Preferences,
    origins: BTreeMap<String, Origin>,
    records: BTreeMap<String, Record>,
    query: String,
    sort: Sort,
    discovery_order: Vec<String>,
    filter: Option<String>,
    detail: Option<Detail>,
    imports: Vec<Import>,
    import_serial: u64,
    error: Option<String>,
    scan_error: Option<String>,
    downloads: BTreeMap<String, Arc<Download>>,
    waiting: VecDeque<String>,
    install_results: BTreeMap<String, Result<(), String>>,
}

impl State {
    fn new(
        routes: &PluginRouter,
        config: &Arc<ConfigWriter>,
        refresh: impl Fn(Option<managed::Release>) -> std::io::Result<()> + Send + 'static,
    ) -> Result<Self> {
        let root = managed::root()?;
        let (tx, rx) = mpsc::sync_channel(QUEUE_LIMIT);
        Ok(Self {
            tx,
            rx,
            pending: VecDeque::new(),
            checking: false,
            refresh: Box::new(refresh),
            routes: routes.clone(),
            config: config.clone(),
            shared: Arc::default(),
            cache: Arc::new(root.with_file_name("store-cache")),
            root,
            sources: vec![],
            next_check: Instant::now() + CHECK_INTERVAL,
            preferences: Preferences::read(&Table::new()),
            origins: BTreeMap::new(),
            records: BTreeMap::new(),
            query: String::new(),
            sort: Sort::default(),
            discovery_order: vec![],
            filter: None,
            detail: None,
            imports: vec![],
            import_serial: 0,
            error: None,
            scan_error: None,
            downloads: BTreeMap::new(),
            waiting: VecDeque::new(),
            install_results: BTreeMap::new(),
        })
    }

    fn receive(&mut self, normal_start: bool) -> Option<Request> {
        if let Some(request) = self.pending.pop_front() {
            return Some(request);
        }
        // 没有检查对象时无限等待。
        if !normal_start
            || self.shared.draining.load(Ordering::Acquire)
            || self.origins.is_empty()
            || !self.records.values().any(|r| r.current.is_some())
        {
            return self.rx.recv().ok();
        }
        match self
            .rx
            .recv_timeout(self.next_check.saturating_duration_since(Instant::now()))
        {
            Ok(request) => Some(request),
            Err(mpsc::RecvTimeoutError::Timeout) => Some(Request::CheckUpdates),
            Err(mpsc::RecvTimeoutError::Disconnected) => None,
        }
    }

    // 等待更新网络时，商店线程仍是快照、缓存和安装记录的唯一写入者。
    // 搜索、翻页和开关可以越过检查；其余命令（包括排空回执）保序且有界。
    fn during_updates(&mut self, work: impl FnOnce() + Send) {
        let done = AtomicBool::new(false);
        let wake = self.tx.clone();
        thread::scope(|scope| {
            let job = scope.spawn(|| {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
                done.store(true, Ordering::Release);
                // 队列已满时已有消息可唤醒接收方，不能阻塞等待它腾出位置。
                let _ = wake.try_send(Request::Wake);
                result.unwrap_or_else(|e| std::panic::resume_unwind(e))
            });
            while self.pending.len() < QUEUE_LIMIT && !done.load(Ordering::Acquire) {
                match self.rx.recv().expect("商店持有发送端") {
                    Request::Wake => {}
                    Request::Action(
                        action @ (Action::Discover(..)
                        | Action::More
                        | Action::AutoUpdate(_)
                        | Action::PluginAutoUpdate(..)
                        | Action::ShowScreenshots(_)),
                    ) => {
                        self.action(action);
                    }
                    other => self.pending.push_back(other),
                }
            }
            job.join().expect("更新线程异常退出")
        })
    }

    fn action(&mut self, mut action: Action) {
        let refresh = matches!(action, Action::Refresh | Action::RefreshAll);
        if !action.quiet() {
            self.shared.lock().queued -= 1;
            self.error = None;
            // 已安装项不能重试，重放票据也要保留原来的启用错误。
            if let Action::InstallLocal(tickets) = &mut action {
                let installed: BTreeSet<_> = self
                    .imports
                    .iter()
                    .filter(|i| i.item.status == Status::Installed)
                    .map(|i| &i.item.ticket)
                    .collect();
                tickets.retain(|t| !installed.contains(t));
            }
            // 重试时先清除旧回执，批次里失效的票据不能沿用上次的成功结果。
            for ticket in action.install_tickets() {
                self.install_results.remove(ticket);
            }
            self.checking |= refresh;
            if !refresh {
                self.publish(true);
            }
        }
        let result = self.handle(action);
        if refresh {
            self.checking = false;
        }
        self.finish(result);
    }

    // 启动检查和下载结束后的提醒都按全部启用源选版，不受窗口中途切源影响。
    fn startup_updates(&self) -> impl Iterator<Item = (&managed::Release, &Candidate, Item)> {
        self.records.values().filter_map(|record| {
            let old = record.current.as_ref()?;
            let (candidate, item) = self.selected_from(&old.id, None, None)?;
            (matches!(item.status, Status::Update | Status::Conflict)
                && item
                    .sources
                    .iter()
                    .any(|s| self.origins[&s.url].checked.contains(&old.id)))
            .then_some((old, candidate, item))
        })
    }

    fn startup_tickets(&self) -> (BTreeSet<String>, BTreeSet<String>) {
        let mut notice = BTreeSet::new();
        let mut automatic = BTreeSet::new();
        // 提醒可以包括冲突和换签。先冻结两份范围，搜索消除冲突也不能追加自动安装。
        for (old, candidate, item) in self.startup_updates() {
            if item.status == Status::Update && self.can_auto_update(old, candidate) {
                automatic.insert(item.ticket.clone());
            }
            notice.insert(item.ticket);
        }
        (notice, automatic)
    }

    fn can_auto_update(&self, old: &managed::Release, candidate: &Candidate) -> bool {
        self.preferences.allows(&old.id)
            && self.origins[&candidate.source.url]
                .checked
                .contains(&old.id)
            && old.key == candidate.package.key
            && Candidate::saved(old).is_ok()
    }

    fn startup_notice(
        &self,
        startup: &BTreeSet<String>,
        send: impl FnOnce(Input) -> bool,
    ) -> Result<()> {
        let catalog = self.shared.lock().catalog.clone();
        if catalog.update_count == 0 {
            return Ok(());
        }
        let path = self.cache.join("notified.json");
        let mut seen: BTreeMap<String, [u32; 3]> = read_file(&path)?
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        // 启动提醒只数在线确认且高于已提醒记录的版本；角标仍含全部待处理项。
        let mut count = 0;
        for (_, _, item) in self.startup_updates() {
            if !startup.contains(&item.ticket) {
                continue;
            }
            let version = package::version(&item.version)?;
            if seen.get(&item.id).is_none_or(|old| *old < version) {
                seen.insert(item.id.clone(), version);
                count += 1;
            }
        }
        if count > 0 {
            seen.retain(|id, _| catalog.managed.contains(id));
            self.shared.lock().notice = Some((path, serde_json::to_string(&seen)?));
            send(Input::Command(super::update::plugin_announcement(count)));
        }
        Ok(())
    }

    fn records(&mut self) -> Result<bool> {
        let records: BTreeMap<_, _> = managed::scan(&self.root)?
            .into_iter()
            .map(|r| (r.id.clone(), r))
            .collect();
        if self.records == records {
            return Ok(false);
        }
        // 替换预览所依据的安装记录前，作废变更项；清理退役目录不改变当前发行包。
        for Import { item, file } in &mut self.imports {
            let current = records.get(&item.id).and_then(|r| r.current.as_ref());
            if item.status != Status::Busy
                && current == self.records.get(&item.id).and_then(|r| r.current.as_ref())
            {
                continue;
            }
            item.installed = current.map(|r| r.version.clone());
            // 只确认本次写入的清单，外部安装同一份包也会使旧预览失效。
            if let Some((candidate, _)) = file
                && item.status == Status::Busy
                && current.is_some_and(|r| r.manifest == candidate.package.token)
            {
                item.status = Status::Installed;
            } else {
                item.status = Status::Incompatible;
                item.error = Some(IMPORT_CHANGED.into());
                item.ticket.clear();
            }
        }
        self.records = records;
        for origin in self.origins.values_mut() {
            origin
                .lookup_errors
                .retain(|id, _| self.records.get(id).is_some_and(|r| r.current.is_some()));
        }
        if let Some(detail) = &mut self.detail {
            let updated = detail.selected.item(self.records.get(&detail.item.id));
            if detail.item.status != Status::Conflict || updated.status == Status::Installed {
                detail.item.status = updated.status;
            }
            detail.item.installed = updated.installed;
            detail.item.error = updated.error;
        }
        Ok(true)
    }

    fn rescan(&mut self) -> Result<bool> {
        let changed = self
            .sync()
            .inspect_err(|e| self.scan_error = Some(format!("{e:#}")))?;
        if let Some(error) = self.scan_error.take() {
            // 恢复原配置也要补查；仅撤下扫描错误，保留期间发生的操作错误。
            self.next_check = Instant::now();
            if self.error.as_ref() == Some(&error) {
                self.error = None;
                return Ok(true);
            }
        }
        Ok(changed)
    }

    fn sync(&mut self) -> Result<bool> {
        let records_changed = self.records()?;
        let values = self.config.overrides()?;
        let sources = source::configured(values.get(source::SOURCES))?;
        let preferences = Preferences::read(&values);
        let changed = records_changed || self.preferences != preferences;
        self.preferences = preferences;
        if sources == self.sources {
            return Ok(changed);
        }
        self.configure(sources);
        Ok(true)
    }

    fn configure(&mut self, sources: Vec<Source>) {
        let enabled = |url: &str| sources.iter().any(|s| s.enabled && s.url == url);
        if self.filter.as_deref().is_some_and(|url| !enabled(url)) {
            self.filter = None;
        }
        if self
            .detail
            .as_ref()
            .is_some_and(|d| !d.selected.source.url.is_empty() && !enabled(&d.selected.source.url))
        {
            self.detail = None;
        }
        self.origins.retain(|url, _| enabled(url));
        for source in sources.iter().filter(|s| s.enabled) {
            let origin = self.origins.entry(source.url.clone()).or_insert_with(|| {
                // 新启用的源可能不在当前筛选内；全源刷新会覆盖这次补查。
                self.next_check = Instant::now();
                Origin::new(&self.cache, source)
            });
            for entry in origin.items.values_mut().flatten() {
                entry.source.clone_from(source);
            }
        }
        self.sources = sources;
    }

    fn filtered<'a>(&'a self, filter: Option<&'a str>) -> impl Iterator<Item = &'a Origin> {
        self.sources
            .iter()
            .filter(move |s| filter.is_none_or(|url| url == s.url))
            .filter_map(|s| self.origins.get(&s.url))
    }

    fn selected(&self, id: &str, chosen: Option<&str>) -> Option<(&Candidate, Item)> {
        self.selected_from(id, chosen, self.filter.as_deref())
    }

    fn selected_from<'a>(
        &'a self,
        id: &str,
        chosen: Option<&str>,
        filter: Option<&'a str>,
    ) -> Option<(&'a Candidate, Item)> {
        let record = self.records.get(id);
        let installed = record.is_some_and(|r| r.current.is_some());
        // 已安装项可立即使用刚启用源的签名缓存；其他 ID 只允许当前搜索命中的源参与。
        let candidates = self
            .filtered(filter)
            .filter(|o| installed || o.search.visible.contains(id))
            .filter_map(|o| o.items.get(id))
            .flatten();
        select(candidates, record, chosen, |c| {
            self.origins[&c.source.url].checked.contains(id)
        })
    }

    fn feed(&self, candidate: &Candidate) -> Option<&Feed> {
        self.origins.get(&candidate.source.url)?.feed.as_ref()
    }

    fn discovery_items(&mut self) -> Vec<Item> {
        let mut order = std::mem::take(&mut self.discovery_order);
        for source in &self.sources {
            if let Some(origin) = self.origins.get_mut(&source.url) {
                order.append(&mut origin.search.page);
            }
        }
        // 按首次展示顺序去重，补查恢复的 ID 追加到末尾，缺少可用版本时不占位。
        let mut visible: BTreeSet<_> = self
            .filtered(self.filter.as_deref())
            .flat_map(|o| &o.search.visible)
            .collect();
        order.retain(|id| visible.remove(id));
        order.extend(visible.into_iter().cloned());
        let mut items = Vec::with_capacity(order.len());
        order.retain(|id| {
            let Some((candidate, mut item)) = self.selected(id, None) else {
                return false;
            };
            let feed = self.feed(candidate);
            item.image = assets::icon(candidate, feed, None);
            if self.preferences.show_screenshots {
                item.screenshots = assets::screenshots(candidate, feed).take(1).collect();
            }
            items.push(item);
            true
        });
        self.discovery_order = order;
        items
    }

    fn publish(&mut self, busy: bool) {
        let items = self.discovery_items();
        let installed = self.records.values().filter_map(|r| r.current.as_ref());
        let managed: BTreeSet<_> = installed.clone().map(|r| r.id.clone()).collect();
        let origins: Vec<_> = self.filtered(self.filter.as_deref()).collect();
        let decorate = |mut item: Item| {
            if let Some(Err(message)) = self.install_results.get(&item.ticket) {
                item.error = Some(message.clone());
            }
            if self.downloads.contains_key(&item.id) {
                item.status = Status::Busy;
            }
            item
        };
        let updates: Vec<_> = managed
            .iter()
            .filter_map(|id| self.selected(id, None))
            .filter(|(_, i)| matches!(i.status, Status::Update | Status::Conflict))
            .map(|(candidate, mut item)| {
                item.image = assets::icon(candidate, self.feed(candidate), None);
                decorate(item)
            })
            .collect();
        // 筛选来源时，其他源的兼容新版仍计入侧栏；同版冲突也只算一个插件。
        let update_count = if self.filter.is_none() {
            updates.len()
        } else {
            installed
                .filter(|r| {
                    self.origins
                        .values()
                        .filter_map(|o| o.items.get(&r.id))
                        .flatten()
                        .any(|c| c.can_update(&r.version))
                })
                .count()
        };
        let prefs = &self.preferences;
        let mut catalog = Catalog {
            cache: self.cache.clone(),
            sources: self.sources.clone(),
            source_errors: self
                .origins
                .iter()
                .filter_map(|(url, o)| Some((url.clone(), o.error.clone()?)))
                .collect(),
            search_errors: origins
                .iter()
                .flat_map(|o| {
                    o.search
                        .error
                        .iter()
                        .chain(o.search.lookup_errors.values())
                        .cloned()
                })
                .collect(),
            check_errors: origins
                .iter()
                .flat_map(|o| o.lookup_errors.values().cloned())
                .chain(
                    prefs
                        .auto_update
                        .is_none()
                        .then(|| "plugin_auto_update 应为布尔值，已关闭自动更新".into()),
                )
                .collect(),
            filter: self.filter.clone(),
            total_hits: match origins.as_slice() {
                [origin] => origin.search.total_hits,
                _ => None,
            },
            items: items.into_iter().map(decorate).collect(),
            updates,
            update_count,
            auto_update: prefs.auto_update == Some(true),
            auto_update_excluded: prefs.excluded.clone(),
            show_screenshots: prefs.show_screenshots,
            managed,
            detail: self.detail.as_ref().map(|d| decorate(d.item.clone())),
            imports: self
                .imports
                .iter()
                .map(|i| decorate(i.item.clone()))
                .collect(),
            installing: self
                .downloads
                .iter()
                .map(|(id, d)| (id.clone(), d.candidate.ticket.clone()))
                .collect(),
            install_results: self.install_results.clone(),
            more: origins.iter().any(|o| o.search.more),
            checking: self.checking,
            busy,
            error: self.error.clone(),
        };
        let mut published = self.shared.lock();
        catalog.busy |= published.queued > 0;
        published.catalog = Arc::new(catalog);
        drop(published);
        self.routes.notify_diagnostics();
    }

    fn finish(&mut self, result: Result<()>) {
        if let Err(e) = result {
            self.error = Some(format!("{e:#}"));
        }
        self.publish(false);
    }

    fn check(&mut self, check: Check) -> bool {
        let silent = check == Check::Background;
        let sources: Vec<_> = self
            .sources
            .iter()
            .filter(|s| {
                s.enabled && (silent || self.filter.as_ref().is_none_or(|url| *url == s.url))
            })
            .cloned()
            .collect();
        let shared = self.shared.clone();
        if let Check::Discover { more } = check {
            if !more {
                self.discovery_order.clear();
                // 新搜索同时作废筛选外的旧结果，不能沿用别的词的页码。
                for origin in self.origins.values_mut() {
                    origin.search = Default::default();
                }
            }
            let query = &self.query;
            let sort = self.sort;
            each_source(&mut self.origins, &sources, |source, origin| {
                let keep = || !shared.stopping.load(Ordering::Acquire);
                if (!more || origin.search.more) && keep() {
                    origin.discover(source, query, sort, keep);
                }
            });
            return false;
        }
        // 仅在请求之间确实让路时补查；最后一个请求返回 304 时无需重查。
        let interrupted = AtomicBool::new(false);
        let keep = || {
            if silent && (shared.draining.load(Ordering::Acquire) || shared.lock().queued > 0) {
                interrupted.store(true, Ordering::Relaxed);
                return false;
            }
            !shared.stopping.load(Ordering::Acquire)
        };
        let installed: Vec<_> = self
            .records
            .values()
            .filter_map(|r| r.current.as_ref().map(|p| p.id.clone()))
            .collect();
        let mut changed = false;
        if !installed.is_empty() && !sources.is_empty() && keep() {
            let mut updates = sources
                .iter()
                .map(|s| {
                    let origin = self.origins.get_mut(&s.url).expect("启用源");
                    (s.url.clone(), origin.for_updates(&installed))
                })
                .collect();
            self.during_updates(|| {
                each_source(&mut updates, &sources, |source, origin| {
                    if keep()
                        && let Err(e) = origin.updates(source, &installed, silent, keep)
                        && !silent
                    {
                        origin.error = Some(format!("{e:#}"));
                    }
                })
            });
            let mut disputed = BTreeSet::new();
            for source in self.sources.iter().filter(|s| s.enabled) {
                let origin = self.origins.get_mut(&source.url).expect("启用源");
                if sources.contains(source) {
                    let update = updates.remove(&source.url).expect("本轮检查的源");
                    changed |= origin.merge_updates(update, &installed, silent, &mut disputed);
                } else if silent || self.filter.is_none() {
                    // 搜索重读配置时可能新增或替换源，不能用它的搜索结果补足启动检查。
                    origin.checked.clear();
                    interrupted.store(true, Ordering::Relaxed);
                }
            }
            // 同一 ID 只要有一源结果不一致，就留给用户复查，不能跨源自动安装。
            for id in &disputed {
                for origin in self.origins.values_mut() {
                    origin.checked.remove(id);
                }
            }
        }
        if interrupted.load(Ordering::Relaxed) {
            // 只有本线程能消费排队操作。先处理它们，队列排空后立即补查。
            self.next_check = Instant::now();
        } else if silent || check == Check::Refresh && self.filter.is_none() {
            self.next_check = Instant::now() + CHECK_INTERVAL;
        }
        changed
    }

    fn download(&mut self, candidate: Candidate) -> Result<()> {
        let id = candidate.package.release.id.clone();
        ensure!(!self.downloads.contains_key(&id), "该插件正在安装");
        // 受理时固定来源、签名清单和原安装记录，手动安装不跟随之后的搜索和源编辑。
        let origin = &self.origins[&candidate.source.url];
        let download = Download {
            original: self.records.get(&id).cloned(),
            feed: origin.feed.clone(),
            checked: origin.checked.contains(&id),
            automatic: self.checking,
            candidate,
        };
        self.downloads.insert(id.clone(), Arc::new(download));
        self.waiting.push_back(id);
        self.start_downloads();
        Ok(())
    }

    // 用户主动关闭时静默跳过，仍保留待更新项和启动提醒。
    fn still_automatic(&mut self, id: &str) -> bool {
        match self.rescan() {
            Ok(_) => self.preferences.allows(id),
            Err(error) => {
                self.error = Some(format!("{error:#}"));
                false
            }
        }
    }

    fn start_downloads(&mut self) {
        while self.downloads.len() - self.waiting.len() < DOWNLOAD_LIMIT
            && let Some(id) = self.waiting.pop_front()
        {
            let job = self.downloads[&id].clone();
            // 启动批次已复核配置，等到其他下载让出位置的任务须再读一次。
            if job.automatic && !self.checking && !self.still_automatic(&id) {
                self.downloads.remove(&id);
                continue;
            }
            let tx = self.tx.clone();
            if let Err(error) = thread::Builder::new()
                .name(format!("Island download {id}"))
                .spawn(move || {
                    let result = job.fetch();
                    let _ = tx.send(Request::Downloaded(
                        job.candidate.package.release.id.clone(),
                        result,
                    ));
                })
            {
                self.complete(&id, Err(error.into()));
            }
        }
    }

    fn complete(&mut self, id: &str, bytes: Result<Vec<u8>>) {
        let job = self.downloads.remove(id).expect("下载任务在回执前保留");
        if job.automatic && !self.still_automatic(id) {
            return;
        }
        let candidate = &job.candidate;
        let result = bytes.and_then(|bytes| {
            if job.automatic {
                // 只有启动自动更新需要重新确认全源选版和在线资格。
                ensure!(
                    self.records.get(id) == job.original.as_ref()
                        && self.selected_from(id, None, None).is_some_and(|(_, item)| {
                            item.status == Status::Update && item.ticket == candidate.ticket
                        })
                        && self.origins[&candidate.source.url].checked.contains(id),
                    "插件更新已变化，请重新检查"
                );
            }
            let current = job.original.as_ref().and_then(|r| r.current.as_ref());
            self.apply_package(candidate, &bytes, current).flatten()
        });
        // 启用设置写入失败时安装记录也可能已经生效。
        let result = self.records().and(result);
        self.install_results.insert(
            candidate.ticket.clone(),
            result.map_err(|e| format!("{}：{e:#}", candidate.package.release.name)),
        );
    }

    // Manual 和 Update 成功时记录已替换（只有 Initial 会跳过），内层单独返回启用结果。
    fn apply_package(
        &self,
        c: &Candidate,
        bytes: &[u8],
        current: Option<&managed::Release>,
    ) -> Result<Result<()>> {
        let mode = current.map_or(Mode::Manual, Mode::Update);
        c.install(&self.root, bytes, mode)?;
        let enabled = if current.is_none() {
            enable_new(&self.config, &c.package.release.id)
        } else {
            Ok(())
        };
        // 在线安装和本地导入共用热重载；是否启动由现有启用与隔离策略决定。
        (self.refresh)(None)?;
        Ok(enabled)
    }

    fn update_all(&mut self, mut tickets: BTreeSet<String>) -> Result<()> {
        self.sync()?;
        // 从已安装项重新选版；票据只缩小范围，不能引用本地包或借详情绕过同版冲突。
        for id in self.records.keys().cloned().collect::<Vec<_>>() {
            if self.shared.stopping.load(Ordering::Acquire) {
                break;
            }
            let Some(old) = self.records.get(&id).and_then(|r| r.current.as_ref()) else {
                continue;
            };
            let Some((candidate, item)) = self.selected(&id, None) else {
                continue;
            };
            if self.downloads.contains_key(&id)
                || item.status != Status::Update
                || !tickets.remove(&item.ticket)
            {
                continue;
            }
            if self.checking && !self.can_auto_update(old, candidate) {
                continue;
            }
            self.download(candidate.clone())?;
        }
        ensure!(
            self.checking || tickets.is_empty(),
            "部分更新已变化，请刷新后重试"
        );
        Ok(())
    }

    fn install_selected(&mut self, tickets: Vec<String>) -> Result<()> {
        let mut pending = BTreeSet::from_iter(tickets);
        // 只认发现列表里可新装的原票据，受理整批时逐项重新选版。
        let shown = self.shared.lock().catalog.clone();
        self.sync()?;
        for item in &shown.items {
            if self.shared.stopping.load(Ordering::Acquire) {
                break;
            }
            if item.status == Status::Install
                && !self.downloads.contains_key(&item.id)
                && pending.contains(&item.ticket)
                && let Some((candidate, current)) = self.selected(&item.id, None)
                && current.status == Status::Install
                && current.ticket == item.ticket
            {
                pending.remove(&item.ticket);
                self.download(candidate.clone())?;
            }
        }
        ensure!(pending.is_empty(), "部分插件已变化，请刷新后重试");
        Ok(())
    }

    fn apply_local(&self, c: &Candidate, bytes: &[u8]) -> Result<Result<()>> {
        let id = &c.package.release.id;
        let current = self.records.get(id).and_then(|r| r.current.as_ref());
        ensure!(!self.downloads.contains_key(id), "该插件正在安装");
        ensure!(
            current.is_none_or(|old| c.can_update(&old.version)),
            "此包无法安装"
        );
        self.apply_package(c, bytes, current)
    }

    fn install_local(&mut self, tickets: Vec<String>) -> Result<()> {
        let mut pending = BTreeSet::from_iter(tickets);
        self.records()?;
        // 只认当前预览，失效票据不能转交在线安装。每个 ID 至多安装一次。
        let mut imports = std::mem::take(&mut self.imports);
        for Import { item, file } in &mut imports {
            if self.shared.stopping.load(Ordering::Acquire) {
                break;
            }
            if let Some((candidate, path)) = file
                && item.status != Status::Conflict
                && pending.remove(&candidate.ticket)
            {
                // 预览失效后仍按原票据回执。解包时会核对原签名清单和包内文件。
                let result = if item.ticket.is_empty() {
                    Err(anyhow::anyhow!(IMPORT_CHANGED))
                } else {
                    package::read_file(path)
                        .context("无法读取插件包")
                        .and_then(|bytes| self.apply_local(candidate, &bytes))
                        .inspect(|_| item.status = Status::Busy)
                        .flatten()
                };
                self.install_results.insert(
                    candidate.ticket.clone(),
                    result.map_err(|e| format!("{}：{e:#}", item.name)),
                );
            }
        }
        self.imports = imports;
        self.records()?;
        ensure!(pending.is_empty(), "部分插件包已变化，请重新导入");
        Ok(())
    }

    fn install(&mut self, ticket: &str) -> Result<()> {
        if self
            .detail
            .as_ref()
            .is_some_and(|d| d.item.ticket == ticket && d.local.is_some())
        {
            self.records()?;
            let detail = self.detail.as_ref().expect("已确认本地包详情");
            let result = self.apply_local(
                &detail.selected,
                detail.local.as_deref().expect("local import"),
            );
            self.records()?;
            result.flatten()?;
            self.install_results.insert(ticket.to_owned(), Ok(()));
            Ok(())
        } else {
            self.sync()?;
            let chosen = self
                .detail
                .as_ref()
                .filter(|d| d.item.ticket == ticket)
                .and_then(|d| d.item.selected_url.as_deref());
            let id = self
                .filtered(self.filter.as_deref())
                .flat_map(|o| o.items.values().flatten())
                .find(|c| c.ticket == ticket)
                .map(|c| c.package.release.id.as_str())
                .context("发行信息已变化，请刷新")?;
            let (candidate, item) = self
                .selected(id, chosen)
                .context("发行信息已变化，请刷新")?;
            ensure!(
                item.ticket == ticket && matches!(item.status, Status::Install | Status::Update),
                "请重新选择安装来源"
            );
            self.download(candidate.clone())
        }
    }

    fn edit_sources(&mut self, edit: impl FnOnce(&mut Vec<Source>) -> Result<()>) -> Result<()> {
        let sources = source::edit(&self.config, edit)?;
        self.configure(sources);
        Ok(())
    }

    fn set_flag(&self, key: &str, default: bool, enabled: bool) -> Result<()> {
        self.config.submit(vec![ConfigEdit::new(
            &[key],
            Some(&default.into()),
            Some(&enabled.into()),
        )])?;
        self.config.flush()?;
        Ok(())
    }

    fn plugin_auto_update(&mut self, id: String, enabled: bool) -> Result<()> {
        package::validate_id(&id)?;
        // 只改原数组中的目标 ID，保留其他手写值和顺序。
        let mut values = self.config.overrides()?;
        let original = values.get(EXCLUDED).cloned();
        let empty = Value::Array(vec![]);
        let ids = values
            .entry(EXCLUDED)
            .or_insert(empty.clone())
            .as_array_mut()
            .context("plugin_auto_update_excluded 应为数组")?;
        let matches = |v: &Value| v.as_str() == Some(&id);
        if enabled {
            ids.retain(|v| !matches(v));
        } else if !ids.iter().any(matches) {
            ids.push(id.into());
        }
        let change = ConfigEdit::new(&[EXCLUDED], Some(&empty), values.get(EXCLUDED));
        self.config.submit_if_current(change, original)?;
        self.config.flush()?;
        self.preferences = Preferences::read(&values);
        Ok(())
    }

    fn import(&mut self, paths: Vec<PathBuf>) -> Result<()> {
        self.detail = None;
        self.imports.clear();
        // 关窗时回执仍可能在途，等下一次导入再释放上一批本地结果。
        self.install_results
            .retain(|ticket, _| !ticket.starts_with("local:"));
        self.import_serial += 1;
        self.records()?;
        let single = paths.len() == 1;
        let mut ids = BTreeMap::new();
        for path in paths {
            if self.shared.stopping.load(Ordering::Acquire) {
                break;
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let read = || -> Result<_> {
                let bytes = package::read_file(&path)?;
                Ok((Candidate::local(&bytes, &name)?, bytes))
            };
            let (mut candidate, bytes) = match read() {
                Ok(data) => data,
                Err(e) if single => return Err(e),
                Err(e) => {
                    self.imports.push(Import {
                        item: Item {
                            source: name.to_string(),
                            name: name.into_owned(),
                            status: Status::Incompatible,
                            error: Some(e.to_string()),
                            ..Default::default()
                        },
                        file: None,
                    });
                    continue;
                }
            };
            // 同一清单在本次预览内合并，重开后不能再用旧确认。
            candidate.ticket = format!("local:{}:{}", self.import_serial, candidate.ticket);
            let id = &candidate.package.release.id;
            let record = self.records.get(id);
            if single {
                let item = candidate.item(record);
                self.open(candidate, item, Some(bytes));
                return Ok(());
            }
            // 同一 ID 固定在首次出现的位置。只让更优候选替换原路径和旧版冲突。
            let index = *ids.entry(id.clone()).or_insert_with(|| {
                self.imports.push(Import::default());
                self.imports.len() - 1
            });
            let row = &mut self.imports[index];
            let previous = row.file.as_ref().map(|(c, _)| c);
            let choices = previous.into_iter().chain([&candidate]);
            let (_, mut item) = select(choices, record, None, |_| false).expect("至少有本次候选");
            if item.status == Status::Conflict {
                row.item.status = Status::Conflict;
                row.item.error = Some("此版本有不同的签名清单，请只导入其中一个包".into());
                row.item.ticket.clear();
            } else if previous.is_none_or(|c| c.ticket != item.ticket) {
                item.sources.clear();
                row.item = item;
                row.file = Some((candidate, path));
            }
        }
        Ok(())
    }

    fn open(&mut self, candidate: Candidate, mut item: Item, local: Option<Vec<u8>>) {
        let feed = self.feed(&candidate);
        item.image = assets::icon(&candidate, feed, local.as_deref());
        item.readme = assets::readme(&candidate, feed, local.as_deref());
        let store = &candidate.package.release.store;
        item.release_notes = assets::release_notes(store);
        item.more_history = item.status != Status::Conflict && !candidate.older().is_empty();
        // 本地导入不能把外部截图地址交给加载器。
        if local.is_none() {
            item.screenshots = assets::screenshots(&candidate, feed).collect();
        }
        self.detail = Some(Detail {
            selected: candidate,
            local,
            item,
        });
    }

    fn history(&mut self, ticket: &str) -> Result<()> {
        let Some(detail) = self
            .detail
            .as_mut()
            .filter(|d| d.item.ticket == ticket && d.item.more_history)
        else {
            return Ok(());
        };
        let feed = self
            .origins
            .get(&detail.selected.source.url)
            .and_then(|o| o.feed.as_ref())
            .context("插件源离线，请刷新")?;
        let item = &mut detail.item;
        let remaining = &detail.selected.older()[item.history.len()..];
        let page = &remaining[..remaining.len().min(5)];
        let cancel = self.shared.lock().history.clone();
        let manifests = feed.manifests_batch(
            page.iter()
                .map(|(_, v)| (item.id.as_str(), v.entry.version.as_str())),
            Some(&cancel),
        );
        if cancel.is_cancelled() {
            return Ok(());
        }
        // 旧清单仅用于展示，不参与选版或授予安装资格。
        for ((_, listing), xml) in page.iter().zip(manifests?) {
            let release = &listing.entry;
            let notes = xml
                .ok()
                .and_then(|bytes| source::verified(&bytes, &item.id, &release.version))
                .map(|p| assets::release_notes(&p.release.store))
                .ok_or(());
            item.history.push(HistoryEntry {
                version: release.version.clone(),
                published: release.published.clone(),
                notes,
            });
        }
        item.more_history = remaining.len() > page.len();
        Ok(())
    }

    fn handle(&mut self, action: Action) -> Result<()> {
        match action {
            Action::SaveSource {
                previous,
                mut source,
            } => self.edit_sources(|sources| {
                source.name = source.name.trim().to_owned();
                source.url = feed::normalize(&source.url)?;
                ensure!(!source.name.is_empty(), "请填写插件源名称");
                ensure!(
                    !sources
                        .iter()
                        .any(|s| s.url == source.url && Some(&s.url) != previous.as_ref()),
                    "该插件源已存在"
                );
                Feed::connect(&source.url).context("连接测试失败")?;
                if let Some(url) = previous {
                    *sources
                        .iter_mut()
                        .find(|s| s.url == url)
                        .context("插件源已移除")? = source;
                } else {
                    sources.push(source);
                }
                Ok(())
            })?,
            Action::RemoveSource(url) => self.edit_sources(|sources| {
                let index = sources
                    .iter()
                    .position(|s| s.url == url)
                    .context("插件源已移除")?;
                sources.remove(index);
                Ok(())
            })?,
            Action::EnableSource(url, enabled) => self.edit_sources(|sources| {
                sources
                    .iter_mut()
                    .find(|s| s.url == url)
                    .context("插件源已移除")?
                    .enabled = enabled;
                Ok(())
            })?,
            Action::Discover(query, filter, sort) => {
                self.sync()?;
                ensure!(filter == self.filter, "插件源已变化，请重新搜索");
                self.query = query.trim().to_owned();
                self.sort = sort;
                self.check(Check::Discover { more: false });
            }
            Action::Refresh | Action::RefreshAll => {
                self.sync()?;
                if matches!(action, Action::RefreshAll) {
                    self.filter = None;
                }
                // 先发布本轮筛选，避免发现页在全源检查期间提交旧来源。
                self.publish(false);
                self.check(Check::Refresh);
            }
            Action::Filter(url) => {
                ensure!(
                    url.as_ref().is_none_or(|u| self.origins.contains_key(u)),
                    "该插件源未启用"
                );
                self.filter = url;
            }
            Action::More => {
                self.check(Check::Discover { more: true });
            }
            Action::Detail(id) => self.details(id, None)?,
            Action::History(ticket) => self.history(&ticket)?,
            Action::Choose { id, url } => self.details(id, Some(url))?,
            Action::CloseDetail => {
                self.detail = None;
                self.imports.clear();
                self.shared.lock().history = Arc::default();
            }
            Action::Import(paths) => self.import(paths)?,
            Action::Install(ticket) => {
                // 重复提交同一票据时，仍由原下载回执，不提前报错。
                if let Err(e) = self.install(&ticket)
                    && !self
                        .downloads
                        .values()
                        .any(|d| d.candidate.ticket == ticket)
                {
                    self.install_results.insert(ticket, Err(format!("{e:#}")));
                }
            }
            Action::InstallSelected(tickets) => self.install_selected(tickets)?,
            Action::InstallLocal(tickets) => self.install_local(tickets)?,
            Action::UpdateAll(tickets) => self.update_all(tickets.into_iter().collect())?,
            Action::AutoUpdate(enabled) => {
                self.set_flag(AUTO_UPDATE, DEFAULT_AUTO_UPDATE, enabled)?;
                self.preferences.auto_update = Some(enabled);
            }
            Action::ShowScreenshots(enabled) => {
                self.set_flag(SHOW_SCREENSHOTS, DEFAULT_SHOW_SCREENSHOTS, enabled)?;
                self.preferences.show_screenshots = enabled;
            }
            Action::PluginAutoUpdate(id, enabled) => self.plugin_auto_update(id, enabled)?,
            Action::UninstallSelected(ids, clear_storage) => {
                // 窗口只跟踪一个商店请求，逐项沿用单项卸载并一起回报失败。
                let mut errors = Vec::new();
                for id in ids {
                    let action = Action::Uninstall {
                        id: id.clone(),
                        clear_storage,
                    };
                    if let Err(e) = self.handle(action) {
                        errors.push(format!("{id}：{e:#}"));
                    }
                }
                ensure!(errors.is_empty(), "{}", errors.join("；"));
            }
            Action::Uninstall { id, clear_storage } => {
                ensure!(!self.downloads.contains_key(&id), "该插件正在安装");
                let release = managed::uninstall(&self.root, &id)?.context("插件未安装")?;
                self.detail = None;
                // 安装记录已经生效，即使清理失败也要先让偏好窗口移除该插件。
                let result = (self.refresh)(clear_storage.then_some(release));
                self.records()?;
                result.context("插件已卸载，但未能清除插件数据")?;
            }
        }
        Ok(())
    }

    fn details(&mut self, id: String, chosen: Option<String>) -> Result<()> {
        self.imports.clear();
        let record = self.records.get(&id);
        if let Some((candidate, item)) = self.selected(&id, chosen.as_deref()) {
            self.open(candidate.clone(), item, None);
        } else {
            let release = record
                .and_then(|r| r.current.as_ref())
                .context("插件已不在所选源中")?;
            let candidate = Candidate::saved(release)?;
            let item = candidate.item(record);
            self.open(candidate, item, None);
        }
        Ok(())
    }
}
