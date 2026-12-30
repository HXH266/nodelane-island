//! Layer 2 registration and execution on the plugin's message-pump thread.
mod channel;
mod config;
mod page;

pub(crate) use channel::{PageSlot, PreviewSlot, Selection};
pub use channel::{PendingPreview, PrefsCapabilities, PrefsSession, PrefsSessionId, PreviewJob};
pub use config::{PreferenceDraft, Removal};
pub use island_core::prefs::PrefsUpdate;

use crate::{
    GenerationState, PluginSpec,
    discovery::{setting_to_toml, settings_value},
    native,
    publication::merge,
    pump::{error_message, native_exception},
    ui,
};
use island_core::{
    activity::InterruptionLevel,
    prefs::{ActionId, PrefsActionEvent, PreviewRequest, PreviewResponse, PreviewUnavailable},
};
use mlua::{AnyUserData, Error, Function, Lua, Result, Table, Value};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

type Edit = dyn Fn(&PluginSpec, &str, Option<toml::Value>) -> std::result::Result<toml::Value, String>
    + Send
    + Sync;
type Commit = dyn Fn(PreferenceDraft) -> std::result::Result<toml::Table, String> + Send + Sync;

#[derive(Clone, Default)]
pub(crate) struct ConfigWriter {
    pub edit: Option<Arc<Edit>>,
    pub commit: Option<Arc<Commit>>,
}

pub(crate) struct Preferences {
    callbacks: Table,
    generation: Arc<GenerationState>,
    spec: Rc<RefCell<PluginSpec>>,
    writer: ConfigWriter,
    credentials: crate::Credentials,
    mounted: RefCell<Option<Rc<Mounted>>>,
}

impl Preferences {
    pub fn install(
        lua: &Lua,
        island: &Table,
        generation: Arc<GenerationState>,
        spec: PluginSpec,
        writer: ConfigWriter,
        credentials: crate::Credentials,
    ) -> Result<Self> {
        island.raw_set("prefs", page::constructors(lua)?)?;
        let callbacks = lua.create_table()?;
        let registry = callbacks.clone();
        let state = generation.clone();
        island.raw_set(
            "preferences",
            lua.create_function(move |_, spec: Table| {
                let mount: Function = spec.raw_get("mount")?;
                let preview: Option<Function> = spec.raw_get("preview")?;
                registry.raw_set("mount", mount)?;
                if let Some(f) = &preview {
                    registry.raw_set("preview", f)?;
                }
                state.inbox.register_prefs(true, preview.is_some());
                state.diagnostics.changed();
                Ok(())
            })?,
        )?;
        let registry = callbacks.clone();
        let state = generation.clone();
        island.raw_set(
            "preview",
            lua.create_function(move |_, f: Function| {
                registry.raw_set("preview", f)?;
                state.inbox.register_prefs(false, true);
                state.diagnostics.changed();
                Ok(())
            })?,
        )?;
        Ok(Self {
            callbacks,
            generation,
            spec: Rc::new(RefCell::new(spec)),
            writer,
            credentials,
            mounted: RefCell::default(),
        })
    }

    pub fn open(&self, lua: &Lua, island: &Table, id: PrefsSessionId) -> Result<()> {
        let Some(slot) = self.generation.inbox.selected(id) else {
            return Ok(());
        };
        if self
            .mounted
            .borrow()
            .as_ref()
            .is_some_and(|m| m.slot.id == id)
        {
            return Ok(());
        }
        let mount = || -> Result<Option<(Rc<Mounted>, Table)>> {
            if !slot.is_open() {
                return Ok(None);
            }
            let Some(mount) = self.callbacks.raw_get::<Option<Function>>("mount")? else {
                slot.publish(PrefsUpdate::NotImplemented);
                return Ok(None);
            };
            let session = lua.create_table()?;
            session.raw_set("state", lua.create_table()?)?;
            // Custom 回执可能排在 Lua 的 close 前面，须直接查询宿主是否已撤销会话。
            let status = Arc::downgrade(&slot);
            session.raw_set(
                "is_open",
                lua.create_function(move |_, _: Table| {
                    Ok(status.upgrade().is_some_and(|s| s.is_open()))
                })?,
            )?;
            let binding = Rc::new(RefCell::new(std::rc::Weak::<Mounted>::new()));
            let target = binding.clone();
            let lease = Arc::downgrade(&slot);
            let set = lua.create_function(move |lua, (this, patch): (Table, Table)| {
                if !lease.upgrade().is_some_and(|s| s.is_open()) {
                    return Ok(());
                }
                let live = target.borrow().upgrade();
                if let Some(live) = live {
                    let old = live.session.raw_get("state")?;
                    live.render(merge(lua, &old, Some(&patch))?)
                } else {
                    // mount may seed state before returning its view.
                    let initial = this.raw_get("state")?;
                    this.raw_set("state", merge(lua, &initial, Some(&patch))?)
                }
            })?;
            session.raw_set("set", set)?;
            let draft_base = Rc::default();
            let ctx = config::context(lua, island, &session, &slot, self, &draft_base)?;
            let settings = ctx.raw_get("settings")?;
            let definition: Table = mount.call(ctx)?;
            let initial: Table = session.raw_get("state")?;
            let state = match definition.raw_get::<Option<Table>>("state")? {
                Some(base) => merge(lua, &base, Some(&initial))?,
                None => initial,
            };
            // Even a failed first view can retry from the state supplied by mount.
            session.raw_set("state", &state)?;
            let live = Rc::new(Mounted {
                slot: slot.clone(),
                view: definition.raw_get("view")?,
                definition,
                session,
                settings,
                spec: self.spec.clone(),
                draft_base,
                refreshing_settings: Cell::new(false),
                actions: RefCell::default(),
                error_target: Cell::new(ErrorTarget::Page),
                rendering: Cell::new(false),
            });
            binding.replace(Rc::downgrade(&live));
            Ok(Some((live, state)))
        };
        if let Some((live, state)) =
            mount().inspect_err(|e| slot.publish(PrefsUpdate::Failed(error_message(e))))?
        {
            *self.mounted.borrow_mut() = Some(live.clone());
            live.render(state)?;
        }
        Ok(())
    }

    pub fn close_revoked(&self) -> Result<()> {
        if self
            .mounted
            .borrow()
            .as_ref()
            .is_some_and(|m| !m.slot.is_open())
        {
            self.close()?;
        }
        Ok(())
    }

    pub fn close(&self) -> Result<()> {
        let old = self.mounted.borrow_mut().take();
        if let Some(old) = old {
            old.actions.take();
            old.draft_base.take();
            let result = old
                .definition
                .raw_get::<Option<Function>>("close")
                .and_then(|close| close.map(|f| f.call::<()>(old.session.clone())).transpose());
            old.session.raw_set("state", Value::Nil)?;
            old.settings.clear()?;
            result?;
        }
        Ok(())
    }

    pub fn settings(&self, settings: toml::Table, merged: &Table) -> Result<()> {
        let previous = std::mem::replace(&mut self.spec.borrow_mut().settings, settings);
        let live = self.mounted.borrow().clone();
        if let Some(live) = live.filter(|m| m.slot.is_open()) {
            // 新视图若构建失败，旧页仍可尝试修复，但不能用旧动作覆盖用户未见过的新值。
            live.draft_base.borrow_mut().get_or_insert(previous);
            live.settings.clear()?;
            merged.for_each(|key: Value, value: Value| live.settings.raw_set(key, value))?;
            // settings 监听器也可能在宿主调用 refresh 前通过 session:set 打开子视图。
            live.refreshing_settings.set(true);
        }
        Ok(())
    }

    pub fn refresh(&self) -> Result<()> {
        let live = self.mounted.borrow().clone();
        if let Some(live) = live.filter(|m| m.slot.is_open()) {
            let result = live.session.raw_get("state").and_then(|s| live.render(s));
            live.refreshing_settings.set(false);
            result?;
        }
        Ok(())
    }

    pub fn action(&self, lua: &Lua, id: PrefsSessionId, event: PrefsActionEvent) -> Result<()> {
        // 未挂载、回调失效和 Lua 报错也要结算；先发布动作产生的页面和错误，再回执。
        let result = self.run_action(lua, id, event);
        if let Some(slot) = self.generation.inbox.selected(id) {
            slot.finish_actions(1);
        }
        result
    }

    fn run_action(&self, lua: &Lua, id: PrefsSessionId, event: PrefsActionEvent) -> Result<()> {
        let live = self.mounted.borrow().clone();
        let Some(live) = live.filter(|m| m.slot.id == id && m.slot.is_open()) else {
            return Ok(());
        };
        let callback = live.actions.borrow().resolve(&event.id).cloned();
        let secret = matches!(
            event.id,
            ActionId::SecretNamed(_)
                | ActionId::SecretInline(_)
                | ActionId::ClearNamed(_)
                | ActionId::ClearInline(_)
        );
        let input = secret || event.payload.is_some();
        if let Some(Some(callback)) = callback {
            // session:set 的重建错误会沿 Lua 栈返回此处。只在动作结束时发布一次，
            // 避免窗口收到第一次失败后已重试，又读到同一次动作的第二份错误。
            live.error_target.set(if secret {
                ErrorTarget::SecretInput
            } else {
                ErrorTarget::Caller
            });
            let result = event
                .payload
                .as_ref()
                .map(|v| settings_value(lua, &setting_to_toml(v).map_err(Error::external)?))
                .transpose()
                .and_then(|payload| callback.call::<()>((payload, live.session.clone())))
                .map_err(|e| live.page_error(e));
            live.error_target.set(ErrorTarget::Page);
            if let Err(error) = &result {
                if input {
                    self.generation.inbox.reject_input(id, error_message(error));
                } else {
                    live.slot.publish(PrefsUpdate::Failed(error_message(error)));
                }
            }
            result?;
        } else if callback.is_none() {
            let retry = "页面已更新，请重新确认后重试";
            if input {
                self.generation.inbox.reject_input(id, retry.into());
            } else if matches!(event.id, ActionId::Inline(_)) {
                live.slot.publish(PrefsUpdate::Failed(retry.into()));
            }
        }
        Ok(())
    }

    pub fn preview(&self, lua: &Lua, job: PreviewJob) -> Result<()> {
        if !job.try_start() {
            return Ok(());
        }
        let render = || -> Result<Option<PreviewResponse>> {
            let Some(preview) = self.callbacks.raw_get::<Option<Function>>("preview")? else {
                return Ok(None);
            };
            let request = lua.create_table()?;
            match &job.request {
                PreviewRequest::Activity { channel } => {
                    request.raw_set("kind", "activity")?;
                    request.raw_set("channel", channel.as_str())?;
                }
                PreviewRequest::Alert { channel, level } => {
                    request.raw_set("kind", "alert")?;
                    request.raw_set("channel", channel.as_str())?;
                    request.raw_set(
                        "level",
                        match level {
                            InterruptionLevel::Peek => "peek",
                            InterruptionLevel::Banner => "banner",
                            InterruptionLevel::Prominent => "prominent",
                        },
                    )?;
                }
            }
            preview
                .call::<Option<Table>>(request)?
                .map(|t| {
                    let mut preview = preview_views(&t)?;
                    if matches!(job.request, PreviewRequest::Alert { .. }) {
                        ui::validate_alert(&preview.views)?;
                    } else {
                        preview.views.plugin_icon = lua
                            .app_data_ref::<island_core::view::View>()
                            .map(|icon| icon.clone());
                    }
                    Ok(preview)
                })
                .transpose()
        };
        // 预览可能间接调用已挂载会话的 session:set，不能让 view 抢先把错误送到页面。
        let live = self.mounted.borrow().clone();
        let result = if let Some(live) = live {
            live.error_target.set(ErrorTarget::Caller);
            let result = render();
            live.error_target.set(ErrorTarget::Page);
            result
        } else {
            render()
        };
        match result {
            Ok(result) => job.complete(result.ok_or(PreviewUnavailable::NotImplemented)),
            // 致命错误交给消息泵停代，撤销代次会唤醒请求并返回 NotRunning。
            Err(e) if native_exception(&e) => return Err(e),
            Err(_) => {
                // 自动预览不能打扰桌面。只记宿主已知的请求类型，异常和堆栈都可能含凭据。
                let summary = match job.request {
                    PreviewRequest::Activity { .. } => {
                        "Activity 预览失败，请检查 preview 回调和返回的 View"
                    }
                    PreviewRequest::Alert { .. } => {
                        "Alert 预览失败，请检查 preview 回调和返回的 View"
                    }
                };
                native::write_log(&self.generation, 2, summary);
                job.complete(Err(PreviewUnavailable::Failed(
                    "无法获取插件预览，请查看诊断".into(),
                )));
            }
        }
        Ok(())
    }
}

/// Both preview surfaces use the Activity converter, including decoded images and all Slots.
fn preview_views(t: &Table) -> Result<PreviewResponse> {
    let (views, _) = ui::views(t.raw_get("view")?)?;
    if [
        &views.compact_leading,
        &views.compact_trailing,
        &views.compact_vertical,
        &views.minimal,
        &views.expanded.leading,
        &views.expanded.center,
        &views.expanded.trailing,
        &views.expanded.bottom,
    ]
    .into_iter()
    .all(Option::is_none)
    {
        return Err(Error::runtime(
            "preview requires an island.ui View in at least one Slot",
        ));
    }
    let accent = t
        .raw_get::<Option<_>>("accent")?
        .map(ui::color_value)
        .transpose()?;
    Ok(PreviewResponse { views, accent })
}

fn rgb(s: &str) -> Result<island_core::view::Color> {
    if s.len() != 7 {
        return Err(Error::runtime("expected a #RRGGBB color"));
    }
    ui::color(s)
}

#[derive(Clone, Copy)]
enum ErrorTarget {
    Page,
    SecretInput,
    Caller,
}

struct Mounted {
    slot: Arc<PageSlot>,
    view: Function,
    session: Table,
    definition: Table,
    settings: Table,
    spec: Rc<RefCell<PluginSpec>>,
    draft_base: Rc<RefCell<Option<toml::Table>>>,
    refreshing_settings: Cell<bool>,
    actions: RefCell<page::Actions>,
    error_target: Cell<ErrorTarget>,
    rendering: Cell<bool>,
}

impl Mounted {
    fn page_error(&self, error: Error) -> Error {
        // 预览和动作由外层一次性报告。凭据回调及同步 view 只返回摘要，原生异常交给消息泵停代。
        match self.error_target.get() {
            ErrorTarget::SecretInput if !native_exception(&error) => {
                return Error::runtime("credential input failed");
            }
            ErrorTarget::SecretInput | ErrorTarget::Caller => return error,
            ErrorTarget::Page => {}
        }
        self.slot
            .publish(PrefsUpdate::Failed(error_message(&error)));
        error
    }

    fn render(&self, state: Table) -> Result<()> {
        if !self.slot.is_open() {
            return Ok(());
        }
        let previous: Table = self.session.raw_get("state")?;
        if self.rendering.replace(true) {
            return Err(Error::runtime("session:set cannot be called by view"));
        }
        let render = || {
            self.session.raw_set("state", &state)?;
            let root: AnyUserData = self.view.call((state, &self.session))?;
            page::snapshot(
                root,
                self.definition.raw_get("actions")?,
                &self.actions.borrow(),
            )
        };
        let result = render();
        self.rendering.set(false);
        match result {
            Ok((page, actions)) => {
                // 热更新直接打开子视图时取新值；重建失败后从旧页进入则沿用旧基线。
                if actions.on_close.is_none() {
                    self.draft_base.take();
                } else if self.actions.borrow().on_close.is_none()
                    && (self.refreshing_settings.get() || self.draft_base.borrow().is_none())
                {
                    self.draft_base
                        .replace(Some(self.spec.borrow().settings.clone()));
                }
                self.actions.replace(actions);
                self.slot.publish(PrefsUpdate::Page(Arc::new(page)));
                Ok(())
            }
            Err(e) => {
                self.session.raw_set("state", previous)?;
                Err(self.page_error(e))
            }
        }
    }
}
