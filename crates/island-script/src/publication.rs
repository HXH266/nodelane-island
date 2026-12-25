//! Publication state owned by a single plugin thread.
use crate::{
    host::{HostAction, HostActions},
    mailbox::{CAPACITY, Sender, TRANSIENT_PREFIX, next_revision},
    ui::{self, Action, Actions},
};
use island_core::{
    activity::{
        ActivityId, ActivitySnapshot, AlertEndReason, AlertId, AlertSnapshot,
        DEFAULT_ACTIVITY_CHANNEL, DEFAULT_ALERT_CHANNEL, DEFAULT_ALERT_TTL, HostCommand,
        InterruptionLevel, PublicationLifetime, TransientAnchor, TransientSnapshot, TransientStart,
    },
    arbiter::Owner,
    geometry::Point,
    layout::{NodeId, ViewPath},
    view::{Color, Key, Size},
};
use mlua::{Error, Function, Lua, Result, Table, UserData, UserDataFields, UserDataMethods, Value};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, hash_map::Entry},
    rc::{Rc, Weak},
    sync::Arc,
    time::Duration,
};

struct Publication<T> {
    spec: T,
    actions: Actions,
    // 只有临时岛和被引用的 Activity 需要跨线程身份。更新沿用，结束或同 ID 重发立即失效。
    identity: Option<Arc<()>>,
}

type Live<T> = Rc<RefCell<Publication<T>>>;

struct Registry<T> {
    live: RefCell<HashMap<ActivityId, Live<T>>>,
    out: Sender,
}

impl<T> Registry<T> {
    fn new(out: Sender) -> Rc<Self> {
        Rc::new(Self {
            live: RefCell::default(),
            out,
        })
    }

    fn insert(
        self: &Rc<Self>,
        id: ActivityId,
        spec: T,
        (command, actions): (HostCommand, Actions),
    ) -> Handle<T> {
        let handle = self.track(id, spec, actions, None);
        self.out.send(command);
        handle
    }

    fn track(
        self: &Rc<Self>,
        id: ActivityId,
        spec: T,
        actions: Actions,
        identity: Option<Arc<()>>,
    ) -> Handle<T> {
        let live = Rc::new(RefCell::new(Publication {
            spec,
            actions,
            identity,
        }));
        let handle = Handle {
            id: id.clone(),
            registry: Rc::downgrade(self),
            live: Rc::downgrade(&live),
        };
        self.live.borrow_mut().insert(id, live);
        handle
    }
}

// Only the registry owns a live publication. A callback may capture its Lua handle,
// finish it, or publish its replacement while a View is being evaluated.
struct Handle<T> {
    id: ActivityId,
    registry: Weak<Registry<T>>,
    live: Weak<RefCell<Publication<T>>>,
}

impl<T: Clone> Handle<T> {
    fn spec(&self) -> Option<T> {
        Some(self.live.upgrade()?.borrow().spec.clone())
    }

    fn update(&self, spec: T, (command, actions): (HostCommand, Actions)) {
        if let (Some(live), Some(registry)) = (self.live.upgrade(), self.registry.upgrade()) {
            let mut live = live.borrow_mut();
            live.spec = spec;
            live.actions = actions;
            drop(live);
            registry.out.send(command);
        }
    }

    fn withdraw(&self, command: fn(ActivityId) -> HostCommand) {
        if self.live.strong_count() != 0
            && let Some(registry) = self.registry.upgrade()
        {
            registry.live.borrow_mut().remove(&self.id);
            registry.out.send(command(self.id.clone()));
        }
    }
}

pub(crate) fn merge(lua: &Lua, base: &Table, patch: Option<&Table>) -> Result<Table> {
    let merged = lua.create_table()?;
    for source in std::iter::once(base).chain(patch) {
        source.for_each(|k: Value, v: Value| merged.raw_set(k, v))?;
    }
    merged.set_metatable(base.metatable())?;
    Ok(merged)
}

fn accent(spec: &Table) -> Result<Option<Color>> {
    spec.get::<Option<String>>("accent")?
        .as_deref()
        .map(ui::color)
        .transpose()
}

fn activity_channel(spec: &Table) -> Result<Arc<str>> {
    Ok(spec
        .get::<Option<String>>("channel")?
        .as_deref()
        .unwrap_or(DEFAULT_ACTIVITY_CHANNEL)
        .into())
}

#[derive(Clone)]
struct Activity {
    icon: Option<island_core::view::View>,
    // view 可重入 set。各层状态副本共享当前文档，按实际发布顺序续接代次。
    editor: Rc<Cell<Option<(Key, u64)>>>,
    channel: Arc<str>,
    priority: u8,
    accent: Option<Color>,
    state: Table,
    view: Option<Function>,
}

impl Activity {
    fn new(lua: &Lua, spec: Table) -> Result<Self> {
        let state = match spec.get::<Option<Table>>("state")? {
            Some(state) => merge(lua, &state, None)?,
            None => lua.create_table()?,
        };
        Ok(Self {
            editor: Rc::default(),
            icon: lua
                .app_data_ref::<island_core::view::View>()
                .map(|icon| icon.clone()),
            channel: activity_channel(&spec)?,
            priority: spec
                .get::<Option<i64>>("priority")?
                .unwrap_or(50)
                .clamp(0, 100) as u8,
            accent: accent(&spec)?,
            state,
            view: spec.get("view")?,
        })
    }

    fn snapshot(&self, id: &ActivityId) -> Result<(HostCommand, Actions)> {
        let (active, prevent_auto_hide, mut views, mut actions) = match &self.view {
            Some(view) => {
                let table = view.call(&self.state)?;
                let active = ui::flag(&table, "active")?.unwrap_or(false);
                let prevent_auto_hide = ui::flag(&table, "prevent_auto_hide")?.unwrap_or(false);
                let (views, actions) = ui::views(table)?;
                (active, prevent_auto_hide, views, actions)
            }
            None => Default::default(),
        };
        let document = actions.bind_editor(views.expanded.bottom.as_mut(), self.editor.take());
        self.editor.set(document);
        views.plugin_icon = self.icon.clone();
        let snapshot = ActivitySnapshot {
            id: id.clone(),
            channel: self.channel.clone(),
            priority: self.priority,
            active,
            prevent_auto_hide,
            accent: self.accent,
            views,
        };
        Ok((HostCommand::Upsert(Box::new(snapshot)), actions))
    }
}

impl UserData for Handle<Activity> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("state", |lua, this| {
            this.spec().map(|a| merge(lua, &a.state, None)).transpose()
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("set", |lua, this, patch: Table| {
            if let Some(mut activity) = this.spec() {
                activity.state = merge(lua, &activity.state, Some(&patch))?;
                let snapshot = activity.snapshot(&this.id)?;
                this.update(activity, snapshot);
            }
            Ok(())
        });
        methods.add_method("finish", |_, this, ()| {
            this.withdraw(HostCommand::End);
            Ok(())
        });
    }
}

type ActivityTarget = (ActivityId, std::sync::Weak<()>);

fn own_activity(handle: &mlua::AnyUserData, plugin: &str) -> Result<ActivityTarget> {
    let activity = handle.borrow::<Handle<Activity>>()?;
    let live = activity
        .live
        .upgrade()
        .filter(|_| activity.id.plugin.as_ref() == plugin)
        .ok_or_else(|| Error::runtime("只能引用本插件仍在发布的 Activity"))?;
    let token = Arc::downgrade(live.borrow_mut().identity.get_or_insert_default());
    Ok((activity.id.clone(), token))
}

#[derive(Default)]
struct Expansion {
    grant: Cell<Option<TransientStart>>,
    activity: Cell<Option<ActivityTarget>>,
}

impl Expansion {
    fn request(&self, handle: &mlua::AnyUserData, plugin: &str) -> Result<()> {
        let target = own_activity(handle, plugin)?;
        if self.grant.take().is_none() {
            return Err(Error::runtime("每次岛上操作或快捷命令只能请求展开一次"));
        }
        self.activity.set(Some(target));
        Ok(())
    }
}

impl Publications {
    pub(crate) fn command(&self, lua: &Lua, callback: &Function, serial: u64) -> Result<()> {
        let out = &self.activities.out;
        let result = lua.scope(|scope| {
            let ctx = lua.create_table()?;
            ctx.set(
                "expand",
                scope.create_function(|_, (_, handle): (Table, mlua::AnyUserData)| {
                    self.expansion.request(&handle, &out.state.plugin)
                })?,
            )?;
            self.expansion.grant.set(Some(TransientStart::Command {
                generation: out.state.handle,
                serial,
            }));
            callback.call::<()>(ctx)
        });
        self.finish_expansion(result.is_ok(), serial, true);
        result
    }
}

fn transient_anchor(value: Value) -> Result<TransientAnchor> {
    match value {
        Value::Nil => Ok(TransientAnchor::Pointer),
        Value::String(s) if s == "pointer" => Ok(TransientAnchor::Pointer),
        Value::String(s) if s == "dock" => Ok(TransientAnchor::Dock),
        Value::String(s) if s == "work_area" => Ok(TransientAnchor::work_area(0.5, 0.5)),
        Value::Table(t) => {
            // __index 可能逐次生成坐标，不能先探测字段再读值。
            let ratio = |key| match t.get::<Value>(key)? {
                Value::Nil => Ok(None),
                Value::Integer(n @ 0..=1) => Ok(Some(n as f32)),
                Value::Number(n) if (0.0..=1.0).contains(&n) => Ok(Some(n as f32)),
                _ => Err(Error::runtime(format!("{key} must be 0–1"))),
            };
            let (x, y) = (ratio("align_x")?, ratio("align_y")?);
            let (px, py) = (ratio("pivot_x")?, ratio("pivot_y")?);
            if x.is_some() || y.is_some() || px.is_some() || py.is_some() {
                let align = Point::new(x.unwrap_or(0.5), y.unwrap_or(0.5));
                return Ok(TransientAnchor::WorkArea {
                    align,
                    pivot: Point::new(px.unwrap_or(align.x), py.unwrap_or(align.y)),
                });
            }
            // 屏幕矩形来自外部应用；拒绝隐式取整和越界加法。
            let pixel = |key| match t.get::<Value>(key)? {
                Value::Integer(n) => i32::try_from(n).map_err(Error::external),
                _ => Err(Error::runtime("screen rectangle requires integer pixels")),
            };
            let (left, top, w, h) = (pixel("x")?, pixel("y")?, pixel("w")?, pixel("h")?);
            if w <= 0 || h <= 0 {
                return Err(Error::runtime("screen rectangle requires positive w and h"));
            }
            Ok(TransientAnchor::ScreenRect {
                left,
                top,
                right: left
                    .checked_add(w)
                    .ok_or_else(|| Error::runtime("rectangle exceeds screen coordinates"))?,
                bottom: top
                    .checked_add(h)
                    .ok_or_else(|| Error::runtime("rectangle exceeds screen coordinates"))?,
            })
        }
        _ => Err(Error::runtime("invalid Transient anchor")),
    }
}

type PendingTransient = Rc<RefCell<Option<Box<TransientSnapshot>>>>;

#[derive(Clone)]
struct Transient {
    channel: Arc<str>,
    editor: Rc<Cell<Option<(Key, u64)>>>,
    lifetime: PublicationLifetime,
    accent: Option<Color>,
    anchor: TransientAnchor,
    initial: TransientStart,
    pending: PendingTransient,
    on_layout: Option<Function>,
    on_expand: Option<Function>,
    on_end: Option<Function>,
}

impl Transient {
    fn snapshot(&self, id: &ActivityId, spec: &Table) -> Result<(Box<TransientSnapshot>, Actions)> {
        let (views, mut root, mut actions) =
            ui::transient_views(spec.get("view")?, self.initial == TransientStart::Compact)?;
        let field = actions.root_editor(root.as_deref_mut())?;
        let editor = actions.bind_editor(field, self.editor.take());
        self.editor.set(editor.clone());
        let snapshot = TransientSnapshot {
            id: id.clone(),
            lifetime: self.lifetime.clone(),
            channel: self.channel.clone(),
            accent: self.accent,
            anchor: self.anchor.clone(),
            initial: self.initial,
            notify_layout: self.on_layout.is_some(),
            views,
            root,
            editor,
        };
        Ok((Box::new(snapshot), actions))
    }
}

impl UserData for Handle<Transient> {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("update", |_, this, patch: Table| {
            if let Some(spec) = this.spec() {
                let (snapshot, actions) = spec.snapshot(&this.id, &patch)?;
                if let Some(draft) = spec.pending.borrow_mut().as_mut()
                    && draft.id == this.id
                {
                    *draft = snapshot;
                    if let Some(live) = this.live.upgrade() {
                        live.borrow_mut().actions = actions;
                    }
                } else {
                    this.update(spec, (HostCommand::UpdateTransient(snapshot), actions));
                }
            }
            Ok(())
        });
        methods.add_method("dismiss", |_, this, ()| {
            if let Some(spec) = this.spec()
                && spec
                    .pending
                    .borrow()
                    .as_ref()
                    .is_some_and(|s| s.id == this.id)
                && let Some(registry) = this.registry.upgrade()
            {
                spec.pending.take();
                registry.live.borrow_mut().remove(&this.id);
                return Ok(());
            }
            this.withdraw(HostCommand::End);
            Ok(())
        });
    }
}

fn seconds(spec: &Table, key: &str) -> Result<Option<Duration>> {
    spec.get::<Option<f64>>(key)?
        .map(|value| {
            if !value.is_finite() {
                return Err(Error::runtime(format!("{key} must be finite")));
            }
            Duration::try_from_secs_f64(value.max(0.0)).map_err(Error::external)
        })
        .transpose()
}

#[derive(Clone)]
enum AlertView {
    Table(Table),
    Function(Function),
}

#[derive(Clone)]
struct Alert {
    revision: u64,
    channel: Arc<str>,
    duration: Option<Duration>,
    ttl: Duration,
    accent: Option<Color>,
    view: Option<AlertView>,
    on_click: Option<Function>,
    on_end: Option<Function>,
}

impl Default for Alert {
    fn default() -> Self {
        Self {
            revision: 0,
            channel: DEFAULT_ALERT_CHANNEL.into(),
            duration: None,
            ttl: DEFAULT_ALERT_TTL,
            accent: None,
            view: None,
            on_click: None,
            on_end: None,
        }
    }
}

impl Alert {
    fn patch(mut self, spec: Table) -> Result<Self> {
        if let Some(channel) = spec.get::<Option<String>>("channel")? {
            self.channel = channel.into();
        }
        self.duration = seconds(&spec, "duration")?.or(self.duration);
        self.ttl = seconds(&spec, "ttl")?.unwrap_or(self.ttl);
        self.accent = accent(&spec)?.or(self.accent);
        self.view = match spec.get("view")? {
            Value::Nil => self.view,
            Value::Function(f) => Some(AlertView::Function(f)),
            Value::Table(t) => Some(AlertView::Table(t)),
            _ => {
                return Err(Error::runtime(
                    "Alert.view must be a function or an IslandViews table",
                ));
            }
        };
        self.on_click = spec.get::<Option<Function>>("on_click")?.or(self.on_click);
        self.on_end = spec.get::<Option<Function>>("on_end")?.or(self.on_end);
        Ok(self)
    }

    fn snapshot(&mut self, id: &AlertId) -> Result<(HostCommand, Actions)> {
        let (views, actions) = match &self.view {
            Some(AlertView::Function(view)) => ui::views(view.call(())?)?,
            Some(AlertView::Table(table)) => ui::views(table.clone())?,
            None => return Err(Error::runtime("Alert.view required")),
        };
        ui::validate_alert(&views)?;
        self.revision = next_revision();
        let snapshot = AlertSnapshot {
            id: id.clone(),
            revision: self.revision,
            clickable: self.on_click.is_some(),
            channel: self.channel.clone(),
            duration: self.duration,
            ttl: self.ttl,
            accent: self.accent,
            views,
        };
        Ok((HostCommand::Alert(Box::new(snapshot)), actions))
    }
}

impl UserData for Handle<Alert> {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("update", |_, this, patch: Table| {
            if let Some(alert) = this.spec() {
                let mut alert = alert.patch(patch)?;
                let snapshot = alert.snapshot(&this.id)?;
                this.update(alert, snapshot);
            }
            Ok(())
        });
        methods.add_method("dismiss", |_, this, ()| {
            this.withdraw(HostCommand::Dismiss);
            Ok(())
        });
    }
}

pub(crate) struct Publications {
    activities: Rc<Registry<Activity>>,
    transients: Rc<Registry<Transient>>,
    pending: PendingTransient,
    expansion: Rc<Expansion>,
    alerts: Rc<Registry<Alert>>,
    pub(crate) user_action: Rc<Cell<bool>>,
}

impl Publications {
    pub(crate) fn action(
        &self,
        (owner, node, path): (&Owner, &NodeId, &ViewPath),
        action: Action,
        serial: Option<u64>,
        args: impl mlua::IntoLuaMulti,
    ) -> Result<()> {
        let Some(callback) = self.callback(owner, node, path, action, false) else {
            return Ok(());
        };
        // 翻页与编辑通知只有数据，不携带用户操作授权。
        match serial {
            Some(serial) => self.invoke(callback, serial, args),
            None => callback.call(args),
        }
    }

    pub(crate) fn canvas_hover(&self, hover: &island_core::stage::CanvasHover) -> Result<()> {
        if let Some(callback) = self.callback(
            &hover.owner,
            &hover.node,
            &hover.path,
            Action::CanvasHover,
            hover.point.is_none(),
        ) {
            callback.call::<()>(hover.point.unzip())?;
        }
        Ok(())
    }

    fn callback(
        &self,
        owner: &Owner,
        node: &NodeId,
        path: &ViewPath,
        action: Action,
        leaving: bool,
    ) -> Option<Function> {
        match owner {
            Owner::Activity(id) if id.id.starts_with(TRANSIENT_PREFIX) => self
                .transients
                .live
                .borrow()
                .get(id)
                .and_then(|t| t.borrow().actions.get(node, path, action, leaving)),
            Owner::Activity(id) => self
                .activities
                .live
                .borrow()
                .get(id)
                .and_then(|a| a.borrow().actions.get(node, path, action, leaving)),
            Owner::Alert(id) => self.alerts.live.borrow().get(id).and_then(|a| {
                let alert = a.borrow();
                // 渠道覆盖可热更而不重发 View；调整请求送达时再解析当前 Alert 的生效等级。
                // 热降级收起原画布后的离开通知仍须送达，以便插件清理悬停状态。
                let prominent = if leaving {
                    true
                } else if matches!(action, Action::Button | Action::Hold(_)) {
                    false
                } else {
                    let spec = self.alerts.out.state.diagnostics.plugin_spec(&id.plugin)?;
                    match spec.policy.alert_level(id, &alert.spec.channel)? {
                        InterruptionLevel::Peek
                            if action == Action::CanvasHover
                                && path.slot.presentation()
                                    == island_core::activity::Presentation::Compact =>
                        {
                            false
                        }
                        InterruptionLevel::Peek => return None,
                        InterruptionLevel::Banner => false,
                        InterruptionLevel::Prominent => true,
                    }
                };
                alert.actions.get(node, path, action, prominent)
            }),
            Owner::Overflow(_) => None,
        }
    }

    fn invoke(&self, callback: Function, serial: u64, args: impl mlua::IntoLuaMulti) -> Result<()> {
        // 仅限岛上用户操作，回调报错也要收回，避免后台唤起窗口。
        self.expansion
            .grant
            .set(Some(TransientStart::Expanded(serial)));
        self.user_action.set(true);
        let result = callback.call(args);
        self.user_action.set(false);
        self.finish_expansion(result.is_ok(), serial, false);
        result
    }

    fn finish_expansion(&self, success: bool, serial: u64, command: bool) {
        self.expansion.grant.set(None);
        // 等回调成功再投递；结束或同 ID 重发后旧句柄不能唤起新活动。
        if let Some((id, live)) = self.expansion.activity.take()
            && success
            && live.strong_count() > 0
        {
            self.activities.out.expand(id, serial, live, command);
        }
        let Some(snapshot) = self.pending.take() else {
            return;
        };
        // 同 ID 重新发布也会撤销原句柄，不能把请求转给另一份活动。
        if !success || !snapshot.lifetime.active() {
            self.transients.live.borrow_mut().remove(&snapshot.id);
            return;
        }
        self.transients.out.send(HostCommand::Transient(snapshot));
    }

    pub(crate) fn transient_layout(&self, lua: &Lua, id: &ActivityId, size: Size) -> Result<()> {
        let callback = self
            .transients
            .live
            .borrow()
            .get(id)
            .and_then(|t| t.borrow().spec.on_layout.clone());
        if let Some(callback) = callback {
            callback.call::<()>(lua.create_table_from([("w", size.width), ("h", size.height)])?)?;
        }
        Ok(())
    }

    pub(crate) fn transient_expanded(&self, id: &ActivityId) -> Result<()> {
        let callback = self
            .transients
            .live
            .borrow()
            .get(id)
            .and_then(|t| t.borrow_mut().spec.on_expand.take());
        if let Some(callback) = callback {
            callback.call::<()>(())?;
        }
        Ok(())
    }

    pub(crate) fn transient_ended(&self, id: &ActivityId, replaced: bool) -> Result<()> {
        let retired = self.transients.live.borrow_mut().remove(id);
        if !replaced && let Some(callback) = retired.and_then(|t| t.borrow_mut().spec.on_end.take())
        {
            callback.call::<()>(())?;
        }
        Ok(())
    }

    pub(crate) fn ended(&self, id: &AlertId, revision: u64, reason: AlertEndReason) -> Result<()> {
        let (on_click, on_end) = {
            let mut alerts = self.alerts.live.borrow_mut();
            let Entry::Occupied(entry) = alerts.entry(id.clone()) else {
                return Ok(());
            };
            if entry.get().borrow().spec.revision != revision {
                return Ok(());
            }
            let alert = entry.remove();
            let spec = &mut alert.borrow_mut().spec;
            (spec.on_click.take(), spec.on_end.take())
        };
        // 普通错误仍回传结束；原生异常必须立即停代，不能再调用 Lua。
        let result = match (reason, on_click) {
            (AlertEndReason::Activated(serial), Some(click)) => self.invoke(click, serial, ()),
            _ => Ok(()),
        };
        if result.as_ref().is_err_and(crate::pump::native_exception) {
            return result;
        }
        if let Some(on_end) = on_end {
            on_end.call::<()>(match reason {
                AlertEndReason::Timeout => "timeout",
                AlertEndReason::User | AlertEndReason::Activated(_) => "user",
                AlertEndReason::Preempted => "preempted",
                AlertEndReason::Suppressed => "suppressed",
                AlertEndReason::Expired => "expired",
            })?;
        }
        result
    }
}

pub(crate) fn install(
    lua: &Lua,
    island: &Table,
    out: Sender,
    host_actions: HostActions,
) -> Result<Publications> {
    let user_action = Rc::new(Cell::new(false));
    let allowed = user_action.clone();
    let state = out.state();
    island.set(
        "open_settings",
        lua.create_function(move |_, ()| {
            if allowed.replace(false)
                && state.is_active()
                && let Some(open) = host_actions.get()
            {
                open(HostAction::Settings(state.plugin.as_str().into()));
            }
            Ok(())
        })?,
    )?;
    let activities = Registry::new(out.clone());
    let transients = Registry::new(out.clone());
    let alerts = Registry::new(out);
    let registry = Rc::downgrade(&activities);
    island.set(
        "activity",
        lua.create_function(move |lua, spec: Table| {
            let registry = registry
                .upgrade()
                .ok_or_else(|| Error::runtime("plugin unloaded"))?;
            let id = ActivityId::new(
                &registry.out.state.plugin,
                spec.get::<Option<String>>("id")?
                    .as_deref()
                    .unwrap_or("main"),
            );
            if id.id.starts_with(TRANSIENT_PREFIX) {
                return Err(Error::runtime("Activity id prefix reserved for Transient"));
            }
            let activity = Activity::new(lua, spec)?;
            let snapshot = activity.snapshot(&id)?;
            let state = &registry.out.state;
            state.diagnostics.reported(state, activity.priority);
            Ok(registry.insert(id, activity, snapshot))
        })?,
    )?;

    let pending = PendingTransient::default();
    let draft = pending.clone();
    let expansion = Rc::new(Expansion::default());
    let request = expansion.clone();
    let plugin = activities.out.state.plugin.clone();
    island.set(
        "expand",
        lua.create_function(move |_, handle: mlua::AnyUserData| request.request(&handle, &plugin))?,
    )?;
    let direct_start = expansion.clone();
    let registry = Rc::downgrade(&transients);
    island.set(
        "transient",
        lua.create_function(move |_, spec: Table| {
            let registry = registry
                .upgrade()
                .ok_or_else(|| Error::runtime("plugin unloaded"))?;
            let id = ActivityId::new(
                &registry.out.state.plugin,
                &format!("{TRANSIENT_PREFIX}{}", next_revision()),
            );
            let (anchor, source) = match spec.get("anchor")? {
                Value::UserData(handle) => {
                    let (id, token) = own_activity(&handle, &registry.out.state.plugin)?;
                    (TransientAnchor::Activity(id), Some(token))
                }
                value => (transient_anchor(value)?, None),
            };
            let identity = Arc::new(());
            let transient = Transient {
                editor: Default::default(),
                lifetime: registry.out.lifetime(Arc::downgrade(&identity), source),
                channel: activity_channel(&spec)?,
                accent: accent(&spec)?,
                anchor,
                initial: match spec.get::<Option<String>>("initial")?.as_deref() {
                    None | Some("compact") => TransientStart::Compact,
                    Some("expanded") => direct_start
                        .grant
                        .get()
                        .ok_or_else(|| Error::runtime("直接展开需要本次岛上操作或快捷命令"))?,
                    _ => return Err(Error::runtime("initial must be compact or expanded")),
                },
                pending: draft.clone(),
                on_layout: spec.get("on_layout")?,
                on_expand: spec.get("on_expand")?,
                on_end: spec.get("on_end")?,
            };
            let (snapshot, actions) = transient.snapshot(&id, &spec)?;
            if registry.live.borrow().len() >= CAPACITY {
                return Err(Error::runtime("too many pending Transient requests"));
            }
            // 校验完成才消费本次操作，临时岛与 Activity 共用一次授权。
            let direct = transient.initial != TransientStart::Compact;
            if draft.borrow().is_some() || direct && direct_start.grant.take().is_none() {
                return Err(Error::runtime("一次操作只能请求展开一次"));
            }
            let handle = registry.track(id, transient, actions, Some(identity));
            if direct {
                draft.replace(Some(snapshot));
            } else {
                // 胶囊立即发布，和直达一样等宿主确认交接后再撤销旧句柄。
                registry.out.send(HostCommand::Transient(snapshot));
            }
            Ok(handle)
        })?,
    )?;

    let registry = Rc::downgrade(&alerts);
    let sequence = Cell::new(0_u64);
    island.set(
        "alert",
        lua.create_function(move |_, spec: Table| {
            let registry = registry
                .upgrade()
                .ok_or_else(|| Error::runtime("plugin unloaded"))?;
            let plugin = &registry.out.state.plugin;
            let id = match spec.get::<Option<String>>("id")? {
                Some(id) => AlertId::new(plugin, &id),
                None => loop {
                    let n = sequence.get() + 1;
                    sequence.set(n);
                    let id = AlertId::new(plugin, &format!("alert-{n}"));
                    if !registry.live.borrow().contains_key(&id) {
                        break id;
                    }
                },
            };
            let mut alert = Alert::default().patch(spec)?;
            let snapshot = alert.snapshot(&id)?;
            Ok(registry.insert(id, alert, snapshot))
        })?,
    )?;
    Ok(Publications {
        activities,
        transients,
        pending,
        expansion,
        alerts,
        user_action,
    })
}
