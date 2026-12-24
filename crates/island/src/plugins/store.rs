//! 商店串行处理变更；网络、签名、解包及图片解码均在窗口服务之外进行。
mod assets;
mod release;
mod source;
#[cfg(test)]
mod tests;

use crate::config_writer::{ConfigEdit, ConfigWriter, read_file, update_file};
use anyhow::{Context, Result, ensure};
use island::feed::{self, Feed};
use island_core::{
    prefs::store::{Action, Catalog, DEFAULT_AUTO_UPDATE, Item, Source, Status},
    stage::Input,
    view::DecodedImage,
};
use island_script::{
    PluginRouter, Supervisor,
    managed::{self, Mode, Record},
    package,
};
use release::{Candidate, select};
use source::Origin;
use std::{
    collections::{BTreeMap, BTreeSet},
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

const CHECK_INTERVAL: Duration = Duration::from_secs(30 * 60);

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
    Sync,
    CheckUpdates,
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
        let (tx, rx) = mpsc::sync_channel(64);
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
                let _ = fs::create_dir_all(&state.cache);
                let result = state.rescan().and_then(|_| {
                    // 双击冷启动只读本机记录，不能让慢源把导入确认挡在网络请求后。
                    if normal_start {
                        state.publish(true, None);
                        state.check(Check::Refresh);
                    }
                    bootstrap?;
                    // 开发目录、隔离自检和双击导入也会启动商店，只有正常启动才自动更新。
                    if normal_start && state.auto_update == Some(true) {
                        state.update_all(None)?;
                    }
                    Ok(())
                });
                state.finish(result);
                if normal_start && let Err(error) = state.startup_notice(send) {
                    tracing::warn!(%error, "无法读取插件更新提醒记录");
                }
                while let Some(request) = state.receive(&rx, normal_start) {
                    if state.shared.stopping.load(Ordering::Acquire) {
                        break;
                    }
                    match request {
                        Request::Stop => break,
                        Request::Drained(done) => {
                            let _ = done.send(());
                        }
                        Request::CheckUpdates => {
                            if let Ok(local) = state.rescan() {
                                if state.check(Check::Background) || local {
                                    state.publish(false, None);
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
                                Ok(true) => state.publish(false, None),
                                Err(e) if state.error.as_deref() != Some(&format!("{e:#}")) => {
                                    state.finish(Err(e))
                                }
                                Err(_) => {}
                            }
                        }
                        Request::Action(action) => {
                            let install = match &action {
                                Action::Install(t) => Some(t.clone()),
                                _ => None,
                            };
                            if !action.quiet() {
                                state.shared.lock().queued -= 1;
                                state.error = None;
                                if let Some(ticket) = &install {
                                    state.install_errors.remove(ticket);
                                }
                                state.publish(true, install.as_deref());
                            }
                            let result = state.handle(action);
                            if let Some(ticket) = install {
                                let result = result.map_err(|e| format!("{e:#}"));
                                if let Err(error) = &result {
                                    state.install_errors.insert(ticket.clone(), error.clone());
                                }
                                state.last_install = Some((ticket, result));
                                state.publish(false, None);
                            } else {
                                state.finish(result);
                            }
                        }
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
        }
        Ok(())
    }

    pub fn sync(&self) {
        self.shared.sync(&self.tx);
    }

    // 和商店操作共用串行队列，连不占 busy 的图片请求也必须在安装握手前结束。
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

struct State {
    routes: PluginRouter,
    refresh: Box<dyn Fn() + Send>,
    config: Arc<ConfigWriter>,
    shared: Arc<Shared>,
    root: PathBuf,
    cache: PathBuf,
    sources: Vec<Source>,
    next_check: Instant,
    auto_update: Option<bool>,
    origins: BTreeMap<String, Origin>,
    records: BTreeMap<String, Record>,
    query: String,
    discovery_order: Vec<String>,
    filter: Option<String>,
    detail: Option<Detail>,
    icons: BTreeMap<String, Option<Arc<DecodedImage>>>,
    error: Option<String>,
    scan_error: Option<String>,
    install_errors: BTreeMap<String, String>,
    last_install: Option<(String, Result<(), String>)>,
}

impl State {
    fn new(
        routes: &PluginRouter,
        config: &Arc<ConfigWriter>,
        refresh: impl Fn() + Send + 'static,
    ) -> Result<Self> {
        let root = managed::root()?;
        Ok(Self {
            refresh: Box::new(refresh),
            routes: routes.clone(),
            config: config.clone(),
            shared: Arc::default(),
            cache: root.with_file_name("store-cache"),
            root,
            sources: vec![],
            next_check: Instant::now() + CHECK_INTERVAL,
            auto_update: Some(DEFAULT_AUTO_UPDATE),
            origins: BTreeMap::new(),
            records: BTreeMap::new(),
            query: String::new(),
            discovery_order: vec![],
            filter: None,
            detail: None,
            icons: BTreeMap::new(),
            error: None,
            scan_error: None,
            install_errors: BTreeMap::new(),
            last_install: None,
        })
    }

    fn receive(&self, rx: &mpsc::Receiver<Request>, normal_start: bool) -> Option<Request> {
        // 复用商店线程的阻塞等待。没有检查对象就无限等待；图片请求不能推迟检查。
        if !normal_start
            || self.shared.draining.load(Ordering::Acquire)
            || self.origins.is_empty()
            || !self.records.values().any(|r| r.current.is_some())
        {
            return rx.recv().ok();
        }
        match rx.recv_timeout(self.next_check.saturating_duration_since(Instant::now())) {
            Ok(request) => Some(request),
            Err(mpsc::RecvTimeoutError::Timeout) => Some(Request::CheckUpdates),
            Err(mpsc::RecvTimeoutError::Disconnected) => None,
        }
    }

    fn startup_notice(&self, send: impl FnOnce(Input) -> bool) -> Result<()> {
        let catalog = self.shared.lock().catalog.clone();
        if catalog.error.is_some() || catalog.updates.is_empty() {
            return Ok(());
        }
        let path = self.cache.join("notified.json");
        let mut seen: BTreeMap<String, [u32; 3]> = read_file(&path)?
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        // 启动提醒只数在线确认且高于已提醒记录的版本；角标仍含全部待处理项。
        let mut count = 0;
        for item in catalog.updates.iter().filter(|i| {
            i.sources
                .iter()
                .any(|s| self.origins[&s.url].checked.contains(&i.id))
        }) {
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
        let records = managed::scan(&self.root)?
            .into_iter()
            .map(|r| (r.id.clone(), r))
            .collect();
        if self.records == records {
            return Ok(false);
        }
        self.records = records;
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
        let (sources, auto_update) = source::load(&self.config)?;
        let changed = records_changed || self.auto_update != auto_update;
        self.auto_update = auto_update;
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

    fn filtered(&self) -> impl Iterator<Item = &Origin> {
        self.sources
            .iter()
            .filter(|s| self.filter.as_ref().is_none_or(|url| url == &s.url))
            .filter_map(|s| self.origins.get(&s.url))
    }

    fn selected(&self, id: &str, chosen: Option<&str>) -> Option<(&Candidate, Item)> {
        let record = self.records.get(id);
        let installed = record.is_some_and(|r| r.current.is_some());
        // 已安装项可立即使用刚启用源的签名缓存；其他 ID 只允许当前搜索命中的源参与。
        let candidates = self
            .filtered()
            .filter(|o| installed || o.search.visible.contains(id))
            .filter_map(|o| o.items.get(id))
            .flatten();
        select(candidates, record, chosen, |c| {
            self.origins[&c.source.url].checked.contains(id)
        })
    }

    fn discovery_items(&mut self) -> Vec<Item> {
        let mut order = std::mem::take(&mut self.discovery_order);
        for source in &self.sources {
            if let Some(origin) = self.origins.get_mut(&source.url) {
                order.append(&mut origin.search.page);
            }
        }
        // 按首次展示顺序去重，补查恢复的 ID 追加到末尾，缺少可用版本时不占位。
        let mut visible: BTreeSet<_> = self.filtered().flat_map(|o| &o.search.visible).collect();
        order.retain(|id| visible.remove(id));
        order.extend(visible.into_iter().cloned());
        let mut items = Vec::with_capacity(order.len());
        order.retain(|id| {
            let Some((_, item)) = self.selected(id, None) else {
                return false;
            };
            items.push(item);
            true
        });
        self.discovery_order = order;
        items
    }

    fn publish(&mut self, busy: bool, ticket: Option<&str>) {
        let items = self.discovery_items();
        let installed = self.records.values().filter_map(|r| r.current.as_ref());
        let managed: BTreeSet<_> = installed.clone().map(|r| r.id.clone()).collect();
        let origins: Vec<_> = self.filtered().collect();
        let decorate = |mut item: Item| {
            if let Some(image) = self.icons.get(&item.ticket) {
                item.image.clone_from(image);
            }
            if let Some(message) = self.install_errors.get(&item.ticket) {
                item.error = Some(message.clone());
            }
            if ticket == Some(&item.ticket) {
                item.status = Status::Busy;
            }
            item
        };
        let updates: Vec<_> = managed
            .iter()
            .filter_map(|id| self.selected(id, None))
            .filter(|(_, i)| matches!(i.status, Status::Update | Status::Conflict))
            .map(|(_, i)| decorate(i))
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
        let mut catalog = Catalog {
            sources: self.sources.clone(),
            source_errors: self
                .origins
                .iter()
                .filter_map(|(url, o)| Some((url.clone(), o.error.clone()?)))
                .collect(),
            search_errors: origins
                .iter()
                .filter_map(|o| o.search.error.clone())
                .collect(),
            check_errors: origins
                .iter()
                .flat_map(|o| o.lookup_errors.values().cloned())
                .chain(
                    self.auto_update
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
            auto_update: self.auto_update == Some(true),
            managed,
            detail: self.detail.as_ref().map(|d| decorate(d.item.clone())),
            last_install: self.last_install.clone(),
            more: origins.iter().any(|o| o.search.more),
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
        self.publish(false, None);
    }

    fn check(&mut self, check: Check) -> bool {
        if matches!(check, Check::Discover { more: false }) {
            self.discovery_order.clear();
        }
        let shared = &self.shared;
        let silent = check == Check::Background;
        // 仅在请求之间确实让路时补查；最后一个请求返回 304 时无需重查。
        let interrupted = AtomicBool::new(false);
        let keep = || {
            if silent && (shared.draining.load(Ordering::Acquire) || shared.lock().queued > 0) {
                interrupted.store(true, Ordering::Relaxed);
                return false;
            }
            !shared.stopping.load(Ordering::Acquire)
        };
        let query = &self.query;
        let installed: Vec<_> = self
            .records
            .values()
            .filter_map(|r| r.current.as_ref().map(|p| p.id.as_str()))
            .collect();
        // 各源并行；全部未变时不重建快照、不唤醒偏好窗口。
        let changed = &AtomicBool::new(false);
        let single = self.origins.len() == 1;
        thread::scope(|scope| {
            for (url, origin) in &mut self.origins {
                // 新搜索同时作废筛选外的旧结果；热停用当前源后不能沿用别的词的页码。
                match check {
                    Check::Discover { more: false } => {
                        origin.search = Default::default();
                        origin
                            .lookup_errors
                            .retain(|id, _| installed.contains(&id.as_str()));
                    }
                    Check::Discover { more: true } if !origin.search.more => continue,
                    Check::Refresh | Check::Background if installed.is_empty() => break,
                    _ => {}
                }
                if !silent && self.filter.as_ref().is_some_and(|s| s != url) {
                    continue;
                }
                let source = self
                    .sources
                    .iter()
                    .find(|s| &s.url == url)
                    .expect("enabled source");
                let installed = &installed;
                let mut check_source = move || {
                    if !keep() {
                        return;
                    }
                    if let Check::Discover { .. } = check {
                        origin.discover(source, query, keep);
                    } else {
                        match origin.updates(source, installed, silent, keep) {
                            Ok(true) => changed.store(true, Ordering::Relaxed),
                            Err(e) if !silent => origin.error = Some(format!("{e:#}")),
                            _ => {}
                        }
                    }
                };
                // 默认单源沿用商店后台线程及其连接池，多源才并行分派。
                if single {
                    check_source();
                } else {
                    scope.spawn(check_source);
                }
            }
        });
        if interrupted.load(Ordering::Relaxed) {
            // 只有本线程能消费排队操作。先处理它们，队列排空后立即补查。
            self.next_check = Instant::now();
        } else if silent || check == Check::Refresh && self.filter.is_none() {
            self.next_check = Instant::now() + CHECK_INTERVAL;
        }
        changed.load(Ordering::Relaxed)
    }

    fn download(&self, candidate: &Candidate) -> Result<()> {
        let r = &candidate.package.release;
        // 一次安装只请求选定源，直接把该源的失败原因交给用户。
        let origin = self
            .origins
            .get(&candidate.source.url)
            .context("插件源已停用")?;
        let feed = origin.feed.as_ref().context("插件源离线，请刷新")?;
        // 下架不会删除包文件。静默检查发现未安装项变更后，在用户确认时才复查上架状态。
        if !origin.checked.contains(&r.id) {
            ensure!(
                feed.versions(&r.id)?.iter().any(|v| v.version == r.version),
                "发行信息已变化，请刷新"
            );
        }
        let bytes = feed
            .download(&r.id, &r.version)
            .with_context(|| format!("从「{}」下载失败", candidate.source.name))?;
        ensure!(!self.shared.stopping.load(Ordering::Acquire), "商店已关闭");
        self.apply_package(candidate, &bytes)
    }

    fn apply_package(&self, c: &Candidate, bytes: &[u8]) -> Result<()> {
        let id = &c.package.release.id;
        let current = self.records.get(id).and_then(|r| r.current.as_ref());
        if !c.install(
            &self.root,
            bytes,
            current.map_or(Mode::Manual, Mode::Update),
        )? {
            return Ok(());
        }
        let enabled = if current.is_none() {
            enable_new(&self.config, id)
        } else {
            Ok(())
        };
        // 在线安装和本地导入共用热重载；是否启动由现有启用与隔离策略决定。
        (self.refresh)();
        enabled
    }

    fn update_all(&mut self, mut tickets: Option<BTreeSet<String>>) -> Result<()> {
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
            if item.status != Status::Update {
                continue;
            }
            let confirmed = if let Some(tickets) = &mut tickets {
                tickets.remove(&item.ticket)
            } else {
                // 离线缓存、查询失败、旧清单失效或换签都留给用户手动确认。
                let origin = &self.origins[&candidate.source.url];
                self.auto_update == Some(true)
                    && origin.checked.contains(&id)
                    && old.key == candidate.package.key
                    && Candidate::saved(old).is_ok()
            };
            if !confirmed {
                continue;
            }
            self.install_batch_item(candidate.clone())?;
        }
        ensure!(
            tickets.is_none_or(|pending| pending.is_empty()),
            "部分更新已变化，请刷新后重试"
        );
        Ok(())
    }

    fn install_selected(&mut self, tickets: Vec<String>) -> Result<()> {
        let mut pending = BTreeSet::from_iter(tickets);
        // 只认发现列表里可新装的原票据。配置或记录可能在排队、下载期间变化，逐项重新选版。
        let shown = self.shared.lock().catalog.clone();
        self.sync()?;
        for item in &shown.items {
            if self.shared.stopping.load(Ordering::Acquire) {
                break;
            }
            if item.status == Status::Install
                && pending.contains(&item.ticket)
                && let Some((candidate, current)) = self.selected(&item.id, None)
                && current.status == Status::Install
                && current.ticket == item.ticket
            {
                pending.remove(&item.ticket);
                self.install_batch_item(candidate.clone())?;
            }
        }
        ensure!(pending.is_empty(), "部分插件已变化，请刷新后重试");
        Ok(())
    }

    fn install_batch_item(&mut self, candidate: Candidate) -> Result<()> {
        self.install_errors.remove(&candidate.ticket);
        self.publish(true, Some(&candidate.ticket));
        if let Err(e) = self.download(&candidate) {
            self.install_errors
                .insert(candidate.ticket, format!("{e:#}"));
        }
        self.sync()?;
        Ok(())
    }

    fn install(&mut self, ticket: &str) -> Result<()> {
        let result = if self
            .detail
            .as_ref()
            .is_some_and(|d| d.item.ticket == ticket && d.local.is_some())
        {
            self.records()?;
            let detail = self.detail.as_ref().expect("已确认本地包详情");
            let c = &detail.selected;
            ensure!(
                matches!(
                    c.item(self.records.get(&detail.item.id)).status,
                    Status::Install | Status::Update
                ),
                "此包无法安装"
            );
            self.apply_package(c, detail.local.as_deref().expect("local import"))
        } else {
            self.sync()?;
            let chosen = self
                .detail
                .as_ref()
                .filter(|d| d.item.ticket == ticket)
                .and_then(|d| d.item.selected_url.as_deref());
            let id = self
                .filtered()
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
            self.download(candidate)
        };
        self.records()?;
        result
    }

    fn edit_sources(&mut self, edit: impl FnOnce(&mut Vec<Source>) -> Result<()>) -> Result<()> {
        let sources = source::edit(&self.config, edit)?;
        self.configure(sources);
        Ok(())
    }

    fn open(&mut self, candidate: Candidate, mut item: Item, local: Option<Vec<u8>>) {
        let feed = self
            .origins
            .get(&candidate.source.url)
            .and_then(|o| o.feed.as_ref());
        item.readme = assets::readme(&candidate, feed, local.as_deref());
        if candidate.package.release.store.icon.is_some() {
            item.image = assets::image(&self.cache, &candidate, feed, local.as_deref(), None).ok();
        }
        self.detail = Some(Detail {
            selected: candidate,
            local,
            item,
        });
    }

    fn screenshot(&mut self, index: usize) {
        let Some(detail) = self.detail.as_mut() else {
            return;
        };
        let shots = &mut detail.item.screenshots;
        let Some(shot) = shots.get(index) else {
            return;
        };
        if shot.image.is_some() {
            return;
        }
        // 画廊只显示一张图。翻页复用已验签的磁盘缓存，不让多张 64 MiB 原图在两进程常驻。
        for shot in shots.iter_mut() {
            shot.image = None;
        }
        let shot = &mut shots[index];
        shot.image = assets::image(&self.cache, &detail.selected, None, None, Some(index)).ok();
        shot.failed = shot.image.is_none();
    }

    fn icons(&mut self, ids: Vec<String>) {
        let mut visible = BTreeMap::new();
        for id in ids {
            let Some((candidate, _)) = self.selected(&id, None) else {
                continue;
            };
            if candidate.package.release.store.icon.is_none()
                || self.shared.stopping.load(Ordering::Acquire)
            {
                continue;
            }
            let image = self
                .icons
                .get(&candidate.ticket)
                .cloned()
                .unwrap_or_else(|| {
                    let feed = self
                        .origins
                        .get(&candidate.source.url)
                        .and_then(|o| o.feed.as_ref());
                    assets::image(&self.cache, candidate, feed, None, None).ok()
                });
            visible.insert(candidate.ticket.clone(), image);
        }
        self.icons = visible;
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
            Action::Discover(query, filter) => {
                self.sync()?;
                ensure!(filter == self.filter, "插件源已变化，请重新搜索");
                self.query = query.trim().to_owned();
                self.check(Check::Discover { more: false });
            }
            Action::Refresh | Action::RefreshAll => {
                self.sync()?;
                if matches!(action, Action::RefreshAll) {
                    self.filter = None;
                }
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
            Action::Choose { id, url } => self.details(id, Some(url))?,
            Action::CloseDetail => self.detail = None,
            Action::Visible(ids) => self.icons(ids),
            Action::Screenshot(i) => self.screenshot(i),
            Action::Import(path) => {
                self.detail = None;
                let bytes = island_script::package::read_file(&path)?;
                let name = path
                    .file_name()
                    .context("缺少插件包文件名")?
                    .to_string_lossy();
                let candidate = Candidate::local(&bytes, &name)?;
                let mut item = candidate.item(self.records.get(&candidate.package.release.id));
                // 确认本地包前不访问包内声明的外部截图地址。
                item.screenshots.clear();
                self.open(candidate, item, Some(bytes));
            }
            Action::Install(ticket) => self.install(&ticket)?,
            Action::InstallSelected(tickets) => self.install_selected(tickets)?,
            Action::UpdateAll(tickets) => self.update_all(Some(tickets.into_iter().collect()))?,
            Action::AutoUpdate(enabled) => {
                self.config.submit(vec![ConfigEdit::new(
                    &[source::AUTO_UPDATE],
                    Some(&DEFAULT_AUTO_UPDATE.into()),
                    Some(&enabled.into()),
                )])?;
                self.config.flush()?;
                self.auto_update = Some(enabled);
            }
            Action::Uninstall(id) => {
                ensure!(
                    self.records.get(&id).is_some_and(|r| r.current.is_some()),
                    "插件未安装"
                );
                managed::uninstall(&self.root, &id)?;
                self.detail = None;
                (self.refresh)();
                self.records()?;
            }
        }
        Ok(())
    }

    fn details(&mut self, id: String, chosen: Option<String>) -> Result<()> {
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
