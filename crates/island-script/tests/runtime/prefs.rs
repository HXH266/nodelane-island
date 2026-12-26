use super::support::{Fixture, Gate, next};
use island_core::{
    activity::{ExpandedSize, HostCommand, InterruptionLevel},
    prefs::*,
    theme::palette::Role,
    view::{Color, View, ViewKind},
};
use island_script::{
    PluginEvent, PluginHost, PluginRouter, PrefsCapabilities, PrefsSession, PrefsUpdate, discover,
};
use std::{
    os::windows::io::{AsRawHandle, BorrowedHandle},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0},
    System::Threading::{GetCurrentThreadId, WaitForMultipleObjects, WaitForSingleObject},
};

const PLUGIN: &str = "test";
const THRESHOLDS: &str = r#"==Settings==
low = { type="number", label="Low", default=0 }
high = { type="number", label="High", default=10 }
==/Settings==
"#;
const PRELUDE: &str = r#"
    local ffi = require "ffi"
    ffi.cdef [[
        unsigned long GetCurrentThreadId(void);
        unsigned long WaitForSingleObject(void*, unsigned long);
        int SetEvent(void*);
    ]]
    local owner = ffi.C.GetCurrentThreadId()
    local function on_owner() assert(owner == ffi.C.GetCurrentThreadId()) end
    local function signal(h) assert(ffi.C.SetEvent(ffi.cast("void*", h)) ~= 0) end
    local function wait(h) assert(ffi.C.WaitForSingleObject(ffi.cast("void*", h), 5000) == 0) end
    local function mark(text)
        island.activity { view = function() return { minimal = island.ui.text(text) } end }
    end
    local p = island.prefs
    local function tab(title, children)
        return p.page { tabs = { { id = "main", title = title, children = children } } }
    end
"#;

fn plugin(f: &Fixture, body: &str) {
    plugin_with_header(f, "", body);
}

fn plugin_with_header(f: &Fixture, header: &str, body: &str) {
    f.plugin_with_header(PLUGIN, header, &format!("{PRELUDE}\n{body}"));
}

fn wait(handle: BorrowedHandle<'_>) {
    // SAFETY: The session or preview request owns the handle throughout this bounded wait.
    let wake = unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), 5000) };
    assert_eq!(
        wake, WAIT_OBJECT_0,
        "expected an event-driven preference update"
    );
}

fn signaled(handle: BorrowedHandle<'_>) -> bool {
    // SAFETY: 调用方持有手动复位的事件或计时器，零时等待不消费信号。
    unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), 0) == WAIT_OBJECT_0 }
}

fn update(s: &PrefsSession) -> PrefsUpdate {
    wait(s.wake_handle());
    s.try_take().expect("signaled page slot")
}

fn page(s: &PrefsSession) -> Arc<PrefsPage> {
    match update(s) {
        PrefsUpdate::Page(page) => page,
        other => panic!("expected a page, got {other:?}"),
    }
}

fn open(host: &PluginHost) -> PrefsSession {
    host.router().open_preferences(PLUGIN).unwrap().unwrap()
}

fn named(name: &str) -> ActionId {
    ActionId::Named(name.into())
}

fn custom(host: &PluginHost, name: &str, payload: Option<&str>) {
    assert!(host.send(
        PLUGIN,
        PluginEvent::Custom {
            name: name.into(),
            payload: payload.map(|s| s.as_bytes().to_vec())
        }
    ));
}

fn text(v: &Option<View>) -> &str {
    let ViewKind::Text(t) = &v.as_ref().expect("text Slot").kind else {
        panic!("expected text")
    };
    &t.content
}

fn marker(host: &PluginHost) -> String {
    let command = next(host);
    let HostCommand::Upsert(s) = command else {
        panic!("expected a marker, got {command:?}")
    };
    text(&s.views.minimal).to_owned()
}

fn activity(channel: &str) -> PreviewRequest {
    PreviewRequest::Activity {
        channel: channel.into(),
    }
}

fn previews_woke_before_deadline(requests: &[&island_script::PendingPreview]) -> bool {
    let handles: Vec<_> = requests
        .iter()
        .map(|r| HANDLE(r.wake_handle().as_raw_handle()))
        .collect();
    // SAFETY: Every request owns its timer for this wait. A deadline alone cannot satisfy
    // this shorter wait when the VM is blocked and the requests have just been issued.
    unsafe {
        WaitForMultipleObjects(&handles, true, (PREVIEW_TIMEOUT / 3).as_millis() as u32)
            == WAIT_OBJECT_0
    }
}

#[test]
fn curated_page_preserves_all_controls_real_views_and_the_latest_actions() {
    let f = Fixture::new();
    plugin_with_header(&f, THRESHOLDS, include_str!("prefs/page.lua"));
    let mut host = f.start();
    let s = open(&host);
    let initial = page(&s);
    assert_eq!(
        host.router().prefs_capabilities(PLUGIN),
        Some(PrefsCapabilities {
            preferences: true,
            preview: false
        })
    );
    let [accounts, status] = &initial.tabs[..] else {
        panic!()
    };
    assert_eq!(accounts.title, "草稿");
    assert_eq!(accounts.actions[0].style, ActionStyle::Primary);
    let [
        PrefsNode::Section {
            collapsible,
            children,
            ..
        },
        PrefsNode::ManagedSetting { key },
        PrefsNode::ManagedSettingsSection {
            keys: Some(keys),
            title,
        },
        PrefsNode::ManagedSettingsSection { keys: None, .. },
    ] = &accounts.children[..]
    else {
        panic!()
    };
    assert!(
        *collapsible
            && key == "low"
            && keys == &["low", "high"]
            && title.as_deref() == Some("阈值")
    );
    let [
        PrefsNode::Row {
            modified,
            on_reset,
            badge,
            trailing,
            ..
        },
        PrefsNode::SummaryStrip(summary),
        PrefsNode::Collection {
            items,
            empty: Some(empty),
            reorderable: true,
            on_reorder,
        },
        PrefsNode::TemplatePicker {
            items: templates, ..
        },
        PrefsNode::IslandPreview(preview),
    ] = &children[..]
    else {
        panic!()
    };
    assert!(*modified && *on_reset == Some(named("record")));
    assert_eq!(badge.as_ref().unwrap().tone, PrefsTone::Positive);
    assert!(matches!(
        trailing.as_deref(),
        Some(PrefsNode::Input {
            field: PrefsInput::Toggle(true),
            ..
        })
    ));
    assert_eq!(summary[0].sub.as_deref(), Some("本月"));
    assert_eq!(summary[1].value, "30");
    assert_eq!(empty.quick_picks[0].label, "导入");
    assert_eq!(empty.primary_action.as_ref().unwrap().label, "新建");
    assert_eq!(*on_reorder, Some(named("record")));
    assert_eq!(items[0].id, "local");
    assert_eq!(items[0].enabled, Some(true));
    assert_eq!(items[0].badges[0].text, "在线");
    assert_eq!(items[0].meter.as_ref().unwrap().markers, [75., 95.]);
    assert_eq!(items[0].quick_actions[0].label, "同步");
    assert_eq!(templates[0].id, "cli");
    assert_eq!(
        preview.accent,
        Some(Color {
            role: Role::Fixed,
            ..Color::rgb(0xff8800)
        })
    );
    assert_eq!(text(&preview.views.compact_trailing), "70%");
    assert_eq!(preview.views.expanded.size, ExpandedSize::L);
    assert!(matches!(
        preview.views.minimal.as_ref().unwrap().kind,
        ViewKind::Ring(_)
    ));
    let [
        PrefsNode::Callout {
            action: Some(retry),
            ..
        },
        PrefsNode::Empty(_),
        PrefsNode::Badge(_),
        PrefsNode::Meter(_),
        PrefsNode::EntityItem(_),
        PrefsNode::Action(inline),
        PrefsNode::Action(disabled),
    ] = &status.children[..]
    else {
        panic!()
    };
    assert_eq!(retry.label, "重试");
    let edit = initial.subview.as_ref().unwrap();
    assert_eq!(edit.footer_actions[0].label, "保存");
    let [
        PrefsNode::SecretInput {
            has_value: true,
            masked_hint,
            ..
        },
        PrefsNode::RangePair {
            low, high, bounds, ..
        },
        inputs @ ..,
    ] = &edit.children[..]
    else {
        panic!()
    };
    assert_eq!(masked_hint.as_deref(), Some("••••"));
    assert_eq!(
        (*low, *high, bounds.step, bounds.unit.as_deref()),
        (10., 20., Some(1.), Some("%"))
    );
    let fields: Vec<_> = inputs
        .iter()
        .map(|n| match n {
            PrefsNode::Input { field, .. } => field,
            _ => panic!(),
        })
        .collect();
    assert!(
        matches!(&fields[..], [PrefsInput::Slider { value: 3., .. }, PrefsInput::Number { value: 2.5, .. },
        PrefsInput::Select { value: SelectValue::Integer(2), .. }, PrefsInput::Text { validation_error: Some(e), .. }, PrefsInput::Tags(tags), PrefsInput::Color { value, .. }]
        if e == "端点无效" && tags == &[PrefsTag::String("dev".into()), PrefsTag::Integer(1), PrefsTag::Float(2.5)] && *value == Color::rgb(0xff8800))
    );
    assert!(s.action(disabled.on_click.clone(), None));
    assert!(s.action(inline.on_click.clone(), None));
    assert_eq!(page(&s).tabs[1].title, "inline");
    // The old inline action must no longer resolve. Named actions resolve against the new page.
    assert!(s.action(inline.on_click.clone(), None));
    assert!(matches!(update(&s), PrefsUpdate::Failed(e) if e.contains("重试")));
    assert!(s.action(named("record"), Some(SettingValue::String("new".into()))));
    assert_eq!(page(&s).tabs[1].title, "new");
    drop(s);
    host.unload(PLUGIN);
    assert!(
        host.drain().is_empty(),
        "preference views never publish to the Stage"
    );
}

#[test]
fn pending_actions_recovers_from_rejected_input_and_wakes_after_silent_cancel() {
    let f = Fixture::new();
    let (entered, release) = (Gate::new(), Gate::new());
    plugin(
        &f,
        &r#"
        local function slow() signal(ENTERED); wait(RELEASE) end
        island.on("barrier", function() signal(ENTERED) end)
        island.preferences { mount = function()
            return { actions = {
                edit = function(value, session)
                    slow()
                    if value == "bad" then error("bad input") end
                    session:set { title = value }
                end,
                cancel = slow,
            }, view = function(s) return tab(s.title or "ready", {
                p.text {value="", on_change="edit"},
                p.action {label="cancel", on_click="cancel"}
            }) end }
        end }
    "#
        .replace("ENTERED", &entered.raw().to_string())
        .replace("RELEASE", &release.raw().to_string()),
    );
    let mut host = f.start();
    let s = open(&host);
    page(&s);
    let edit = |value: &str| s.action(named("edit"), Some(SettingValue::String(value.into())));
    let cancel = || s.action(named("cancel"), None);

    // 让错误恰好落在排空和订阅之间；撤销和拒绝的动作都不能残留在计数中。
    assert!(edit("bad"));
    entered.wait();
    assert!(cancel());
    assert!(cancel());
    custom(&host, "barrier", None);
    assert!(s.try_take().is_none());
    release.open();
    entered.wait();
    assert!(s.pending_actions());
    assert!(!cancel());
    assert!(matches!(update(&s), PrefsUpdate::InputFailed(e) if e.contains("bad input")));
    assert!(!s.pending_actions());

    // 重试产生的页面不能当作最后一个取消动作的回执。
    assert!(edit("fixed"));
    entered.wait();
    assert!(cancel());
    assert!(s.pending_actions());
    release.open();
    entered.wait();
    assert_eq!(page(&s).tabs[0].title, "fixed");
    assert!(s.try_take().is_none());
    assert!(s.pending_actions());
    assert!(!signaled(s.wake_handle()));
    release.open();
    wait(s.wake_handle());
    assert!(s.try_take().is_none());
    assert!(!s.pending_actions());
    assert!(!signaled(s.wake_handle()));

    // 订阅只生效一次；失效的命名回调也要结算，但不能产生空唤醒。
    assert!(s.action(named("gone"), None));
    custom(&host, "barrier", None);
    entered.wait();
    assert!(!signaled(s.wake_handle()));
    assert!(!s.pending_actions());
    host.unload(PLUGIN);
}

#[test]
fn loading_is_visible_before_blocking_work_and_switching_revokes_the_old_session() {
    let (entered, release, closed) = (Gate::new(), Gate::new(), Gate::new());
    let f = Fixture::new();
    plugin(&f, &r#"
        local mounts, closes = 0, 0
        local retained
        island.preferences { mount = function(ctx)
            on_owner()
            mounts = mounts + 1
            if retained then
                assert(retained.session.state == nil)
                retained.session:set { phase = "stale" }
                assert(not pcall(retained.config.set, "late", true))
            end
            retained = ctx
            return {
                state = { phase = "idle" },
                view = function(s)
                    return tab(mounts .. "/" .. s.phase, { p.action { label = "测试", on_click = "test", loading = s.phase == "loading" } })
                end,
                actions = { test = function(_, session)
                    on_owner()
                    session:set { phase = "loading" }
                    signal(ENTERED)
                    wait(RELEASE)
                    assert(not pcall(ctx.config.set, "late", true))
                    session:set { phase = "late" }
                end },
                close = function(s)
                    on_owner()
                    assert(s == ctx.session and s.state)
                    closes = closes + 1
                    signal(CLOSED)
                end,
            }
        end }
        island.on("counts", function() mark(mounts .. "/" .. closes) end)
        mark("ready")
    "#.replace("ENTERED", &entered.raw().to_string()).replace("RELEASE", &release.raw().to_string()).replace("CLOSED", &closed.raw().to_string()));
    f.plugin("other", "island.preferences { mount = function() return { view = function() return island.prefs.page { tabs = {{id='other', title='other'}} } end } end }");
    let mut host = f.start();
    assert_eq!(marker(&host), "ready");
    custom(&host, "counts", None);
    assert_eq!(marker(&host), "0/0");
    let router = host.router();
    let first = open(&host);
    assert_eq!(page(&first).tabs[0].title, "1/idle");
    assert!(first.action(named("test"), None));
    entered.wait();
    let loading = page(&first);
    assert_eq!(loading.tabs[0].title, "1/loading");
    assert!(matches!(&loading.tabs[0].children[0], PrefsNode::Action(a) if a.loading));
    let old_page = Arc::downgrade(&loading);
    drop(loading);
    let other = router.open_preferences("other").unwrap().unwrap();
    assert_eq!(page(&other).tabs[0].title, "other");
    assert_eq!(first.try_take(), Some(PrefsUpdate::Closed));
    assert!(!first.action(named("test"), None));
    assert!(old_page.upgrade().is_none());
    let second = open(&host);
    assert_ne!(first.id(), second.id());
    assert_eq!(other.try_take(), Some(PrefsUpdate::Closed));
    drop(first);
    for _ in 0..600 {
        custom(&host, "noise", None);
    }
    release.open();
    closed.wait();
    assert_eq!(page(&second).tabs[0].title, "2/idle");
    drop(second);
    closed.wait();
    custom(&host, "counts", None);
    assert_eq!(marker(&host), "2/2");
    host.unload(PLUGIN);
    host.unload("other");
}

#[test]
fn config_writer_receives_typed_intents_on_the_plugin_thread_and_hot_settings_rebuild_the_page() {
    let f = Fixture::new();
    plugin_with_header(
        &f,
        r#"==Settings==
low = { type="number", label="Low", default=10, min=0 }
ink = { type="color", label="Ink", default='#123456' }
accounts = { type="custom", label="Accounts", default=[] }
exact = { type="number", label="Exact", default=9223372036854775807 }
float = { type="number", label="Float", default=1.5 }
==/Settings==
"#,
        r#"
        -- The session must share the host-provided credentials table, including methods.
        island.secrets = island.secrets or {}
        island.on("settings", function(t) assert(island.settings == t) end)
        island.preferences { mount = function(ctx)
            assert(ctx.secrets == island.secrets and ctx.config.get("absent") == nil)
            local merged = ctx.settings
            return { actions = { write = function(value, s)
                local c = ctx.config
                assert(ctx.session == s and merged.low == 10)
                assert(c.set("low", value) == 20 and c.get("low") == 20 and merged.low == 20)
                assert(not pcall(c.set, "low", -1) and c.get("low") == 20)
                assert(not pcall(c.set, "ink", island.ui.color.positive) and c.get("ink") == '#123456')
                local accounts = c.get("accounts")
                assert(#accounts == 0)
                accounts[1] = { name = "work", slot = "account.1", ids = { 1, 3 }, active = true }
                c.set("accounts", accounts)
                assert(c.get("accounts")[1].ids[2] == 3)
                c.set("accounts", {})
                c.set("exact", c.get("exact"))
                c.set("float", 2)
                local cycle = {}; cycle.self = cycle
                assert(not pcall(c.set, "accounts", cycle))
                assert(not pcall(c.set, "accounts", {{color=island.ui.color.positive}}))
                assert(not pcall(c.set, "accounts", { [1] = "a", [3] = "b" }))
                assert(not pcall(c.set, "accounts", { [1] = "a", name = "b" }))
                assert(c.reset("low") == 10 and c.get("low") == 10)
                s:set { done = true }
            end }, view = function(s)
                return tab(tostring(merged.low) .. "/" .. tostring(s.done or false), {
                    p.action { label = "写入", on_click = "write" },
                })
            end }
        end }
    "#,
    );
    let intents = Arc::new(Mutex::new(Vec::new()));
    let recorded = intents.clone();
    let router = PluginRouter::with_config_writer(move |spec, key, value| {
        assert_eq!(spec.id, PLUGIN);
        // SAFETY: GetCurrentThreadId reads the identity of the calling thread.
        let thread = unsafe { GetCurrentThreadId() };
        recorded
            .lock()
            .unwrap()
            .push((thread, key.to_owned(), value.clone()));
        let mut overrides = spec.settings.clone();
        match value {
            Some(value) => overrides.insert(key.into(), value),
            None => overrides.remove(key),
        };
        spec.validate_setting_edits(&overrides, &[key])
            .map(|effective| effective[key].clone())
            .map_err(|e| e.to_string())
    });
    let mut host = PluginHost::with_router(router).unwrap();
    let spec = discover(&f.dir).unwrap().plugins.pop().unwrap();
    // SAFETY: The test owns the discovered source and all modules available to it.
    unsafe { host.load(spec, None) }.unwrap();
    let s = open(&host);
    assert_eq!(page(&s).tabs[0].title, "10/false");
    assert!(intents.lock().unwrap().is_empty());
    assert!(s.action(named("write"), Some(SettingValue::Integer(20))));
    assert_eq!(page(&s).tabs[0].title, "10/true");
    let writes = intents.lock().unwrap().clone();
    assert_eq!(writes.len(), 7);
    let owner = host
        .generation(PLUGIN)
        .unwrap()
        .thread_id
        .load(std::sync::atomic::Ordering::Acquire);
    assert!(writes.iter().all(|(thread, _, _)| *thread == owner));
    let accounts = writes[2].2.as_ref().unwrap().as_array().unwrap();
    assert_eq!(accounts[0]["slot"].as_str(), Some("account.1"));
    assert_eq!(accounts[0]["active"].as_bool(), Some(true));
    assert_eq!(writes[3].2, Some(toml::Value::Array(vec![])));
    assert_eq!(writes[4].2, Some(toml::Value::Integer(i64::MAX)));
    assert_eq!(writes[5].2, Some(toml::Value::Float(2.)));
    assert_eq!(writes[6].2, None);
    let settings = host.plugins()[0]
        .validate_settings(&toml::toml! { low = 18 })
        .unwrap();
    // SAFETY: This fixture installs its settings listener before mount.
    unsafe { host.update_settings(PLUGIN, settings, None) }.unwrap();
    assert_eq!(page(&s).tabs[0].title, "18/true");
    host.unload(PLUGIN);
    assert_eq!(s.try_take(), Some(PrefsUpdate::Closed));
}

#[test]
fn subview_opened_by_hot_settings_pins_displayed_values_across_partial_saves() {
    let f = Fixture::new();
    plugin_with_header(
        &f,
        THRESHOLDS,
        r#"
        island.on("settings", function() end)
        island.preferences { mount = function(ctx)
            local function cancel() mark("cancel") end
            return { actions = {
                save = function() ctx.config.commit { settings = { low = 3 } } end,
                both = function() ctx.config.commit { settings = { low = 4, high = 5 } } end,
            }, view = function()
                if ctx.settings.low == 0 then return tab("empty") end
                return p.page { tabs = {{id="a", title="test"}}, subview = p.subview {
                    title=tostring(ctx.settings.high), on_close=cancel, children={},
                    footer_actions={p.action{label="one",on_click="save"},p.action{label="both",on_click="both"},
                        p.action{label="back",on_click=cancel}, p.action{label="disabled",disabled=true,on_click=cancel}}
                } }
            end }
        end }
    "#,
    );
    let values = |low: i64, high: i64| {
        toml::Table::from_iter([("low".into(), low.into()), ("high".into(), high.into())])
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let mut router = PluginRouter::default();
    router.set_draft_writer(move |draft| {
        tx.send(draft.base).unwrap();
        let mut effective = values(1, 20);
        effective.extend(draft.settings);
        Ok(effective)
    });
    let mut host = PluginHost::with_router(router).unwrap();
    let spec = discover(&f.dir).unwrap().plugins.pop().unwrap();
    // SAFETY: 测试独占插件目录、脚本及可加载模块。
    unsafe { host.load(spec, None) }.unwrap();
    let s = open(&host);
    assert!(page(&s).subview.is_none());
    let mut last_close = None;
    let mut draft = None;
    for high in [10, 20] {
        let settings = host.plugins()[0]
            .validate_settings(&values(1, high))
            .unwrap();
        // SAFETY: 只替换自有夹具的 Settings，监听器已在挂载前注册。
        unsafe { host.update_settings(PLUGIN, settings, None) }.unwrap();
        let page = page(&s);
        let sub = page.subview.as_ref().unwrap();
        assert_eq!(sub.title, high.to_string());
        assert_eq!(sub.on_close, sub.footer_actions[2].on_click);
        assert_ne!(sub.on_close, sub.footer_actions[3].on_click);
        // 同一个 Lua 函数保持编辑焦点，但旧页的内联动作不能借新页继续投递。
        assert_eq!(*draft.get_or_insert(sub.draft_id), sub.draft_id);
        assert_ne!(last_close.as_ref(), Some(&sub.on_close));
        last_close = Some(sub.on_close.clone());
    }
    assert!(s.action(named("save"), None));
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(5)).unwrap()["low"],
        1.into()
    );
    assert!(s.action(named("both"), None));
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        values(3, 10)
    );
    assert!(s.action(last_close.unwrap(), None));
    assert_eq!(marker(&host), "cancel");
    host.unload(PLUGIN);
}

#[test]
fn set_and_reset_pause_the_watchdog_only_while_waiting_for_the_writer() {
    let f = Fixture::new();
    let (in_lua, resume_lua) = (Gate::new(), Gate::new());
    plugin_with_header(
        &f,
        THRESHOLDS,
        &format!(
            r#"
        island.preferences {{ mount = function(ctx)
            return {{ actions = {{ write = function(_, session)
                assert(ctx.config.set("low", 20) == 20)
                signal({0}); wait({1})
                assert(not pcall(ctx.config.reset, "low"))
                signal({0}); wait({1})
                session:set {{ done = true }}
            end }}, view = function(state)
                return tab(state.done and "done" or "ready", {{p.action {{label="save", on_click="write"}}}})
            end }}
        end }}
    "#,
            in_lua.raw(),
            resume_lua.raw()
        ),
    );
    let (in_writer, resume_writer) = (Arc::new(Gate::new()), Arc::new(Gate::new()));
    let (entered, release) = (in_writer.clone(), resume_writer.clone());
    let router = PluginRouter::with_config_writer(move |_, _, value| {
        entered.open();
        release.wait();
        value.ok_or_else(|| "reset refused by test writer".to_owned())
    });
    let mut host = PluginHost::with_router(router).unwrap();
    let spec = discover(&f.dir).unwrap().plugins.pop().unwrap();
    // SAFETY: This fixture owns the source and all reachable modules.
    unsafe { host.load(spec, None) }.unwrap();
    let generation = host.generation(PLUGIN).unwrap();
    let session = open(&host);
    assert_eq!(page(&session).tabs[0].title, "ready");
    assert!(session.action(named("write"), None));
    for call in ["set", "reset"] {
        in_writer.wait();
        assert!(generation.busy_for().is_none(), "{call}");
        if call == "set" {
            assert!(host.recv_timeout(Duration::from_millis(2200)).is_none());
        }
        resume_writer.open();
        in_lua.wait();
        assert!(generation.busy_for().is_some(), "{call}");
        resume_lua.open();
    }
    assert_eq!(page(&session).tabs[0].title, "done");
    assert_eq!(host.diagnostics().plugins[0].health, PluginHealth::Running);
}

#[test]
fn preview_returns_real_activity_and_alert_slots_without_mounting_a_page_or_publishing() {
    let f = Fixture::new();
    plugin(
        &f,
        r#"
        local ui = island.ui
        island.preferences {
            mount = function() error("preview mounted a page") end,
            preview = function(r)
                on_owner()
                if r.channel == "no-view" then return nil end
                if r.channel == "bad" then error("private-preview: C++ exception") end
                if r.channel == "empty" then return { view = {} } end
                if r.channel == "blank" or r.channel == "reader" then
                    local bottom = r.channel == "reader" and ui.scroll_text("长文", {key="body"}) or ui.hstack {}
                    return { view = { compact = { leading = ui.text("peek") }, expanded = { bottom = bottom } } }
                end
                if r.channel == "invalid" then return { view = { minimal = "fake" } } end
                if r.channel == "invalid-accent" then
                    return { accent = ui.text("bad"), view = { minimal = ui.text("valid") } }
                end
                if r.kind == "activity" then
                    assert(r.channel == "now" and r.level == nil)
                    return { accent = '#12345680', view = {
                        compact = { leading = ui.symbol("Music"), trailing = ui.text("playing") },
                        minimal = ui.ring(0.25),
                        expanded = { size = "l", center = ui.text("album"), bottom = ui.button(ui.symbol("Pause"), function() error("preview ran a button") end) },
                    } }
                end
                assert(r.kind == "alert" and r.channel == "device")
                return { accent = ui.color.positive, view = {
                    compact = { trailing = ui.text("connected") }, expanded = { center = ui.text(r.level) },
                } }
            end,
        }
    "#,
    );
    let mut host = f.start();
    let router = host.router();
    let preview = |request| router.request_preview(PLUGIN, request).unwrap().wait();
    let playing = preview(activity("now")).unwrap();
    assert_eq!(playing.accent, Some(Color::rgba(0x12345680)));
    assert_eq!(text(&playing.views.compact_trailing), "playing");
    assert_eq!(text(&playing.views.expanded.center), "album");
    assert_eq!(playing.views.expanded.size, ExpandedSize::L);
    assert!(matches!(
        playing.views.expanded.bottom.unwrap().kind,
        ViewKind::Button { .. }
    ));
    for (level, expected) in [
        (InterruptionLevel::Peek, "peek"),
        (InterruptionLevel::Banner, "banner"),
        (InterruptionLevel::Prominent, "prominent"),
    ] {
        let alert = preview(PreviewRequest::Alert {
            channel: "device".into(),
            level,
        })
        .unwrap();
        assert_eq!(text(&alert.views.compact_trailing), "connected");
        assert_eq!(text(&alert.views.expanded.center), expected);
        assert_eq!(alert.accent, Some(Color::semantic(Role::Positive)));
    }
    assert_eq!(
        preview(activity("no-view")),
        Err(PreviewUnavailable::NotImplemented)
    );
    assert!(host.try_recv().is_none());
    let unavailable = Err(PreviewUnavailable::Failed(
        "无法获取插件预览，请查看诊断".into(),
    ));
    for channel in ["bad", "empty", "invalid", "invalid-accent"] {
        assert_eq!(preview(activity(channel)), unavailable);
    }
    assert!(preview(activity("reader")).is_ok());
    for channel in ["blank", "reader"] {
        assert_eq!(
            preview(PreviewRequest::Alert {
                channel: channel.into(),
                level: InterruptionLevel::Peek,
            }),
            unavailable
        );
    }
    assert_eq!(preview(activity("now")).unwrap().accent, playing.accent);
    assert!(host.try_recv().is_none(), "预览失败不应打扰桌面");
    let info = &host.diagnostics().plugins[0];
    assert_eq!(info.health, PluginHealth::Running);
    assert_eq!(info.recent_log.len(), 6);
    for (entry, kind) in info.recent_log.iter().zip([
        "Activity", "Activity", "Activity", "Activity", "Alert", "Alert",
    ]) {
        assert_eq!(entry.level, island_script::LogLevel::Warning);
        assert!(entry.message.contains(kind) && entry.message.contains("预览失败"));
        assert!(!entry.message.contains("private-preview") && !entry.message.contains("traceback"));
    }
    host.unload(PLUGIN);
    assert_eq!(
        router
            .request_preview(PLUGIN, activity("now"))
            .unwrap()
            .try_take(),
        Some(Err(PreviewUnavailable::NotRunning))
    );
}

#[test]
fn nested_preview_failure_stays_off_the_page_and_leaves_the_callback_alert_available() {
    let f = Fixture::new();
    plugin(
        &f,
        r#"
        local session
        island.preferences {
            preview = function() session:set { failed = true } end,
            mount = function(ctx)
                session = ctx.session
                return {
                    view = function(s)
                        if s.failed then error("private-preview-view") end
                        return tab("ready", {p.action {label="check", on_click="check"}})
                    end,
                    actions = {check = assert(loadstring("island.secrets.get('')", "@private-credential-stack"))},
                }
            end,
        }
    "#,
    );
    let mut host = f.start();
    let s = open(&host);
    page(&s);
    let preview = host
        .router()
        .request_preview(PLUGIN, activity("now"))
        .unwrap();
    assert!(matches!(preview.wait(), Err(PreviewUnavailable::Failed(_))));
    assert_eq!(s.try_take(), None);
    assert!(host.try_recv().is_none());

    // 空槽名在触及凭据库前被拒绝。外层 Lua 堆栈不能随凭据错误进入任何诊断出口。
    assert!(s.action(named("check"), None));
    assert_eq!(update(&s), PrefsUpdate::Failed("凭据操作失败".into()));
    let HostCommand::Alert(alert) = next(&host) else {
        panic!()
    };
    assert_eq!(text(&alert.views.expanded.center), "test: 凭据操作失败");
    let info = &host.diagnostics().plugins[0];
    assert!(
        !info
            .recent_log
            .iter()
            .any(|e| e.message.contains("private-"))
    );
    host.unload(PLUGIN);
}

#[test]
fn completed_preview_has_a_signaled_handle_before_the_next_vm_event() {
    let f = Fixture::new();
    let completed = Gate::new();
    plugin(
        &f,
        &format!(
            r#"
        island.preview(function() return {{view={{minimal=island.ui.text("ready")}}}} end)
        island.on("barrier", function() signal({}) end)
    "#,
            completed.raw()
        ),
    );
    let host = f.start();
    let mut preview = host
        .router()
        .request_preview(PLUGIN, activity("now"))
        .unwrap();
    custom(&host, "barrier", None);
    completed.wait();
    assert!(signaled(preview.wake_handle()));
    assert!(preview.try_take().unwrap().is_ok());
}

#[test]
fn preview_deadline_wakes_without_lua_and_expires_queued_work_and_late_replies() {
    let (entered, release) = (Gate::new(), Gate::new());
    let f = Fixture::new();
    plugin(
        &f,
        &r#"
        local count = 0
        local function block() signal(ENTERED); wait(RELEASE) end
        island.on("block", block)
        island.preview(function(r)
            on_owner()
            count = count + 1
            if r.channel == "slow" then block() end
            return { view = { minimal = island.ui.text(tostring(count)) } }
        end)
    "#
        .replace("ENTERED", &entered.raw().to_string())
        .replace("RELEASE", &release.raw().to_string()),
    );
    let mut host = f.start();
    let router = host.router();
    let mut slow = router.request_preview(PLUGIN, activity("slow")).unwrap();
    entered.wait();
    let start = Instant::now();
    let mut queued = router
        .request_preview(PLUGIN, activity("must not run"))
        .unwrap();
    assert!(queued.try_take().is_none());
    wait(slow.wake_handle());
    assert_eq!(slow.try_take(), Some(Err(PreviewUnavailable::TimedOut)));
    wait(queued.wake_handle());
    assert_eq!(queued.try_take(), Some(Err(PreviewUnavailable::TimedOut)));
    assert!(start.elapsed() >= PREVIEW_TIMEOUT.saturating_sub(Duration::from_millis(5)));
    release.open();
    let next = router
        .request_preview(PLUGIN, activity("next"))
        .unwrap()
        .wait()
        .unwrap();
    assert_eq!(
        text(&next.views.minimal),
        "2",
        "expired inbox work never entered Lua"
    );
    assert!(slow.try_take().is_none() && queued.try_take().is_none());
    // An on-time success survives a late read, but cannot survive retirement of its generation.
    let pending = router.request_preview(PLUGIN, activity("now")).unwrap();
    wait(pending.wake_handle());
    host.unload(PLUGIN);
    assert_eq!(pending.wait(), Err(PreviewUnavailable::NotRunning));
}

#[test]
fn unavailable_contracts_respond_without_waiting_for_a_blocked_vm() {
    let f = Fixture::new();
    let (entered, release) = (Gate::new(), Gate::new());
    plugin(
        &f,
        &format!(
            "island.on('block', function() signal({}); wait({}) end)",
            entered.raw(),
            release.raw()
        ),
    );
    let mut host = f.start();
    let router = host.router();
    assert!(router.open_preferences("absent").unwrap().is_none());
    let mut absent = router.request_preview("absent", activity("a")).unwrap();
    assert!(signaled(absent.wake_handle()));
    assert_eq!(absent.try_take(), Some(Err(PreviewUnavailable::NotRunning)));
    let s = open(&host);
    assert_eq!(update(&s), PrefsUpdate::NotImplemented);
    custom(&host, "block", None);
    entered.wait();
    let mut unimplemented = router.request_preview(PLUGIN, activity("a")).unwrap();
    assert!(signaled(unimplemented.wake_handle()));
    assert_eq!(
        unimplemented.try_take(),
        Some(Err(PreviewUnavailable::NotImplemented))
    );
    release.open();
    host.unload(PLUGIN);
    assert_eq!(s.try_take(), Some(PrefsUpdate::Closed));
    assert!(router.prefs_capabilities(PLUGIN).is_none());
}

#[test]
fn evicting_a_queued_preview_wakes_its_waiter_with_an_inbox_error() {
    let f = Fixture::new();
    let (entered, release) = (Gate::new(), Gate::new());
    plugin(
        &f,
        &format!(
            r#"
        island.on("block", function() signal({}); wait({}) end)
        island.preview(function() error("evicted preview reached Lua") end)
    "#,
            entered.raw(),
            release.raw()
        ),
    );
    let mut host = f.start();
    custom(&host, "block", None);
    entered.wait();
    let mut evicted = host
        .router()
        .request_preview(PLUGIN, activity("first"))
        .unwrap();
    for _ in 0..512 {
        custom(&host, "noise", None);
    }
    let woke = previews_woke_before_deadline(&[&evicted]);
    let outcome = evicted.try_take();
    release.open();
    host.unload(PLUGIN);
    assert!(
        woke,
        "eviction should wake the waiter while the plugin is still blocked"
    );
    assert!(
        matches!(outcome, Some(Err(PreviewUnavailable::Failed(reason))) if reason.contains("inbox is full"))
    );
}

#[test]
fn retirement_wakes_both_queued_and_executing_previews_before_their_deadlines() {
    let f = Fixture::new();
    let (entered, release, exited) = (Gate::new(), Gate::new(), Gate::new());
    plugin(
        &f,
        &format!(
            r#"
        island.preview(function(request)
            assert(request.channel == "active")
            signal({}); wait({})
            return {{view = {{minimal = island.ui.text("retired")}}}}
        end)
        island.on("unload", function() signal({}) end)
        mark("ready")
    "#,
            entered.raw(),
            release.raw(),
            exited.raw()
        ),
    );
    let mut host = f.start();
    assert_eq!(marker(&host), "ready");
    let router = host.router();
    let mut active = router.request_preview(PLUGIN, activity("active")).unwrap();
    entered.wait();
    let mut queued = router.request_preview(PLUGIN, activity("queued")).unwrap();
    assert_eq!(
        host.unload_with_timeout(PLUGIN, Duration::ZERO),
        island_script::UnloadResult::Abandoned
    );
    let woke = previews_woke_before_deadline(&[&active, &queued]);
    let active_result = active.try_take();
    let queued_result = queued.try_take();
    plugin(
        &f,
        r#"island.preview(function() return {view = {minimal = island.ui.text("successor")}} end)"#,
    );
    let spec = discover(&f.dir).unwrap().plugins.pop().unwrap();
    // SAFETY: This fixture owns the replacement plugin and loads it into a new VM.
    unsafe { host.load(spec, None) }.unwrap();
    let successor = router.request_preview(PLUGIN, activity("new")).unwrap();
    release.open();
    exited.wait();
    assert!(
        woke,
        "generation retirement must signal all outstanding preview timers"
    );
    assert_eq!(active_result, Some(Err(PreviewUnavailable::NotRunning)));
    assert_eq!(queued_result, Some(Err(PreviewUnavailable::NotRunning)));
    assert!(active.try_take().is_none() && queued.try_take().is_none());
    assert_eq!(text(&successor.wait().unwrap().views.minimal), "successor");
    host.unload(PLUGIN);
}

#[test]
fn reload_abandons_blocked_work_and_only_the_successor_can_publish_or_write() {
    let (entered, release, exited) = (Gate::new(), Gate::new(), Gate::new());
    let f = Fixture::new();
    plugin(&f, &r#"
        island.preferences { mount = function(ctx)
            return {
                view = function(s) return tab(s.title or "old", { p.action { label = "run", on_click = "run" } }) end,
                actions = { run = function(_, s)
                    signal(ENTERED); wait(RELEASE)
                    assert(not pcall(ctx.config.set, "stale", true))
                    s:set { title = "stale" }
                end },
            }
        end }
        island.on("unload", function() signal(EXITED) end)
    "#.replace("ENTERED", &entered.raw().to_string()).replace("RELEASE", &release.raw().to_string()).replace("EXITED", &exited.raw().to_string()));
    let writer =
        PluginRouter::with_config_writer(|_, _, _| panic!("stale generation submitted a write"));
    let mut host = PluginHost::with_router(writer).unwrap();
    let spec = discover(&f.dir).unwrap().plugins.pop().unwrap();
    // SAFETY: Only our test code is loaded from the temporary plugin directory.
    unsafe { host.load(spec, None) }.unwrap();
    let old = open(&host);
    assert_eq!(page(&old).tabs[0].title, "old");
    old.action(named("run"), None);
    entered.wait();
    assert!(old.pending_actions());
    assert_eq!(
        host.unload_with_timeout(PLUGIN, Duration::ZERO),
        island_script::UnloadResult::Abandoned
    );
    assert_eq!(old.try_take(), Some(PrefsUpdate::Closed));
    assert!(!old.pending_actions());
    plugin(
        &f,
        r#"island.preferences { mount = function() return { view = function() return tab("new") end } end }"#,
    );
    let spec = discover(&f.dir).unwrap().plugins.pop().unwrap();
    // SAFETY: The replacement is another test-owned script with its own VM.
    unsafe { host.load(spec, None) }.unwrap();
    let new = open(&host);
    assert_eq!(page(&new).tabs[0].title, "new");
    assert!(!old.action(named("run"), None));
    assert!(!host.send(PLUGIN, PluginEvent::PrefsClose(old.id())));
    release.open();
    exited.wait();
    assert!(!signaled(old.wake_handle()));
    assert!(new.try_take().is_none());
    host.unload(PLUGIN);
}

#[test]
fn invalid_trees_report_inline_errors_and_recover_on_the_same_vm() {
    let f = Fixture::new();
    plugin(
        &f,
        r#"
        local active
        island.on("case", function(name) active:set { name = name } end)
        island.preferences { mount = function(ctx)
            active = ctx.session
            return { view = function(s)
                local name = s.name
                if name == "tabs" then return p.page { tabs = {} } end
                if name == "duplicate" then return p.page { tabs = {{id="a",title="1"},{id="a",title="2"}} } end
                if name == "summary" then return tab(name, { p.summary_strip { items = {} } }) end
                if name == "range" then return tab(name, { p.range_pair { low=20, high=10, on_change=function() end } }) end
                if name == "cycle" then
                    local children = {}; local section = p.section { title="cycle", children=children }
                    children[1] = section
                    return tab(name, children)
                end
                if name == "nested" then return tab(name, { tab("nested") }) end
                if name == "setting" or name == "settings_section" then
                    local field = p[name] { key = "token" }
                    return p.page { tabs = {{id="a", title="a"}}, subview = p.subview {
                        title="draft", on_close=function() end, children = {
                            p.section { title="section", children={p.row {title="row", trailing=field}} }
                        }
                    } }
                end
                if name == "action" then return tab(name, { p.action { label="go", on_click="absent" } }) end
                if name == "boolean" then return tab(name, { p.toggle { value=1, on_change=function() end } }) end
                return tab(name or "valid", { p.range_pair { low=10, high=20, on_change=function() end } })
            end }
        end }
    "#,
    );
    let mut host = f.start();
    let s = open(&host);
    let valid = page(&s);
    assert_eq!(valid.tabs[0].title, "valid");
    let PrefsNode::RangePair { bounds, .. } = &valid.tabs[0].children[0] else {
        panic!("expected a range pair")
    };
    assert!(bounds.min.is_none() && bounds.max.is_none());
    for (name, reason) in [
        ("tabs", "at least one tab"),
        ("duplicate", "duplicate id"),
        ("summary", "at least one metric"),
        ("range", "low <= high"),
        ("cycle", "cyclic"),
        ("nested", "nested"),
        ("setting", "managed Settings"),
        ("settings_section", "managed Settings"),
        ("action", "absent"),
        ("boolean", "boolean"),
    ] {
        custom(&host, "case", Some(name));
        let result = update(&s);
        assert!(
            matches!(&result, PrefsUpdate::Failed(e) if e.contains(reason)),
            "{result:?}"
        );
    }
    custom(&host, "case", Some("recovered"));
    assert_eq!(page(&s).tabs[0].title, "recovered");
    let HostCommand::Alert(banner) = next(&host) else {
        panic!()
    };
    assert!(text(&banner.views.expanded.center).contains("at least one tab"));
    host.unload(PLUGIN);
}

#[test]
fn a_secret_cannot_be_forwarded_to_a_same_named_text_input_after_rebuild() {
    let f = Fixture::new();
    let (entered, release) = (Gate::new(), Gate::new());
    plugin(
        &f,
        &r#"
        local session, saves = nil, 0
        island.on("rebuild", function()
            signal(ENTERED); wait(RELEASE)
            session:set { plain = true }
        end)
        island.on("refresh", function() session:set {}; mark("saves:" .. saves) end)
        island.preferences { mount = function(ctx)
            session = ctx.session
            local save = p.action {label="save", on_click="save"}
            return { actions = { edit = function(value) error(value) end,
                                 save = function() saves = saves + 1; mark("saved") end },
                view = function(s)
                    if s.plain then
                        return tab("plain", {p.text {value="", on_change="edit"}, save})
                    end
                    return tab("private", {p.secret {label="token", has_value=false,
                        on_change="edit", on_clear=function() end}, save})
                end }
        end }
    "#
        .replace("ENTERED", &entered.raw().to_string())
        .replace("RELEASE", &release.raw().to_string()),
    );
    let mut host = f.start();
    let s = open(&host);
    let initial = page(&s);
    let PrefsNode::SecretInput { on_change, .. } = &initial.tabs[0].children[0] else {
        panic!()
    };
    custom(&host, "rebuild", None);
    entered.wait();
    let secret = "old-credential";
    assert!(s.action(on_change.clone(), Some(SettingValue::String(secret.into()))));
    assert!(s.action(named("save"), None));
    custom(&host, "refresh", None);
    release.open();
    // 异步重绘也不能吞掉输入失败，读完错误后才接受新动作。
    assert_eq!(marker(&host), "saves:0");
    assert_eq!(page(&s).tabs[0].title, "plain");
    assert!(!s.action(named("save"), None));
    assert!(
        matches!(update(&s), PrefsUpdate::InputFailed(e) if e.contains("重试") && !e.contains(secret))
    );
    assert!(s.action(named("save"), None));
    assert_eq!(marker(&host), "saved");
    assert!(host.drain().is_empty());
    assert!(host.diagnostics().plugins[0].recent_log.is_empty());
    host.unload(PLUGIN);
}

#[test]
fn failed_credential_clear_cancels_the_queued_save() {
    let f = Fixture::new();
    let (entered, release) = (Gate::new(), Gate::new());
    plugin(
        &f,
        &r#"
        local saves = 0
        local function clear(value)
            assert(value == nil)
            signal(ENTERED); wait(RELEASE)
            error("private-clear-error")
        end
        island.on("check", function() mark("saves:" .. saves) end)
        island.preferences { mount = function()
            return { actions = { clear=clear, save=function() saves=saves+1 end },
                view = function()
                    return tab("draft", {
                        p.secret {label="token", has_value=true, on_change="clear", on_clear="clear"},
                        p.secret {label="key", has_value=true, on_change=clear, on_clear=clear},
                        p.action {label="save", on_click="save"}
                    })
                end }
        end }
        "#
        .replace("ENTERED", &entered.raw().to_string())
        .replace("RELEASE", &release.raw().to_string()),
    );
    let mut host = f.start();
    let s = open(&host);
    let initial = page(&s);
    for field in &initial.tabs[0].children[..2] {
        let PrefsNode::SecretInput {
            on_change,
            on_clear,
            ..
        } = field
        else {
            panic!()
        };
        assert_ne!(on_change, on_clear);
        assert!(s.action(on_clear.clone(), None));
        entered.wait();
        assert!(s.action(named("save"), None));
        custom(&host, "check", None);
        release.open();
        assert!(matches!(update(&s), PrefsUpdate::InputFailed(e)
            if e.contains("credential input failed") && !e.contains("private-clear-error")));
        if matches!(on_clear, ActionId::ClearNamed(_)) {
            assert!(matches!(next(&host), HostCommand::Alert(_)));
        }
        assert_eq!(marker(&host), "saves:0");
    }
    host.unload(PLUGIN);
}

#[test]
fn preferences_cannot_save_past_evicted_input_or_overflow() {
    let f = Fixture::new();
    let (entered, release) = (Gate::new(), Gate::new());
    plugin(&f, &r#"
        island.on("block", function() signal(ENTERED); wait(RELEASE) end)
        island.preferences { mount = function(ctx)
            local changed = false
            return { actions = {
                edit = function(value) changed = value == "new" end,
                save = function() ctx.session:set { result = changed and "new" or "old" } end
            }, view = function(s) return tab(s.result or "ready", {
                p.secret {label="token", has_value=false, on_change="edit", on_clear=function() end},
                p.action {label="save", on_click="save"}
            }) end }
        end }
    "#.replace("ENTERED", &entered.raw().to_string()).replace("RELEASE", &release.raw().to_string()));
    let mut host = f.start();
    let s = open(&host);
    let initial = page(&s);
    let PrefsNode::SecretInput { on_change, .. } = &initial.tabs[0].children[0] else {
        panic!()
    };
    let edit = || s.action(on_change.clone(), Some(SettingValue::String("new".into())));
    custom(&host, "block", None);
    entered.wait();
    assert!(edit());
    assert!(s.action(named("save"), None));
    for _ in 0..512 {
        custom(&host, "noise", None);
    }
    release.open();
    assert_eq!(page(&s).tabs[0].title, "new");
    custom(&host, "block", None);
    entered.wait();
    assert!(edit());
    assert!(s.pending_actions());
    assert!((0..=256).any(|_| !edit()));
    assert!(!s.action(named("save"), None));
    assert_eq!(update(&s), PrefsUpdate::Closed);
    assert!(!s.pending_actions());
    release.open();
    host.unload(PLUGIN);
}

#[test]
fn secret_callback_errors_never_echo_the_input_in_pages_or_diagnostics() {
    let f = Fixture::new();
    f.install_fault_module();
    plugin(
        &f,
        r#"
        island.preferences { mount = function(ctx)
            return { actions = { secret = function(value)
                    assert(loadstring("local s, value = ...; s:set {fail = value}", "@" .. value))(ctx.session, value)
                end },
                view = function(s)
                    if s.fail == "private-native-input" then require "fault" end
                    if s.fail then error(s.fail) end
                    return tab("draft", {p.secret {label="token", has_value=false,
                        on_change="secret", on_clear=function() end}})
                end }
        end }
    "#,
    );
    let mut host = f.start();
    let s = open(&host);
    let initial = page(&s);
    let PrefsNode::SecretInput { on_change, .. } = &initial.tabs[0].children[0] else {
        panic!()
    };
    let secret = "private-fixture-input C++ exception";
    assert!(s.action(on_change.clone(), Some(SettingValue::String(secret.into()))));
    assert!(
        matches!(update(&s), PrefsUpdate::InputFailed(e) if e.contains("credential input failed") && !e.contains(secret))
    );
    let HostCommand::Alert(banner) = next(&host) else {
        panic!()
    };
    assert!(!text(&banner.views.expanded.center).contains(secret));
    let logs = &host.router().diagnostics().plugins[0].recent_log;
    assert!(
        logs.iter()
            .any(|e| e.message.contains("credential input failed"))
    );
    assert!(!logs.iter().any(|e| e.message.contains(secret)));
    assert!(s.action(
        on_change.clone(),
        Some(SettingValue::String("private-native-input".into()))
    ));
    let HostCommand::Alert(fatal) = next(&host) else {
        panic!()
    };
    assert!(text(&fatal.views.expanded.center).contains("C++ 异常"));
    assert!(!text(&fatal.views.expanded.center).contains("private-native-input"));
    assert_eq!(s.try_take(), Some(PrefsUpdate::Closed));
    let info = &host.diagnostics().plugins[0];
    assert!(matches!(&info.health, PluginHealth::Fatal { error }
        if error.contains("C++ 异常") && !error.contains("private-native-input")));
    assert!(
        !info
            .recent_log
            .iter()
            .any(|e| e.message.contains("private-native-input"))
    );
    host.unload(PLUGIN);
}

const REPAIRABLE_PAGE: &str = r#"
    local active
    island.on("reject", function(mode)
        local previous = active.state
        local ok = pcall(active.set, active, { draft = "rejected", failure = mode })
        assert(not ok)
        mark(rawequal(active.state, previous) and "rolled back" or "changed")
    end)
    island.on("refresh", function()
        active:set { draft = "fresh" }
        mark("refreshed")
    end)
    island.preferences { mount = function(ctx)
        active = ctx.session
        return { state = { draft = "initial" }, view = function(s, session)
            assert(rawequal(s, session.state), "view did not see candidate state")
            local repair = p.action { label = "repair", on_click = function(next_title)
                assert(rawequal(s, session.state), "old action lost its committed state")
                session:set { draft = next_title }
            end }
            if s.failure == "view" then error("view rejected candidate") end
            if s.failure == "tree" then return tab(s.draft, { repair, p.page{} }) end
            return tab(s.draft, { repair })
        end }
    end }
"#;

#[test]
fn a_failed_first_view_can_retry_from_the_merged_mount_state() {
    let f = Fixture::new();
    plugin(
        &f,
        r#"
        local active
        island.on("retry", function() active:set { ready = true } end)
        island.preferences { mount = function(ctx)
            active = ctx.session
            active:set { suffix = "seed" }
            return { state = { title = "initial" }, view = function(s)
                assert(s.ready, "not ready")
                return tab(s.title .. "/" .. s.suffix)
            end }
        end }
    "#,
    );
    let mut host = f.start();
    let s = open(&host);
    assert!(matches!(update(&s), PrefsUpdate::Failed(e) if e.contains("not ready")));
    custom(&host, "retry", None);
    assert_eq!(page(&s).tabs[0].title, "initial/seed");
    host.unload(PLUGIN);
}

#[test]
fn rejected_view_and_tree_leave_the_last_successful_state_and_inline_action_usable() {
    let f = Fixture::new();
    plugin(&f, REPAIRABLE_PAGE);
    let mut host = f.start();
    let s = open(&host);
    let mut valid = page(&s);
    for (mode, reason) in [
        ("view", "view rejected candidate"),
        ("tree", "cannot be nested"),
    ] {
        custom(&host, "reject", Some(mode));
        assert_eq!(marker(&host), "rolled back");
        assert!(matches!(update(&s), PrefsUpdate::Failed(e) if e.contains(reason)));
        let PrefsNode::Action(repair) = &valid.tabs[0].children[0] else {
            panic!()
        };
        assert!(s.action(
            repair.on_click.clone(),
            Some(SettingValue::String(mode.into()))
        ));
        valid = page(&s);
        assert_eq!(valid.tabs[0].title, mode);
    }
    host.unload(PLUGIN);
}

#[test]
fn an_unread_valid_page_precedes_its_inline_error_and_a_success_supersedes_both() {
    let f = Fixture::new();
    plugin(&f, REPAIRABLE_PAGE);
    let mut host = f.start();
    let s = open(&host);
    custom(&host, "reject", Some("view"));
    marker(&host); // Both updates have been published before the first window read.
    assert_eq!(page(&s).tabs[0].title, "initial");
    assert!(matches!(update(&s), PrefsUpdate::Failed(e) if e.contains("view rejected candidate")));
    assert!(s.try_take().is_none());
    custom(&host, "refresh", None);
    assert_eq!(marker(&host), "refreshed");
    custom(&host, "reject", Some("tree"));
    marker(&host);
    custom(&host, "refresh", None);
    assert_eq!(marker(&host), "refreshed");
    assert!(s.pending_actions());
    assert_eq!(page(&s).tabs[0].title, "fresh");
    assert!(
        s.try_take().is_none(),
        "successful recovery clears the pending diagnostic"
    );
    host.unload(PLUGIN);
}

#[test]
fn queued_file_choice_follows_only_the_expected_confirmation_before_save() {
    let f = Fixture::new();
    let (entered, release) = (Gate::new(), Gate::new());
    plugin(
        &f,
        &r#"
        island.on("barrier", function() signal(ENTERED) end)
        island.preferences { mount=function()
            local function choose(path, session)
                if path=="b" or path=="outside" or path=="roundtrip" then
                    signal(ENTERED)
                    wait(RELEASE)
                end
                if path=="roundtrip" then
                    session:set { path="outside" }
                    session:set { path=path }
                else
                    session:set { path=path=="outside" and "other" or path }
                end
            end
            return { actions={choose=choose, save=function(_,s) s:set { saved=s.state.path } end},
                view=function(s)
                    return tab(s.saved or "未保存", {
                        p.file_picker{value=s.path or "a", on_change="choose"},
                        p.action{label="保存", on_click="save"}
                    })
                end }
        end }
        "#
        .replace("ENTERED", &entered.raw().to_string())
        .replace("RELEASE", &release.raw().to_string()),
    );
    let mut host = f.start();
    for pending in ["b", "outside", "roundtrip"] {
        let s = open(&host);
        let first = page(&s);
        let PrefsNode::Input {
            on_change: ActionId::File { field, revision },
            ..
        } = first.tabs[0].children[0]
        else {
            panic!()
        };
        assert!(s.action(
            ActionId::File { field, revision },
            Some(SettingValue::String(pending.into()))
        ));
        entered.wait();
        // 窗口已经显示在途路径，但第二次选择和保存先于第一次确认入队。
        let next = ActionId::FileAfter {
            field,
            revision,
            pending: pending.into(),
        };
        assert!(s.action(next, Some(SettingValue::String("c".into()))));
        assert!(s.action(named("save"), None));
        custom(&host, "barrier", None);
        release.open();
        entered.wait();
        let last = page(&s);
        if pending == "b" {
            assert_eq!(last.tabs[0].title, "c");
        } else {
            assert_eq!(last.tabs[0].title, "未保存");
            assert!(matches!(update(&s), PrefsUpdate::InputFailed(_)));
        }
        assert!(s.try_take().is_none());
    }
    host.unload(PLUGIN);
}

#[test]
fn file_selection_cannot_cross_coalesced_path_or_availability_changes() {
    let f = Fixture::new();
    plugin(
        &f,
        r#"
        local session
        island.on("burst", function(mode)
            session:set { mode=mode }
            session:set { mode="restored" }
            mark("published")
        end)
        island.preferences { mount=function(ctx)
            session=ctx.session
            return { actions={file=function(path) mark(path) end}, view=function(s)
                local group = s.mode ~= "implicit" and "group" or nil
                return tab("导出", {p.card {id=group, title=group and s.mode or "group", disabled=s.mode=="disabled",
                    visible=s.mode~="hidden", children={
                        p.file_picker{id="path",label="路径",value=s.mode=="path" and "b" or "a",on_change="file"}
                    }}})
            end }
        end }
        "#,
    );
    let mut host = f.start();
    let s = open(&host);
    let current = || {
        let page = page(&s);
        let PrefsNode::Card { children, .. } = page.tabs[0].children[0].content() else {
            panic!()
        };
        let PrefsNode::Input { on_change, .. } = children[0].content() else {
            panic!()
        };
        on_change.clone()
    };
    let mut before = current();
    let token = |id: &ActionId| match id {
        ActionId::File { field, revision } => (*field, *revision),
        _ => panic!("命名文件字段应携带连续身份和版本"),
    };
    for mode in ["title", "path", "hidden", "disabled", "implicit"] {
        custom(&host, "burst", Some(mode));
        // 两次重建都成功后才读取，强制窗口只拿到还原后的那一页。
        assert_eq!(marker(&host), "published");
        let after = current();
        assert!(s.try_take().is_none());
        if mode == "title" {
            assert_eq!(before, after);
        } else {
            let (field, revision) = token(&before);
            if mode == "path" {
                assert_eq!(token(&after), (field, revision + 2));
            } else {
                assert_ne!(token(&after).0, field);
            }
            assert!(s.action(before, Some(SettingValue::String("stale".into()))));
            assert!(matches!(update(&s), PrefsUpdate::InputFailed(_)));
        }
        assert!(s.action(after.clone(), Some(SettingValue::String("c".into()))));
        assert_eq!(marker(&host), "c");
        before = after;
    }
    host.unload(PLUGIN);
}

#[test]
fn only_the_latest_snapshot_and_callbacks_survive_a_burst_and_none_survive_close() {
    let (finished, closed) = (Gate::new(), Gate::new());
    let f = Fixture::new();
    plugin(
        &f,
        &r#"
        local weak = setmetatable({}, { __mode = "v" })
        local active
        island.on("burst", function()
            for i = 1, 300 do active:set { i = i } end
            signal(FINISHED)
        end)
        island.on("count", function()
            collectgarbage("collect"); collectgarbage("collect")
            local n = 0; for _, _ in pairs(weak) do n = n + 1 end
            mark(tostring(n))
        end)
        island.preferences { mount = function(ctx)
            active = ctx.session
            return {
                view = function(s)
                    local i = s.i or 0
                    local f = function() return i end
                    weak[i] = f
                    return tab(tostring(i), { p.action { label="go", on_click=f } })
                end,
                close = function() signal(CLOSED) end,
            }
        end }
    "#
        .replace("FINISHED", &finished.raw().to_string())
        .replace("CLOSED", &closed.raw().to_string()),
    );
    let mut host = f.start();
    let s = open(&host);
    let first = Arc::downgrade(&page(&s));
    custom(&host, "burst", None);
    finished.wait();
    assert!(first.upgrade().is_none());
    assert_eq!(page(&s).tabs[0].title, "300");
    assert!(s.try_take().is_none());
    custom(&host, "count", None);
    assert_eq!(marker(&host), "1");
    drop(s);
    closed.wait();
    custom(&host, "count", None);
    assert_eq!(marker(&host), "0");
    host.unload(PLUGIN);
}

#[test]
fn recoverable_close_errors_allow_reselection_and_fatal_preview_errors_retire_the_generation() {
    let closed = Gate::new();
    let f = Fixture::new();
    f.install_fault_module();
    plugin(
        &f,
        &r#"
        local n = 0
        local definition = {
            state = { draft = "initial" },
            view = function(s) return tab(n .. "/" .. s.draft, {p.action { label="edit", on_click="edit" }}) end,
            actions = { edit = function(_, session) session:set { draft = "changed" } end },
            close = function() if n == 1 then error("close diagnostic") end end,
        }
        island.preferences { mount = function()
            n = n + 1
            return definition
        end, preview = assert(loadstring([[
            island.ui.canvas(1, 1, function() require "fault" end)
        ]], "@private-preview-stack")) }
        island.on("unload", function() signal(CLOSED) end)
    "#
        .replace("CLOSED", &closed.raw().to_string()),
    );
    let mut host = f.start();
    let first = open(&host);
    assert_eq!(page(&first).tabs[0].title, "1/initial");
    assert!(first.action(named("edit"), None));
    assert_eq!(page(&first).tabs[0].title, "1/changed");
    let second = open(&host);
    assert_eq!(first.try_take(), Some(PrefsUpdate::Closed));
    assert_eq!(page(&second).tabs[0].title, "2/initial");
    let HostCommand::Alert(recoverable) = next(&host) else {
        panic!()
    };
    assert!(text(&recoverable.views.expanded.center).contains("close diagnostic"));
    let router = host.router();
    let response = router.request_preview(PLUGIN, activity("fatal")).unwrap();
    closed.wait();
    assert_eq!(second.try_take(), Some(PrefsUpdate::Closed));
    assert_eq!(response.wait(), Err(PreviewUnavailable::NotRunning));
    assert_eq!(
        router
            .request_preview(PLUGIN, activity("fatal"))
            .unwrap()
            .try_take(),
        Some(Err(PreviewUnavailable::NotRunning))
    );
    let HostCommand::Alert(fatal) = next(&host) else {
        panic!()
    };
    assert!(text(&fatal.views.expanded.center).contains("C++ 异常"));
    assert!(!text(&fatal.views.expanded.center).contains("private-preview-stack"));
    let info = &host.diagnostics().plugins[0];
    assert!(matches!(&info.health, PluginHealth::Fatal { error }
        if error.contains("C++ 异常") && !error.contains("private-preview-stack")));
    assert!(
        !info
            .recent_log
            .iter()
            .any(|e| e.message.contains("private-preview-stack"))
    );
    host.unload(PLUGIN);
}

#[path = "prefs/forms.rs"]
mod forms;
#[path = "prefs/layout.rs"]
mod layout;
#[path = "prefs/roundtrip.rs"]
mod roundtrip;
