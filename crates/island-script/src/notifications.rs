//! 宿主按生效的来源同步 Windows 通知。业务解析、Channel 和发布留给插件。
#[cfg(test)]
mod tests;
mod windows;

use crate::{GenerationState, PluginEvent, package::sha256, pump::Apartment};
use mlua::{Lua, Table};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::{
        Arc, Mutex, Weak,
        mpsc::{self, SyncSender},
    },
    thread,
};

pub(crate) type Grants = BTreeMap<String, BTreeSet<String>>;
// 只作全应用订阅的配置键和状态键，不能作为 AUMID 交给 Windows。
pub(crate) const ALL: &str = "*";
pub(crate) const EXCEPT: &str = "*-";
type Apps = BTreeMap<String, Option<String>>;
type Id = (u64, u64); // 代次、代内订阅号
type Digests = BTreeMap<String, String>;
type Statuses = BTreeMap<String, &'static str>;

pub(crate) fn valid_source(name: &str) -> bool {
    !name.is_empty() && name.trim() == name && !name.contains(['*', '\0'])
}

pub(crate) fn marker(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

#[derive(Default)]
pub(crate) struct Activation {
    pub keys: Vec<String>,
    pub origins: Vec<String>,
}

pub(crate) fn valid_origin(s: &str) -> bool {
    // 只允许明确的应用协议和主机名；不能把盘符、文件、网页或任意路径当入口。
    let Some((scheme, host)) = s.split_once("://") else {
        return false;
    };
    scheme.len() > 1
        && !matches!(
            scheme,
            "file" | "http" | "https" | "ftp" | "shell" | "ws" | "wss"
        )
        && !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        && url::Url::parse(s).is_ok_and(|uri| uri.scheme() == scheme)
}

struct Toast {
    source: String,
    group: String,
    tag: String,
    texts: Vec<String>,
    avatar: Option<String>,
    has_inline_image: bool,
    activation: BTreeMap<String, String>,
    launch: Option<String>,
}

// 首次读取只保留指纹；同组同标签是原位替换。无标签项用内容和重数区分，不能依赖返回顺序。
type Items = BTreeMap<String, (String, Arc<Toast>)>;

fn snapshot(rows: Vec<Toast>) -> Items {
    let mut items = Items::new();
    let mut counts = BTreeMap::new();
    for row in rows {
        let content = (
            &row.texts,
            &row.avatar,
            row.has_inline_image,
            &row.activation,
            &row.launch,
        );
        let digest = sha256(&serde_json::to_vec(&content).expect("通知内容"));
        let anonymous = row.tag.is_empty().then_some(&digest);
        let key = sha256(
            &serde_json::to_vec(&(&row.source, &row.group, &row.tag, anonymous)).expect("字符串键"),
        );
        let count = counts.entry(key.clone()).or_insert(0);
        *count += 1;
        items.insert(format!("{key}-{count}"), (digest, Arc::new(row)));
    }
    items
}

struct Feed {
    owner: Id,
    status: &'static str,
    baseline: Digests,
    live: Items,
}

impl Feed {
    fn new(owner: Id, status: &'static str) -> Self {
        Self {
            owner,
            status,
            baseline: Digests::new(),
            live: Items::new(),
        }
    }

    fn refresh(&mut self, result: Result<Items, &'static str>) -> bool {
        let old = self.status;
        let mut items = match result {
            Ok(items) => items,
            Err(status) => {
                self.status = status;
                self.baseline.clear();
                self.live.clear();
                return old != status;
            }
        };
        self.status = "ready";
        if old != "ready" {
            self.baseline = items.into_iter().map(|(k, (hash, _))| (k, hash)).collect();
            return true;
        }
        // 曾移除或更新的历史项不再属于基线，之后重新出现也应投递。
        self.baseline
            .retain(|id, hash| items.get(id).is_some_and(|(h, _)| h == hash));
        items.retain(|id, _| !self.baseline.contains_key(id));
        // 复用未变项的实例。撤回再出现即使内容相同也属于新实例，旧动作不应复活。
        let mut changed = items.len() != self.live.len();
        for (id, (hash, row)) in &mut items {
            if let Some((old, previous)) = self.live.get(id)
                && old == hash
            {
                *row = previous.clone();
            } else {
                changed = true;
            }
        }
        self.live = items;
        changed
    }
}

pub(crate) struct Seen {
    sources: Statuses,
    items: BTreeMap<String, Weak<Toast>>,
}

struct Watch {
    generation: Weak<GenerationState>,
    key: String,
    source: Option<String>,
    default_enabled: bool,
    activation: Arc<Activation>,
    seen: Option<Seen>,
}

impl Watch {
    fn sources<'a>(&'a self, grants: Option<&'a Grants>) -> impl Iterator<Item = &'a String> {
        // 未配置才用插件声明的默认值。显式空数组表示全关，配置不可读时也不接收。
        let selected = grants.and_then(|g| g.get(&self.key));
        let default = self.default_enabled && grants.is_some() && selected.is_none();
        selected
            .into_iter()
            .flatten()
            // 旧的 fallback 只匹配逐项选择的应用，不能借用全应用开关。
            .filter(|s| match &self.source {
                Some(wanted) => wanted == *s,
                None => valid_source(s),
            })
            .chain(self.source.iter().filter(move |_| default))
    }

    fn statuses(
        &self,
        id: Id,
        grants: Option<&Grants>,
        feeds: &BTreeMap<String, Feed>,
    ) -> Statuses {
        if self.source.as_deref() == Some(ALL) && feeds.get(ALL).is_some_and(|f| f.owner == id) {
            return feeds
                .iter()
                .filter(|(s, f)| f.owner == id && (*s == ALL || f.status != "starting"))
                .map(|(source, feed)| (source.clone(), feed.status))
                .collect();
        }
        self.sources(grants)
            .map(|s| {
                let feed = &feeds[s];
                let status = if feed.owner == id {
                    feed.status
                } else {
                    "standby"
                };
                (s.clone(), status)
            })
            .collect()
    }

    fn notify(&self) {
        if let Some(state) = self.generation.upgrade() {
            state.inbox.push(PluginEvent::Notifications);
        }
    }
}

#[derive(Default)]
struct Registry {
    grants: Option<Grants>,
    watches: BTreeMap<Id, Watch>,
    feeds: BTreeMap<String, Feed>,
    apps: Apps,
    excluded: BTreeSet<String>,
    revision: u64,
    wake: Option<SyncSender<()>>,
}

impl Registry {
    fn routes(&self) -> BTreeMap<String, Id> {
        // 专属适配优先于用户点名的 fallback；同级不依赖线程启动顺序。
        let mut order: Vec<_> = self.watches.iter().collect();
        order.sort_by_key(|(id, w)| (w.source.is_none(), &w.key, id.1));
        let mut routes = BTreeMap::new();
        for (&id, watch) in order {
            for source in watch.sources(self.grants.as_ref()) {
                routes.entry(source.clone()).or_insert(id);
            }
        }
        routes
    }

    fn exclusions(&self, owner: Id) -> BTreeSet<String> {
        // 单列的应用不走本插件的全应用订阅。已保存的例外在专属订阅取消或插件升级后仍有效。
        let named = self
            .watches
            .range((owner.0, 0)..=(owner.0, u64::MAX))
            .filter_map(|(_, w)| w.source.as_deref().filter(|s| *s != ALL));
        let disabled = self
            .grants
            .as_ref()
            .and_then(|g| g.get(&self.watches[&owner].key))
            .into_iter()
            .flatten()
            .filter_map(|s| s.strip_prefix(EXCEPT));
        named.chain(disabled).map(str::to_owned).collect()
    }

    fn include_apps<'a>(
        &self,
        routes: &mut BTreeMap<String, Id>,
        owner: Id,
        sources: impl Iterator<Item = &'a String>,
    ) {
        for source in sources {
            if !self.excluded.contains(source) {
                routes.entry(source.clone()).or_insert(owner);
            }
        }
    }

    fn assign(&mut self, routes: BTreeMap<String, Id>, initial: &'static str) -> bool {
        let mut changed = false;
        let mut feeds = BTreeMap::new();
        for (source, owner) in routes {
            let feed = self.feeds.remove(&source).filter(|f| f.owner == owner);
            feeds.insert(
                source,
                feed.unwrap_or_else(|| {
                    changed = true;
                    Feed::new(owner, initial)
                }),
            );
        }
        changed |= !self.feeds.is_empty();
        self.feeds = feeds;
        changed
    }

    // 系统权限和监听器属于整个进程；单个应用的历史读取失败才只影响本来源。
    fn invalidate(&mut self, status: &'static str) {
        if let Some(owner) = self.feeds.get(ALL).map(|f| f.owner) {
            self.apps.clear();
            self.feeds.retain(|s, f| s == ALL || f.owner != owner);
        }
        for feed in self.feeds.values_mut() {
            if feed.refresh(Err(status)) {
                self.watches[&feed.owner].notify();
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Hub(Mutex<Registry>);

impl Hub {
    // 偏好只展示插件声明的开关，不列出通知中心里动态发现的应用。
    pub fn choices(&self, handle: u64) -> (BTreeMap<String, bool>, Vec<String>) {
        let r = self.0.lock().expect("通知订阅");
        let mut choices = BTreeMap::new();
        let mut defaults = BTreeSet::new();
        for (_, w) in r.watches.range((handle, 0)..=(handle, u64::MAX)) {
            if let Some(source) = &w.source {
                let enabled = w.sources(r.grants.as_ref()).next().is_some();
                *choices.entry(source.clone()).or_default() |= enabled;
                if w.default_enabled {
                    defaults.insert(source.clone());
                }
            }
        }
        (choices, defaults.into_iter().collect())
    }

    pub fn configure(self: &Arc<Self>, grants: Option<Grants>) {
        let mut r = self.0.lock().expect("通知订阅");
        if r.grants != grants {
            r.grants = grants;
            self.route(&mut r);
        }
    }

    pub fn add(
        self: &Arc<Self>,
        state: &Arc<GenerationState>,
        id: u64,
        key: String,
        source: Option<String>,
        default_enabled: bool,
        activation: Activation,
    ) {
        let mut r = self.0.lock().expect("通知订阅");
        if state.is_active() {
            r.watches.insert(
                (state.handle, id),
                Watch {
                    generation: Arc::downgrade(state),
                    key,
                    source,
                    default_enabled,
                    activation: Arc::new(activation),
                    seen: None,
                },
            );
            self.route(&mut r);
        }
    }

    pub fn remove(self: &Arc<Self>, handle: u64, subscription: Option<u64>) {
        let mut r = self.0.lock().expect("通知订阅");
        let before = r.watches.len();
        r.watches
            .retain(|&(g, i), _| g != handle || subscription.is_some_and(|id| id != i));
        if r.watches.len() != before {
            self.route(&mut r);
        }
    }

    fn route(self: &Arc<Self>, r: &mut Registry) {
        let mut routes = r.routes();
        let owner = routes.get(ALL).copied();
        let excluded = owner.map(|id| r.exclusions(id)).unwrap_or_default();
        // 新应用可能尚在首次读取，排除条件变化也要废弃在途结果。
        let exclusions_changed = excluded != r.excluded;
        r.excluded = excluded;
        // 交接时只重建变更来源的基线；全应用订阅换代不能继承上一代的应用列表。
        if let Some(owner) = owner
            && r.feeds.get(ALL).is_some_and(|f| f.owner == owner)
        {
            // 枚举和逐应用读取之间可能刚收到首条通知。即使上次枚举漏掉它，也必须按交接处理。
            r.include_apps(&mut routes, owner, r.apps.keys().chain(r.feeds.keys()));
        } else {
            r.apps.clear();
        }
        let changed = r.assign(routes, "starting");
        for (&id, watch) in &r.watches {
            if watch
                .seen
                .as_ref()
                .is_none_or(|seen| seen.sources != watch.statuses(id, r.grants.as_ref(), &r.feeds))
            {
                watch.notify();
            }
        }
        // 未匹配和候补订阅不使正在读取的快照失效，也不唤醒 Windows 后端。
        if !changed && !exclusions_changed {
            return;
        }
        r.revision += 1;
        if let Some(wake) = &r.wake {
            let _ = wake.try_send(());
        } else if !r.feeds.is_empty() {
            let (tx, rx) = mpsc::sync_channel(1);
            let hub = self.clone();
            let wake = tx.clone();
            match thread::Builder::new()
                .name("Island notifications".into())
                .spawn(move || hub.run(wake, rx))
            {
                Ok(_) => r.wake = Some(tx),
                Err(_) => r.invalidate("unavailable"),
            }
        }
    }

    fn run(&self, tx: SyncSender<()>, rx: mpsc::Receiver<()>) {
        let com = Apartment::new();
        let Some(_signal) = com.as_ref().ok().and_then(|_| windows::listen(tx)) else {
            // 失败时释放工作线程，下一次有效路由变化可重新注册，无需定时重试。
            let mut r = self.0.lock().expect("通知订阅");
            r.wake = None;
            r.invalidate("unavailable");
            return;
        };
        while self.scan_with(windows::apps, windows::read) {
            if rx.recv().is_err() {
                return;
            }
        }
    }

    fn scan_with(
        &self,
        discover: impl FnOnce() -> Result<Apps, &'static str>,
        mut read: impl FnMut(&str, &Activation) -> Result<Items, &'static str>,
    ) -> bool {
        let mut r = self.0.lock().expect("通知订阅");
        if r.feeds.is_empty() {
            r.wake = None;
            return false;
        }
        let revision = r.revision;
        let mut routes = r.routes();
        let discovery = if let Some(&owner) = routes.get(ALL) {
            drop(r);
            let result = discover();
            r = self.0.lock().expect("通知订阅");
            if let Err("denied") = result {
                r.invalidate("denied");
                return true;
            }
            if r.revision != revision {
                return true;
            }
            if let Ok(apps) = &result {
                r.include_apps(&mut routes, owner, apps.keys());
            }
            Some(result)
        } else {
            None
        };
        let mut results = Vec::with_capacity(routes.len());
        for (source, owner) in &routes {
            if source == ALL {
                continue;
            }
            let activation = r.watches[owner].activation.clone();
            // WinRT 调用期间不持锁。重配或换代时废弃在途结果，由合并信号再读。
            drop(r);
            let result = read(source, &activation);
            r = self.0.lock().expect("通知订阅");
            if let Err("denied") = result {
                r.invalidate("denied");
                return true;
            }
            if r.revision != revision {
                return true;
            }
            results.push((source.clone(), result));
        }
        // 整轮读取完成再发布，避免提前报告 ready，或在后一个应用发现撤权前交出正文。
        if let Some(discovery) = discovery {
            let (apps, status) = match discovery {
                Ok(apps) => (apps, "ready"),
                Err(status) => (Apps::new(), status),
            };
            // 只有全局基线建好后才出现的应用，第一条通知才算新增项。
            let old = r.feeds[ALL].status;
            let changed = r.assign(routes, old);
            r.apps = apps;
            let all = r.feeds.get_mut(ALL).expect("全应用订阅");
            all.status = status;
            let owner = all.owner;
            if changed || old != status {
                r.watches[&owner].notify();
            }
        }
        for (source, result) in results {
            let feed = r.feeds.get_mut(&source).expect("同一轮来源");
            let owner = feed.owner;
            if feed.refresh(result) {
                r.watches[&owner].notify();
            }
        }
        true
    }

    // 按插件实际消费的上次状态求差，积压时新增后又撤回的内容不会迟到。
    pub fn pending(&self, id: Id) -> Option<(Batch, Seen)> {
        let registry = self.0.lock().expect("通知订阅");
        let Registry {
            grants,
            watches,
            feeds,
            apps,
            ..
        } = &*registry;
        let watch = watches.get(&id)?;
        let mut next = Seen {
            sources: watch.statuses(id, grants.as_ref(), feeds),
            items: BTreeMap::new(),
        };
        let mut batch = Batch::default();
        for (source, &status) in &next.sources {
            if status != "ready" || source == ALL {
                continue;
            }
            let name = if watch.source.as_deref() == Some(ALL) {
                apps.get(source).and_then(Option::as_ref)
            } else {
                None
            };
            for (key, (_, row)) in &feeds[source].live {
                let current = Arc::downgrade(row);
                let item = || (key.clone(), row.clone(), name.cloned());
                match watch.seen.as_ref().and_then(|s| s.items.get(key)) {
                    None => batch.added.push(item()),
                    Some(old) if !old.ptr_eq(&current) => batch.updated.push(item()),
                    _ => (),
                }
                next.items.insert(key.clone(), current);
            }
        }
        if let Some(last) = &watch.seen {
            if last.sources == next.sources
                && last.items.len() == next.items.len()
                && batch.added.is_empty()
                && batch.updated.is_empty()
            {
                return None;
            }
            batch.removed.extend(
                last.items
                    .keys()
                    .filter(|k| !next.items.contains_key(*k))
                    .cloned(),
            );
        }
        batch.sources = next.sources.clone();
        Some((batch, next))
    }

    pub fn accept(&self, id: Id, next: Seen) -> bool {
        let mut registry = self.0.lock().expect("通知订阅");
        let Registry {
            grants,
            watches,
            feeds,
            ..
        } = &mut *registry;
        let Some(watch) = watches.get_mut(&id) else {
            return false;
        };
        // 生成 Lua 表时可能在读头像。此时批次已释放强引用，失效的实例不能交给插件。
        // 放弃整批时不推进消费位置，仍有效的其他应用会重新计算差异。
        if next.sources != watch.statuses(id, grants.as_ref(), feeds)
            || next.items.values().any(|item| item.strong_count() == 0)
        {
            watch.notify();
            return false;
        }
        watch.seen = Some(next);
        true
    }
}

#[derive(Default)]
pub(crate) struct Batch {
    sources: Statuses,
    added: Vec<(String, Arc<Toast>, Option<String>)>,
    updated: Vec<(String, Arc<Toast>, Option<String>)>,
    removed: Vec<String>,
}

impl Batch {
    pub(crate) fn removed(&self) -> &[String] {
        &self.removed
    }

    pub fn table(
        self,
        lua: &Lua,
        user_action: &Rc<Cell<bool>>,
        on_open: Rc<dyn Fn(&str)>,
    ) -> mlua::Result<Table> {
        let batch = lua.create_table()?;
        batch.set("sources", self.sources)?;
        batch.set("removed", self.removed)?;
        for (name, rows) in [("added", self.added), ("updated", self.updated)] {
            let list = lua.create_table_with_capacity(rows.len(), 0)?;
            for (id, row, app_name) in rows {
                let item = lua.create_table()?;
                let opened = id.clone();
                item.set("id", id.as_str())?;
                item.set("source", row.source.as_str())?;
                item.set("app_name", app_name)?;
                item.set("tag", row.tag.as_str())?;
                item.set("group", row.group.as_str())?;
                item.set("has_inline_image", row.has_inline_image)?;
                if !row.activation.is_empty() {
                    let markers = row.activation.iter().map(|(k, v)| (k.as_str(), v.as_str()));
                    item.set("activation", lua.create_table_from(markers)?)?;
                }
                if row.launch.is_some() {
                    // 闭包不延长通知的寿命；失去来源、替换或撤回后无法取得原 URI。
                    let target = Arc::downgrade(&row);
                    let allowed = user_action.clone();
                    let notify_open = on_open.clone();
                    item.set(
                        "activate",
                        lua.create_function(move |_, ()| {
                            if allowed.replace(false)
                                && let Some(row) = target.upgrade()
                                && let Some(uri) = &row.launch
                                && windows::activate(uri)
                            {
                                notify_open(&opened);
                                return Ok(Some(true));
                            }
                            Ok(None)
                        })?,
                    )?;
                }
                // 只在插件消费新增或替换时加载头像，建基线、重复唤醒和撤回不读图。
                if let Some(bytes) = row.avatar.as_deref().and_then(windows::avatar) {
                    item.set("avatar", lua.create_string(bytes)?)?;
                }
                item.set(
                    "texts",
                    lua.create_sequence_from(row.texts.iter().map(String::as_str))?,
                )?;
                list.raw_push(item)?;
            }
            batch.set(name, list)?;
        }
        Ok(batch)
    }
}
