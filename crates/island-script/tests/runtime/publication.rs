use super::support::*;
use island_core::{
    Stage,
    activity::{
        ActivityId, ActivitySnapshot, ActivityViews, AlertEndReason, AlertSnapshot,
        DEFAULT_ALERT_CHANNEL, DEFAULT_ALERT_TTL, HOST_ALERT_CHANNEL, HostCommand, Presentation,
    },
    arbiter::Owner,
    layout::{self, Monospace},
    stage::{Gesture, Input, NavigationKey, StageEvent, TextEdit},
    theme::palette::{Role, SurfaceId},
    view::{Color, ContentTransition, EditorEvent, Rect, TextStyle, View, ViewKind},
};
use island_script::{HostAction, PluginEvent, PluginHost, UnloadResult};
use std::{sync::mpsc, time::Duration};

fn host_actions(host: &PluginHost) -> mpsc::Receiver<HostAction> {
    let (tx, rx) = mpsc::channel();
    assert!(
        host.router()
            .set_host_action_handler(move |action| tx.send(action).unwrap())
    );
    rx
}

fn activity(host: &PluginHost) -> ActivitySnapshot {
    match next(host) {
        HostCommand::Upsert(snapshot) => *snapshot,
        other => panic!("expected Upsert, received {other:?}"),
    }
}

fn alert(host: &PluginHost) -> AlertSnapshot {
    match next(host) {
        HostCommand::Alert(snapshot) => *snapshot,
        other => panic!("expected Alert, received {other:?}"),
    }
}

fn text(view: &Option<View>) -> &str {
    let ViewKind::Text(text) = &view.as_ref().expect("text Slot").kind else {
        panic!("expected text in {view:?}");
    };
    &text.content
}

fn button(owner: Owner, views: &ActivityViews, index: usize) -> StageEvent {
    let layout = layout::expanded(views, views.expanded.size, 1280., &Monospace);
    let b = layout.buttons().nth(index).expect("button in Expanded");
    StageEvent::Click {
        serial: 1,
        owner,
        toggle: None,
        node: b.id.clone(),
        path: b.path.clone(),
    }
}

#[test]
fn open_settings_is_scoped_to_one_control_action_even_after_a_callback_error() {
    let f = Fixture::new();
    f.plugin(
        "guide",
        r#"
        local ui, fail = island.ui, true
        island.on("presentation", function()
            island.open_settings()
            island.activity {id="ack"}
        end)
        island.activity {view=function()
            return {expanded={trailing=ui.button(ui.text("设置"), function()
                if fail then fail=false; error("retry") end
                island.open_settings("other")
                island.open_settings()
                island.activity {id="done"}
            end)}}
        end}
        "#,
    );
    let host = f.start();
    let a = activity(&host);
    let rx = host_actions(&host);
    let click = button(Owner::Activity(a.id.clone()), &a.views, 0);
    assert!(host.route(click.clone()));
    assert!(text(&alert(&host).views.expanded.center).contains("retry"));
    assert!(host.send("guide", PluginEvent::Presentation(a.id.id, None)));
    assert_eq!(activity(&host).id, ActivityId::new("guide", "ack"));
    assert!(rx.try_recv().is_err());
    assert!(host.route(click));
    assert_eq!(activity(&host).id, ActivityId::new("guide", "done"));
    assert!(matches!(rx.try_recv().unwrap(), HostAction::Settings(id) if &*id == "guide"));
    assert!(rx.try_recv().is_err());
}

#[test]
fn activity_shallow_merges_state_and_dispatches_only_to_live_buttons_and_handles() {
    let f = Fixture::new();
    f.plugin("pages", r#"
        local ui = island.ui
        local old, live
        local weak = setmetatable({}, {__mode = "v"})
        local function page(s)
            local advance = ui.button(ui.text("next"), function()
                if s.page == 0 then
                    assert(not pcall(function() old.state = {} end))
                    local observed = old.state
                    observed.keep = "changed outside set"
                    assert(old.state.keep == "kept")
                    old:set {page = 1, nested = {b = 3}}
                else
                    live = island.activity {
                        priority = 101,
                        view = function() return {expanded = {bottom = ui.button(ui.text("finish"), function()
                            -- LuaJIT finalizes discarded View userdata before reclaiming their closures.
                            collectgarbage("collect")
                            collectgarbage("collect")
                            assert(weak[1] == nil, "retired state retained by old handle")
                            live:finish()
                            live:set {}
                            live:finish()
                        end)}} end,
                    }
                    old:set {page = 99}
                    old:finish()
                end
            end, {key = "next"})
            local row
            if s.page == 0 then
                row = ui.hstack {advance, ui.button(ui.text("gone"), function() error("stale button") end, {key = "gone"})}
            else
                assert(s.nested.a == nil and s.nested.b == 3 and s.keep == "kept")
                row = ui.hstack {ui.text("new page"), advance}
            end
            return {expanded = {center = ui.text(tostring(s.page)), bottom = row}}
        end
        do
            local marker = {}
            weak[1] = marker
            old = island.activity {
                priority = -3, state = {page = 0, nested = {a = 1, b = 2}, keep = "kept", marker = marker}, view = page,
            }
        end
        island.on("presentation", function() island.activity {id = "ack"} end)
    "#);
    let host = f.start();
    let first = activity(&host);
    assert_eq!(first.priority, 0);
    let owner = Owner::Activity(first.id.clone());
    let advance = button(owner.clone(), &first.views, 0);
    let gone = button(owner.clone(), &first.views, 1);
    assert!(host.route(advance.clone()));
    let second = activity(&host);
    assert_eq!(text(&second.views.expanded.center), "1");
    // Both events refer to the first layout. The removed Key used to occupy the new button's path.
    host.route(gone);
    assert!(host.route(advance.clone()));
    let replacement = activity(&host);
    assert_eq!(replacement.id, first.id);
    assert_eq!(replacement.priority, 100);
    let finish = button(owner, &replacement.views, 0);
    assert!(host.route(finish.clone()));
    assert_eq!(next(&host), HostCommand::End(first.id.clone()));
    host.route(advance);
    host.route(finish);
    assert!(host.send("pages", PluginEvent::Presentation(first.id.id, None)));
    assert_eq!(activity(&host).id, ActivityId::new("pages", "ack"));
    assert!(host.try_recv().is_none());
}

#[test]
fn activity_active_comes_from_the_view_and_a_bad_update_keeps_the_live_state() {
    let f = Fixture::new();
    f.plugin(
        "task",
        r#"
        local ui, act, changes = island.ui, nil, {true, "false", false}
        local function toggle()
            assert(act.state.busy ~= "false")
            act:set {busy = table.remove(changes, 1)}
        end
        act = island.activity {state = {active = true}, view = function(s)
            return {active = s.busy, expanded = {center = ui.button(ui.text("toggle"), toggle)}}
        end}
        local label = ui.text("shared")
        local shared = {active = "ignored", compact = {leading = label}, expanded = {center = label}}
        island.alert {view = shared}
        island.transient {view = shared}
    "#,
    );
    let host = f.start();
    let first = activity(&host);
    assert!(!first.active);
    assert_eq!(text(&alert(&host).views.expanded.center), "shared");
    assert_eq!(text(&transient(&host).views.expanded.center), "shared");
    let click = button(Owner::Activity(first.id), &first.views, 0);
    assert!(host.route(click.clone()));
    assert!(activity(&host).active);
    assert!(host.route(click.clone()));
    assert!(text(&alert(&host).views.expanded.center).contains("active must be boolean"));
    assert!(host.route(click));
    assert!(!activity(&host).active);
}

#[test]
fn activity_hold_is_a_strict_view_flag_and_bad_updates_are_atomic() {
    let f = Fixture::new();
    f.plugin(
        "hold",
        r#"
        local act
        local function toggle()
            assert(act.state.hold ~= 1)
            if act.state.hold then
                assert(not pcall(act.set, act, {hold=1}))
                act:set{hold=false}
            else
                act:set{hold=true}
            end
        end
        act=island.activity {state={prevent_auto_hide=true},view=function(s)
            return {prevent_auto_hide=s.hold or nil,
                expanded={center=island.ui.button(island.ui.text("toggle"),toggle)}}
        end}
    "#,
    );
    let host = f.start();
    let first = activity(&host);
    assert!(!first.prevent_auto_hide);
    let click = button(Owner::Activity(first.id), &first.views, 0);
    for hold in [true, false, true] {
        assert!(host.route(click.clone()));
        let next = activity(&host);
        assert_eq!(next.prevent_auto_hide, hold);
        assert!(!next.active);
    }
}

#[test]
fn custom_slot_sizes_validate_before_replacing_state_and_actions() {
    use island_core::{activity::ExpandedSize, view::Size};

    let f = Fixture::new();
    f.plugin(
        "sizing",
        r#"
        local ui, p, act = island.ui, require "island.presentation"
        local function view(s)
            return p.activity {
                size=s.size, icon="Download", color=p.color.accent, title="资料",
                bottom=ui.button(ui.text("展开"), function()
                    assert(s.size.w == 520.5)
                    act:set {size={tier="l", h=310}}
                end),
            }
        end
        act = island.activity {state={size={w=520.5}}, view=view}
        for _, bad in ipairs {
            {}, {tier="l"}, {tier="bad", w=420}, {w=0}, {h=-1}, {w=1e-60}, {h=1e60},
            {w=0/0}, {h=math.huge}, {w="240"}, {w=false}, {h="fit"}, {w="50%"},
            {w=420, max_h=300}, {420,300},
        } do
            assert(not pcall(act.set, act, {size=bad}))
            assert(act.state.size.w == 520.5)
        end
        local custom = view {size={tier="xl", w=560, h=320}}
        island.transient {view=custom}
        assert(not pcall(island.alert, {view=view {size={tier="m", w=420}}}))
        "#,
    );
    let host = f.start();
    let first = activity(&host);
    let size = |views: &ActivityViews| {
        layout::expanded(views, views.expanded.size, 1280., &Monospace).size
    };
    assert_eq!(first.views.expanded.size, ExpandedSize::M);
    assert_eq!(size(&first.views), Size::new(520.5, 144.));
    assert_eq!(size(&transient(&host).views), Size::new(560., 320.));
    assert!(host.route(button(Owner::Activity(first.id), &first.views, 0)));
    let second = activity(&host);
    assert_eq!(second.views.expanded.size, ExpandedSize::L);
    assert_eq!(size(&second.views), Size::new(380., 310.));
}

#[test]
fn countdown_rounds_up_only_the_published_seconds_and_keeps_its_numeric_key() {
    let f = Fixture::new();
    f.plugin(
        "countdown",
        r#"
        local p = require "island.presentation"
        for _, bad in ipairs {"1", 0/0, 1/0, -1/0} do
            assert(not pcall(p.countdown, {key="left", remaining=bad}))
        end
        assert(not pcall(p.countdown, {key="", remaining=1}))
        assert(not pcall(p.countdown, {key="left", remaining=1, style="label"}))
        local act = island.activity {
            state = {remaining=90061},
            view = function(s)
                local function time(style)
                    return p.countdown {key="left", remaining=s.remaining, style=style}
                end
                return {compact={trailing=time()}, expanded={center=time("kpi")}}
            end,
        }
        island.on("remaining", function(v) act:set {remaining=tonumber(v)} end)
    "#,
    );
    let host = f.start();
    let readout = |expected: &str| {
        let views = activity(&host).views;
        let time = |style| {
            Some(
                View::text_with(expected, style, None, Some(ContentTransition::Numeric))
                    .key("left"),
            )
        };
        assert_eq!(views.compact_trailing, time(TextStyle::Metric));
        assert_eq!(views.expanded.center, time(TextStyle::Kpi));
    };
    readout("25:01:01");
    for (seconds, expected) in [
        ("1e22", "2777777777777777777:46:40"),
        ("1e19", "2777777777777777:46:40"),
        ("1e18", "277777777777777:46:40"),
        ("9007199254740992", "2501999792983:36:32"),
        ("9007199254740991", "2501999792983:36:31"),
        ("3600", "1:00:00"),
        ("3599.01", "1:00:00"),
        ("3599", "59:59"),
        ("59.5", "1:00"),
        ("0.01", "0:01"),
        ("0", "0:00"),
        ("-2", "0:00"),
    ] {
        assert!(host.send(
            "countdown",
            PluginEvent::Custom {
                name: "remaining".into(),
                payload: Some(seconds.into()),
            }
        ));
        readout(expected);
    }
}

#[test]
fn chip_fits_measured_content_and_keeps_its_label_when_the_icon_appears() {
    let f = Fixture::new();
    f.plugin(
        "chip",
        r#"
        local p = require "island.presentation"
        assert(not pcall(p.chip, {text="就绪"}))
        for _, bad in ipairs {" ", "\u{3000}", " \u{a0}\u{3000}", "\0", "X\0Y", "两\n行",
                "X\u{85}Y", "X\u{2028}Y", "X\u{2029}Y"} do
            assert(not pcall(p.chip, {key="phase", text=bad}))
        end
        assert(p.chip {key="phase", text="已\u{3000}同步"})
        local act = island.activity {
            state = {text="等"},
            view = function(s)
                local chip = p.chip {key="phase", text=s.text, icon=s.icon, color=p.color.positive}
                return {compact={trailing=chip}, expanded={trailing=chip}}
            end,
        }
        island.on("status", function(v) act:set {text=v, icon="Check"} end)
    "#,
    );
    let host = f.start();
    let readout = |expected: &str| {
        let v = activity(&host).views;
        let expanded = layout::expanded(&v, v.expanded.size, 1280., &Monospace);
        let compact =
            |anchor| layout::compact(&v, 1280., layout::CompactKind::Single, anchor, &Monospace);
        assert!(!compact(Some(&expanded)).has_elements());
        assert!(expanded.buttons().next().is_none());
        let [base, label, icons @ ..] = expanded.primitives.as_slice() else {
            panic!("missing chip")
        };
        assert_eq!(base.rect.height, 20.);
        assert_eq!(base.radius, 10.);
        assert_eq!(base.rect.right() - label.rect.right(), 8.);
        let layout::Paint::Text(run) = &label.paint else {
            panic!("missing label")
        };
        assert_eq!(&*run.text.content, expected);
        assert_eq!(run.text.transition, Some(ContentTransition::Fade));
        assert!(matches!(base.paint, layout::Paint::Surface(c) if c.surface == SurfaceId::Neutral));
        assert_eq!(
            run.text.color,
            Some(Color {
                surface: SurfaceId::Neutral,
                ..Color::SEMANTIC_POSITIVE
            })
        );
        assert_eq!(compact(None).primitives[1].id, label.id);
        if let [icon] = icons {
            assert_eq!(icon.rect.width, 12.);
            assert_eq!(label.rect.x - icon.rect.right(), 6.);
        }
        (label.id.clone(), base.rect.width)
    };
    let (id, width) = readout("等");
    assert_eq!(width, 27.);
    for text in ["已同步", "已同步到所有设备"] {
        assert!(host.send(
            "chip",
            PluginEvent::Custom {
                name: "status".into(),
                payload: Some(text.into()),
            }
        ));
        let (updated, width) = readout(text);
        assert_eq!(updated, id);
        assert!((67.0..=88.).contains(&width));
    }
}

#[test]
fn capsule_background_publishes_with_activities_alerts_and_transients() {
    let f = Fixture::new();
    f.plugin(
        "sky",
        r#"
        local ui = island.ui
        local sky = ui.canvas(1, 1, function(g) g:rect(0, 0, 1, 1) end, {key="sky"})
        local view = {compact={leading=ui.text("compact")}, background=sky,
                      expanded={center=ui.text("expanded")}}
        island.activity {id="a", view=function() return view end}
        island.alert {id="b", view=view}
        island.transient {view=view}
        for _, bad in ipairs {
            ui.text("x"), ui.canvas(1, 1, function() end),
            ui.canvas(1, 1, function(g) g:rect(0, 0, 1, 1) end, {on_hover=function() end}),
        } do
            local invalid = {compact={leading=ui.text("compact")}, background=bad,
                             expanded={center=ui.text("expanded")}}
            assert(not pcall(island.activity, {view=function() return invalid end}))
            assert(not pcall(island.alert, {view=invalid}))
            assert(not pcall(island.transient, {view=invalid}))
        end
    "#,
    );
    let host = f.start();
    for views in [
        &activity(&host).views,
        &alert(&host).views,
        &transient(&host).views,
    ] {
        assert!(matches!(
            views.background.as_ref().map(|v| &v.kind),
            Some(ViewKind::Canvas(c)) if c.width == 1. && c.height == 1.
        ));
    }
    assert!(host.try_recv().is_none());
}

#[test]
fn alert_view_tables_publish_and_update_in_place_and_replacement_retires_old_handle() {
    let f = Fixture::new();
    f.plugin("messages", r##"
        local ui = island.ui
        local old, current
        assert(not pcall(island.alert, {}))
        assert(not pcall(island.alert, {view = {expanded = {center = ui.text("partial")}}}))
        assert(not pcall(island.alert, {view = {
            compact = {leading = ui.hstack {ui.spacer(), ui.vstack {}}},
            expanded = {center = ui.text("expanded")},
        }}))
        local function show(label, click)
            local title = ui.text(label)
            return {compact = {leading = title}, expanded = {center = title, bottom = ui.button(ui.text("ok"), click, {key = "action"})}}
        end
        local function ended() error("dismiss or stale handle triggered on_end") end
        old = island.alert {
            id = "shared", duration = 2.5, ttl = 9.25, accent = "#FF9F0A", on_end = ended,
            view = show("first", function()
                assert(not pcall(function() old:update {ttl = 1, accent = ui.text("bad")} end))
                assert(not pcall(function() old:update {ttl = 1, view = {expanded = {center = false}}} end))
                assert(not pcall(function() old:update {view = {compact = {leading = ui.text("only")}}} end))
                assert(not pcall(function() old:update {ttl = 1, view = {
                    compact = {leading = ui.text("peek")}, expanded = {center = ui.zstack {ui.spacer()}},
                }} end))
                old:update {view = show("patched", function()
                    current = island.alert {
                        id = "shared", on_end = ended, view = show("replacement", function()
                            current:dismiss()
                            current:update {}
                            current:dismiss()
                        end),
                    }
                    old:update {ttl = 30}
                    old:dismiss()
                end)}
            end),
        }
        island.on("presentation", function() island.activity {id = "ack"} end)
    "##);
    let host = f.start();
    let first = alert(&host);
    assert_eq!(first.id, ActivityId::new("messages", "shared"));
    let click = button(Owner::Alert(first.id.clone()), &first.views, 0);
    assert_eq!(text(&first.views.expanded.center), "first");
    assert!(host.route(click.clone()));
    let patched = alert(&host);
    assert_eq!(patched.id, first.id);
    assert!(first.revision > 0 && patched.revision > first.revision);
    assert_eq!(text(&patched.views.expanded.center), "patched");
    assert_eq!(patched.duration, Some(Duration::from_millis(2500)));
    assert_eq!(patched.ttl, Duration::from_millis(9250));
    assert_eq!(patched.accent, Some(Color::rgb(0xff9f0a)));
    assert!(host.route(click.clone()));
    let replacement = alert(&host);
    assert_eq!(replacement.id, first.id);
    assert!(replacement.revision > patched.revision);
    assert_eq!(text(&replacement.views.expanded.center), "replacement");
    assert_eq!(
        (&*replacement.channel, replacement.duration, replacement.ttl),
        (DEFAULT_ALERT_CHANNEL, None, DEFAULT_ALERT_TTL)
    );
    assert!(host.route(click.clone()));
    assert_eq!(next(&host), HostCommand::Dismiss(first.id.clone()));
    host.route(click);
    host.route(StageEvent::AlertEnded(
        first.id.clone(),
        replacement.revision,
        AlertEndReason::User,
    ));
    assert!(host.send(
        "messages",
        PluginEvent::Presentation("ack".into(), Some(Presentation::Compact))
    ));
    assert_eq!(activity(&host).id, ActivityId::new("messages", "ack"));
    assert!(host.try_recv().is_none());
}

fn hidden_stage() -> Stage<Monospace> {
    let mut stage = test_stage(true);
    stage.handle(Input::Hidden(true), Duration::ZERO);
    stage
}

fn expanded_stage(command: HostCommand, reduced: bool) -> Stage<Monospace> {
    let mut stage = test_stage(reduced);
    stage.handle(Input::Command(command), Duration::ZERO);
    stage.handle(Input::BeginNavigation, Duration::ZERO);
    stage.handle(Input::Key(NavigationKey::Enter), Duration::ZERO);
    assert!(stage.drain_events().next().is_none());
    stage
}

#[test]
fn direct_transient_validates_before_consuming_the_click_and_routes_its_root() {
    use island_core::activity::{TransientAnchor, TransientStart};
    let f = Fixture::new();
    f.plugin("panel", r#"
        local ui, source, t = island.ui
        local function content(label)
            return {expanded={root=ui.button(ui.text(label), function()
                t:dismiss()
                island.activity {id="clicked"}
            end, {key="go"}), size={w="75%", h=300, max_w=740}}}
        end
        local function open()
            for _,size in ipairs {{w=0}, {w="125%"}, {h=0/0}, {w=1/0}, {min_w=70,max_w=50}} do
                assert(not pcall(island.transient, {initial="expanded", view={expanded={root=ui.text("x"), size=size}}}))
            end
            for _,anchor in ipairs {"unknown", {align_x=-1}, {pivot_y=0/0}, {align_y=0.2,pivot_y=1.1},
                {pivot_x="0"}, {x=1,y=2,w=0,h=6}, {x=2147483647,y=0,w=1,h=1}} do
                assert(not pcall(island.transient, {initial="expanded", anchor=anchor, view=content("bad")}))
            end
            assert(not pcall(island.transient, {initial="expanded", view={expanded={root=ui.text("x"),center=ui.text("y")}}}))
            t = island.transient {initial="expanded",anchor=source, view=content("draft"),
                on_layout=function(s)
                    assert(s.w > 740 and s.h > 300)
                    assert(not pcall(island.transient, {initial="expanded", view=content("late")}))
                    t:update {view=content("ready")}
                end,
                on_expand=function() island.activity {id="expanded"} end}
            t:update {view=content("first")}
            assert(not pcall(island.transient, {initial="expanded",view=content("again")}))
        end
        assert(not pcall(island.transient, {initial="expanded", view=content("background")}))
        source = island.activity {view=function()
            return {compact={leading=ui.text("source")},expanded={center=ui.button(ui.text("open"),open)}}
        end}
    "#);
    let host = f.start();
    let source = activity(&host);
    assert!(host.route(button(Owner::Activity(source.id.clone()), &source.views, 0)));
    let t = transient(&host);
    assert_eq!(t.initial, TransientStart::Expanded(1));
    assert_eq!(t.anchor, TransientAnchor::Activity(source.id.clone()));
    let (mut main, mut child) = (test_stage(false), test_stage(false));
    let mut now = Duration::ZERO;
    main.handle(Input::Command(HostCommand::Upsert(Box::new(source))), now);
    let origin = main.transient_source(&t.anchor).unwrap();
    main.handle(Input::Command(HostCommand::Transient(t)), now);
    assert!(main.sync_transient(&mut child, origin, now));
    for event in main.drain_events() {
        assert!(host.route(event));
    }
    let update = next(&host);
    assert!(matches!(update, HostCommand::UpdateTransient(_)));
    main.handle(Input::Command(update), now);
    assert_eq!(&*activity(&host).id.id, "expanded");
    assert!(main.sync_transient(&mut child, origin, now));
    settle_stage(&mut child, &mut now);
    let card = child.frame().blobs[0].contour.rect();
    assert_eq!((card.width, card.height), (740., 300.));
    child.handle(Input::Down(card.midpoint(), Gesture::Left), now);
    child.handle(Input::Up(card.midpoint()), now);
    assert!(main.sync_transient(&mut child, origin, now));
    assert!(host.route(stage_event(&mut main)));
    assert!(matches!(next(&host), HostCommand::End(_)));
    assert_eq!(&*activity(&host).id.id, "clicked");
}

#[test]
fn transient_single_line_editor_keeps_its_document_and_revokes_late_submits() {
    let f = Fixture::new();
    f.plugin("field", r#"
        local ui, panel = island.ui
        local function render(text)
            local header = {ui.text_editor(text, {
                    key="q", multiline=false, autofocus=true,
                    on_change=function(value) panel:update {view=render(value)} end,
                    on_next=function(value) island.activity {id="next:"..value} end,
                    on_submit=function(value) island.activity {id="submit:"..value} end,
            })}
            if text ~= "" then table.insert(header, 1, ui.symbol("Search")) end
            return {expanded={size={w=600}, root=ui.vstack {
                ui.hstack(header), ui.text("结果", {frame={h=text == "" and 300 or 60}})
            }}}
        end
        island.activity {view=function() return {expanded={center=ui.button(ui.text("打开"),function()
            local a = ui.text_editor("", {key="a", multiline=false, readonly=true})
            local b = ui.text_editor("", {key="b", multiline=false, readonly=true})
            for _,root in ipairs {ui.hstack {a,b}, ui.zstack {a}, ui.pager {a,b},
                ui.button(a, function() end), ui.text_editor("", {key="m", readonly=true}),
                ui.text_editor("", {key="q", multiline=false, on_commit=function() end})} do
                assert(not pcall(island.transient, {initial="expanded", view={expanded={root=root}}}))
            end
            panel = island.transient {initial="expanded", anchor={align_y=0.25, pivot_y=0}, view=render("")}
        end)}} end}
        island.on("check", function() island.activity {id="checked"} end)
    "#);
    let host = f.start();
    let a = activity(&host);
    assert!(host.route(button(Owner::Activity(a.id), &a.views, 0)));
    let t = transient(&host);
    let id = t.id.clone();
    let (mut main, mut child) = (test_stage(false), test_stage(false));
    let now = Duration::ZERO;
    main.handle(Input::Command(HostCommand::Transient(t)), now);
    assert!(main.sync_transient(&mut child, Rect::default(), now));
    child.advance(0., now);
    let (cmd, _) = child.editor_view().unwrap();
    let editor_y = cmd.rect.y;
    let edit = |kind| TextEdit {
        id: id.clone(),
        node: cmd.node.clone(),
        path: cmd.path.clone(),
        text: "记".into(),
        selection: Default::default(),
        kind,
    };
    let change = edit(EditorEvent::Change);
    let submit = edit(EditorEvent::Submit);
    let next_item = edit(EditorEvent::Next);
    child.editor_event(change);
    assert!(main.sync_transient(&mut child, Rect::default(), now));
    for event in main.drain_events() {
        assert!(host.route(event));
    }
    let update = next(&host);
    assert!(matches!(update, HostCommand::UpdateTransient(_)));
    main.handle(Input::Command(update), now);
    assert!(main.sync_transient(&mut child, Rect::default(), now));
    assert_eq!(
        child.editor_view().unwrap().0.path.children.as_ref(),
        &[0, 1]
    );
    // 展开途中就收到首个搜索结果，输入框与上沿都不应随高度移动。
    for i in 1..=90 {
        child.advance(0.016, Duration::from_millis(i * 16));
        let top = child.frame().blobs[0].contour.rect().y;
        assert!((top - 184.).abs() < 0.01, "top={top}");
        let y = child.editor_view().unwrap().0.rect.y;
        assert!((y - editor_y).abs() < 0.01, "editor: {editor_y} -> {y}");
    }
    assert!(host.route(StageEvent::TextEditor(next_item)));
    assert_eq!(activity(&host).id.id.as_ref(), "next:记");
    assert!(host.route(StageEvent::TextEditor(submit.clone())));
    assert_eq!(activity(&host).id.id.as_ref(), "submit:记");
    assert!(host.route(StageEvent::TransientEnded(id)));
    assert!(host.route(StageEvent::TextEditor(submit)));
    send_event(&host, "field", "check");
    assert_eq!(activity(&host).id.id.as_ref(), "checked");
}

#[test]
fn direct_transient_keeps_the_previous_handle_until_the_host_accepts() {
    let f = Fixture::new();
    f.plugin("replace", r#"
        local ui = island.ui
        local old
        local view = {compact={leading=ui.text("A")}, expanded={center=ui.text("A")}}
        old = island.transient {view=view, on_end=function() error("unexpected end") end}
        island.activity {view=function() return {expanded={center=ui.button(ui.text("open"),function()
            island.transient {initial="expanded", anchor="work_area", view={expanded={root=ui.text("B")}},
                on_end=function() old:update {view=view} end}
        end)}} end}
        island.on("check",function()
            old:update {view=view}
            island.activity {id="checked"}
        end)
    "#);
    let host = f.start();
    let old = transient(&host);
    let a = activity(&host);
    let click = button(Owner::Activity(a.id), &a.views, 0);
    assert!(host.route(click.clone()));
    let rejected = transient(&host);
    assert!(host.route(StageEvent::TransientEnded(rejected.id)));
    assert!(matches!(next(&host), HostCommand::UpdateTransient(t) if t.id == old.id));
    assert!(host.route(click));
    let accepted = transient(&host);
    assert!(host.route(StageEvent::TransientReplaced(old.id)));
    assert!(host.route(StageEvent::TransientExpanded(accepted.id)));
    send_event(&host, "replace", "check");
    assert_eq!(&*activity(&host).id.id, "checked");
}

#[test]
fn transient_validates_before_replacement_and_stops_actions_at_end() {
    let f = Fixture::new();
    f.plugin(
        "fly",
        r##"
        local ui, t = island.ui
        local label = ui.text("open", {key="body"})
        local compact = {leading = label}
        local function draw(g) g:rect(0, 0, 8, 8) end
        local sky = ui.canvas(8, 8, draw, {key="same", scroll={axis="x",period_ms=2000}})
        for _, bg in ipairs {
            label, ui.button(label, function() end), ui.canvas(0, 1, draw),
            ui.canvas(8, 8, function() end), ui.canvas(8, 8, draw, {padding=2}),
            ui.zstack{}, ui.zstack{sky, label}, ui.zstack{ui.zstack{sky}},
            ui.zstack{sky, spacing=2}, ui.zstack{sky, frame={w=20}},
        } do
            local view = {compact=compact, expanded={center=label, background=bg}}
            assert(not pcall(island.transient, {view=view}))
        end
        local function ready()
            local opts = {key="body", style="subtitle", color="#11223380", padding=2}
            local body = ui.scroll_text(("中ABC👩‍💻\r\n\n"):rep(300), opts)
            opts.key, opts.style = "same", "title"
            t:update {view = {compact = compact, expanded = {
                center = ui.button(ui.text("done"), function() island.activity {id = "clicked"} end, {key="same"}),
                size = "xl", bottom = body, background = ui.zstack{sky, ui.canvas(4, 6, draw, {opacity=.5})}
            }}}
        end
        -- 每次读取都会消费值，判型和解析必须使用同一份快照。
        local function once(fields)
            return setmetatable({}, {__index = function(_, key)
                local value = fields[key]
                fields[key] = nil
                return value
            end})
        end
        t = island.transient {
            anchor = once {align_y = 0.75},
            view = once {compact = compact, expanded = {size = "xl", header_height = 0, bottom = ui.pager {label, ui.text("more")}}},
            accent = ui.color.warning,
            on_expand = function()
                ready()
                assert(not pcall(function() t:update {view = {compact = compact}} end))
                local empty = ui.scroll_text("", {key="body"})
                assert(not pcall(t.update, t, {view={compact=compact, expanded={background=sky, bottom=empty}}}))
            end,
            on_end = function()
                t:dismiss()
                ready()
                island.activity {id = "ended"}
            end,
        }
        assert(not pcall(island.activity, {id = "\0island/transient/1"}))
        for _, v in ipairs {
            {compact = compact},
            {compact = {leading = ui.spacer()}, expanded = {center = label}},
            {compact = {leading = ui.button(label, ready)}, expanded = {center = label}},
            {compact = {leading = ui.button(label, ready)}, expanded = {root = label}},
            {expanded = {root = label}},
            {compact = compact, expanded = {size = "s", bottom = label}},
            {compact = compact, expanded = {root = label, header_height = 20}},
            {compact = compact, expanded = {size = "s", header_height = 20, center = label}},
            {compact = compact, expanded = {header_height = 0, center = label}},
        } do assert(not pcall(island.transient, {view = v})) end
        island.on("late", function() ready(); island.activity {id = "ack"} end)
    "##,
    );
    let host = f.start();
    let first = transient(&host);
    assert_eq!(first.channel.as_ref(), "default");
    assert_eq!(
        first.anchor,
        island_core::activity::TransientAnchor::work_area(0.5, 0.75)
    );
    assert_eq!(first.accent, Some(Color::semantic(Role::Warning)));
    assert_eq!(first.views.expanded.header_height, Some(0.));
    let expanded = StageEvent::TransientExpanded(first.id.clone());
    assert!(host.route(expanded.clone()));
    let HostCommand::UpdateTransient(updated) = next(&host) else {
        panic!("expected an in-place update")
    };
    assert_eq!(updated.id, first.id);
    assert_eq!(updated.accent, first.accent);
    let view = &updated.views.expanded;
    assert!(
        matches!(&view.background.as_ref().unwrap().kind, ViewKind::ZStack(s) if s.children.len() == 2)
    );
    let body = view.bottom.as_ref().unwrap();
    assert_eq!(body.common.padding.left, 2.);
    assert!(matches!(&body.kind,
        ViewKind::ScrollText { content, style: TextStyle::Subtitle, color: Some(c), generation }
        if *generation != 0 && *c == Color::rgba(0x11223380)
            && content.as_ref() == "中ABC👩‍💻\r\n\n".repeat(300)));
    let click = button(Owner::Activity(first.id.clone()), &updated.views, 0);
    assert!(host.route(expanded));
    assert!(host.route(click.clone()));
    assert_eq!(&*activity(&host).id.id, "clicked");
    let ended = StageEvent::TransientEnded(first.id);
    assert!(host.route(ended.clone()));
    assert_eq!(&*activity(&host).id.id, "ended");
    assert!(host.route(click));
    assert!(host.route(ended));
    send_event(&host, "fly", "late");
    assert_eq!(&*activity(&host).id.id, "ack");
    assert!(host.try_recv().is_none());
}

#[test]
fn transient_end_revokes_queued_actions_and_async_results_before_the_vm_resumes() {
    let f = Fixture::new();
    let entered = Gate::new();
    let resume = Gate::new();
    f.plugin(
        "fly",
        &r#"
        local ui, ffi = island.ui, require "ffi"
        ffi.cdef [[int SetEvent(void*); unsigned long WaitForSingleObject(void*, unsigned long);]]
        local live = true
        local action = ui.button(ui.text("action"), function() error("stale action") end)
        island.transient {
            view = {compact = {leading = ui.text("open")}, expanded = {center = action}},
            on_expand = function()
                assert(ffi.C.SetEvent(ffi.cast("void*", ENTERED)) ~= 0)
                assert(ffi.C.WaitForSingleObject(ffi.cast("void*", RESUME), 5000) == 0)
            end,
            on_end = function() live = false end,
        }
        island.on("ready", function() island.activity {id = live and "stale" or "discarded"} end)
    "#
        .replace("ENTERED", &entered.raw().to_string())
        .replace("RESUME", &resume.raw().to_string()),
    );
    let host = f.start();
    let first = transient(&host);
    assert!(host.route(StageEvent::TransientExpanded(first.id.clone())));
    entered.wait();
    assert!(host.route(button(Owner::Activity(first.id.clone()), &first.views, 0)));
    send_event(&host, "fly", "ready");
    assert!(host.route(StageEvent::TransientEnded(first.id)));
    resume.open();
    assert_eq!(&*activity(&host).id.id, "discarded");
}

#[test]
fn transient_replacement_dismiss_and_reload_revoke_old_callbacks() {
    let f = Fixture::new();
    f.plugin(
        "fly",
        r#"
        local label = island.ui.text("open")
        local view = {compact = {leading = label}, expanded = {center = label}}
        local old, t
        local function publish()
            old = t
            t = island.transient {
                view = view, on_expand = function() island.activity {id = "live"} end,
                on_end = function() error("stale end") end,
            }
        end
        publish()
        island.on("replace", publish)
        island.on("dismiss", function()
            old:update {view = view}; old:dismiss()
            t:dismiss(); t:update {view = view}
        end)
    "#,
    );
    let mut host = f.start();
    let first = transient(&host).id;
    send_event(&host, "fly", "replace");
    let second = transient(&host).id;
    assert!(host.route(StageEvent::TransientReplaced(first.clone())));
    assert_ne!(first, second);
    assert!(host.route(StageEvent::TransientExpanded(first.clone())));
    assert!(host.route(StageEvent::TransientEnded(first)));
    send_event(&host, "fly", "dismiss");
    assert_eq!(next(&host), HostCommand::End(second.clone()));
    assert!(host.route(StageEvent::TransientEnded(second)));
    send_event(&host, "fly", "replace");
    let third = transient(&host).id;
    let spec = host.plugins()[0].clone();
    // SAFETY: The same trusted fixture is loaded in both generations.
    assert_eq!(
        unsafe { host.reload(spec, None) }.unwrap(),
        UnloadResult::Exited
    );
    assert_eq!(next(&host), HostCommand::End(third.clone()));
    let current = transient(&host).id;
    assert_ne!(third, current);
    assert!(host.route(StageEvent::TransientEnded(third)));
    assert!(host.route(StageEvent::TransientExpanded(current.clone())));
    assert_eq!(activity(&host).id, ActivityId::new("fly", "live"));
    assert_eq!(host.unload("fly"), UnloadResult::Exited);
    assert!(host.drain().contains(&HostCommand::End(current)));
}

#[test]
fn transient_channel_off_cleans_up_before_a_failing_end_callback() {
    let f = Fixture::new();
    f.plugin_with_header(
        "fly",
        "==Channels==\nmanual={kind='activity',resident='on_demand'}\n==/Channels==\n",
        r#"
        local label = island.ui.text("open")
        local view = {compact = {leading = label}, expanded = {center = label}}
        local t
        t = island.transient {channel = "manual", view = view, on_end = function()
            t:update {view = view}
            error("failed on_end")
        end}
        island.on("retry", function() island.transient {view = view} end)
    "#,
    );
    std::fs::write(
        f.dir.join("config.toml"),
        "[plugins.fly.channels.manual]\nresident='off'",
    )
    .unwrap();
    let host = f.start();
    let first = transient(&host);
    assert_eq!(&*first.channel, "manual");
    let id = first.id.clone();
    let mut stage = hidden_stage();
    stage.handle(Input::Hidden(false), Duration::ZERO);
    stage.handle(
        Input::Configure("fly".into(), host.plugins()[0].policy.clone()),
        Duration::ZERO,
    );
    stage.handle(
        Input::Command(HostCommand::Transient(first)),
        Duration::ZERO,
    );
    assert_eq!(
        stage.drain_events().collect::<Vec<_>>(),
        [StageEvent::TransientEnded(id.clone())]
    );
    assert!(host.route(StageEvent::TransientEnded(id.clone())));
    assert!(text(&alert(&host).views.expanded.center).contains("failed on_end"));
    send_event(&host, "fly", "retry");
    assert_ne!(transient(&host).id, id);
}

#[test]
fn a_stalled_plugin_releases_every_suppressed_alert_beyond_inbox_capacity() {
    let f = Fixture::new();
    let resume = Gate::new();
    f.plugin(
        "burst",
        &r#"
        local ui, ffi = island.ui, require "ffi"
        ffi.cdef [[unsigned long WaitForSingleObject(void*, unsigned long);]]
        local handles, weak = {}, setmetatable({}, {__mode = "v"})
        local count, last = 0, 0
        for i = 1, 300 do
            local function ended(reason)
                assert(reason == "suppressed" and i > last)
                count, last = count + 1, i
                if i == 300 then island.activity {id = tostring(count)} end
            end
            local label = ui.text(tostring(i))
            local view = {compact = {leading = label}, expanded = {bottom = ui.button(label, ended)}}
            weak[i], weak[-i] = view, ended
            handles[i] = island.alert {id = tostring(i), view = view, on_end = ended}
        end
        island.on("probe", function()
            for _, handle in ipairs(handles) do handle:update {} end
            collectgarbage("collect")
            collectgarbage("collect")
            island.activity {id = next(weak) and "retained" or "released"}
        end)
        assert(ffi.C.WaitForSingleObject(ffi.cast("void*", GATE), 5000) == 0)
    "#
        .replace("GATE", &resume.raw().to_string()),
    );
    let host = f.start();
    let mut stage = hidden_stage();
    for _ in 0..300 {
        stage.handle(Input::Command(next(&host)), Duration::ZERO);
    }
    // 所有结局都在插件回到消息泵前送达；只靠收件箱唤醒跨批次消费。
    for event in stage.drain_events() {
        assert!(host.route(event));
    }
    resume.open();
    let count = activity(&host).id;
    send_event(&host, "burst", "probe");
    let mut revived = 0;
    let refs = loop {
        match next(&host) {
            HostCommand::Alert(a) if &*a.id.plugin == "burst" => revived += 1,
            HostCommand::Upsert(a) => break a.id,
            other => panic!("unexpected probe output {other:?}"),
        }
    };
    assert_eq!((&*count.id, revived, &*refs.id), ("300", 0, "released"));
}

#[test]
fn named_alert_survives_an_end_already_in_the_inbox() {
    let f = Fixture::new();
    let resume = Gate::new();
    f.plugin(
        "messages",
        &r#"
        local ui, ffi = island.ui, require "ffi"
        ffi.cdef [[unsigned long WaitForSingleObject(void*, unsigned long);]]
        local current
        local function publish()
            current = island.alert {
                id = "low", duration = 1,
                view = {compact = {leading = ui.text("OK")}, expanded = {bottom = ui.button(ui.text("OK"), function()
                    island.activity {id = "clicked"}
                end)}},
                on_end = function(reason) island.activity {id = reason} end,
            }
        end
        island.on("publish", publish)
        island.on("refresh", function() current:update {} end)
        island.on("dismiss", function() current:dismiss() end)
        local label = ui.text("low")
        island.alert {id = "low", view = {compact = {leading = label}, expanded = {center = label}},
            on_end = function() error("stale callback") end}
        assert(ffi.C.WaitForSingleObject(ffi.cast("void*", GATE), 5000) == 0)
        publish()
    "#
        .replace("GATE", &resume.raw().to_string()),
    );
    let host = f.start();
    let mut stage = hidden_stage();
    let now = Duration::ZERO;
    let first = alert(&host);
    let id = first.id.clone();
    let revision = first.revision;
    stage.handle(Input::Command(HostCommand::Alert(Box::new(first))), now);
    let stale = stage_event(&mut stage);
    assert_eq!(
        stale,
        StageEvent::AlertEnded(id.clone(), revision, AlertEndReason::Suppressed)
    );
    assert!(host.route(stale));
    // Lua republishes the id before its top-level script returns to the pump.
    resume.open();
    let second = alert(&host);
    let click = button(Owner::Alert(id.clone()), &second.views, 0);
    stage.handle(Input::Hidden(false), now);
    stage.handle(Input::Command(HostCommand::Alert(Box::new(second))), now);
    assert!(host.route(click));
    assert_eq!(activity(&host).id, ActivityId::new("messages", "clicked"));

    send_event(&host, "messages", "refresh");
    let updated = alert(&host);
    let revision = updated.revision;
    stage.handle(Input::Command(HostCommand::Alert(Box::new(updated))), now);
    stage.advance(1., Duration::from_secs(1));
    let timeout = stage_event(&mut stage);
    assert_eq!(
        timeout,
        StageEvent::AlertEnded(id.clone(), revision, AlertEndReason::Timeout)
    );
    assert!(host.route(timeout.clone()));
    assert_eq!(activity(&host).id, ActivityId::new("messages", "timeout"));

    send_event(&host, "messages", "publish");
    assert_eq!(alert(&host).id, id);
    assert!(host.route(timeout));
    send_event(&host, "messages", "dismiss");
    assert_eq!(next(&host), HostCommand::Dismiss(id));
    assert!(host.try_recv().is_none());
}

#[test]
fn delayed_end_from_a_retired_vm_keeps_the_successors_published_alert() {
    let f = Fixture::new();
    f.plugin("messages", "local v = island.ui.text('low'); island.alert {id = 'low', view = {compact={leading=v}, expanded={center=v}}}");
    let mut host = f.start();
    let first = alert(&host);
    let spec = host.plugins()[0].clone();
    // SAFETY: Reload uses the same trusted fixture as the first VM.
    let previous = unsafe { host.reload(spec, None) }.unwrap();
    assert_eq!(previous, UnloadResult::Exited);
    assert_eq!(next(&host), HostCommand::Dismiss(first.id.clone()));
    let second = alert(&host);
    assert_eq!(second.id, first.id);
    assert!(second.revision > first.revision);
    assert!(host.route(StageEvent::AlertEnded(
        first.id,
        first.revision,
        AlertEndReason::Timeout
    )));
    assert_eq!(host.unload("messages"), UnloadResult::Exited);
    assert_eq!(host.drain(), [HostCommand::Dismiss(second.id)]);
}

#[test]
fn publication_and_badge_keep_color_references_and_plain_button_callbacks() {
    let f = Fixture::new();
    f.plugin("colors", r##"
        local ui, p = island.ui, require "island.presentation"
        local C = ui.color
        assert(p.color.accent .. "80" == "#0A84FF80")
        local accent = C.adaptive("#12345680")
        assert(not pcall(island.activity, {accent=ui.text("bad")}))
        island.activity {accent=accent, view=function()
            return p.activity {size="m", icon="Info", color=accent, title="状态",
                trailing=p.badge("Check", p.color.positive),
                bottom=ui.button(ui.text("操作"), function()
                    island.alert {accent=C.destructive, view=p.alert {
                        size="s", icon="Error", color=C.destructive, background=C.divider, title="失败",
                    }}
                end, {style="plain"}),
            }
        end}
    "##);
    let host = f.start();
    let a = activity(&host);
    let accent = Color {
        role: Role::Adaptive,
        ..Color::rgba(0x12345680)
    };
    assert_eq!(a.accent, Some(accent));
    assert!(
        matches!(&a.views.expanded.leading.as_ref().unwrap().kind, ViewKind::Symbol(s)
        if s.color == Some(accent) && s.badge == Some(Color {a: 26, ..accent}))
    );
    assert!(
        matches!(&a.views.expanded.trailing.as_ref().unwrap().kind, ViewKind::Symbol(s)
        if s.badge == Some(Color::rgba(0x30d15833)))
    );
    assert!(host.route(button(Owner::Activity(a.id), &a.views, 0)));
    let alert = alert(&host);
    assert_eq!(alert.accent, Some(Color::semantic(Role::Destructive)));
    assert!(
        matches!(&alert.views.expanded.leading.unwrap().kind, ViewKind::Symbol(s)
        if s.badge == Some(Color::semantic(Role::Divider)))
    );
}

#[test]
fn feedback_alert_only_keeps_the_action_for_the_current_result() {
    let f = Fixture::new();
    f.plugin(
        "feedback",
        r#"
        local p = require "island.presentation"
        assert(not pcall(p.feedback, {kind = "ok", title = "导出"}))
        local action = {key = "save", label = "保存", on_click = function() end}
        for _, text in ipairs {"", " ", "\u{a0}", "\u{3000}", "\0", "a\nb", "a\u{2028}b"} do
          assert(not pcall(p.feedback, {kind = "success", title = text}))
          action.label = text
          assert(not pcall(p.feedback, {kind = "info", title = "导出", action = action}))
        end
        action.label = "保存"
        for _, key in ipairs {"icon", "title", "sub"} do
          action.key = key
          assert(not pcall(p.feedback, {kind = "info", title = "导出", action = action}))
        end
        local a
        local retry = {key = "retry", label = "重试", on_click = function()
          a:update {view = p.feedback {kind = "success", title = "已导出"}}
        end}
        a = island.alert {view = p.feedback {
          kind = "error", title = "导出失败", subtitle = "空间不足", action = retry,
        }}
        island.on("presentation", function() island.activity {id = "ack"} end)
        "#,
    );
    let host = f.start();
    let failed = alert(&host);
    let retry = button(Owner::Alert(failed.id.clone()), &failed.views, 0);
    assert!(host.route(retry.clone()));
    let saved = alert(&host);
    assert_eq!(saved.id, failed.id);
    assert_eq!(text(&saved.views.expanded.center), "已导出");
    assert!(saved.views.expanded.bottom.is_none());
    for (view, color) in [
        (&failed.views, Color::semantic(Role::Destructive)),
        (&saved.views, Color::semantic(Role::Positive)),
    ] {
        let icon = view.expanded.leading.as_ref().unwrap();
        assert!(matches!(&icon.kind, ViewKind::Symbol(s) if s.color == Some(color)));
    }
    host.route(retry);
    assert!(host.send("feedback", PluginEvent::Presentation("ready".into(), None)));
    assert_eq!(activity(&host).id, ActivityId::new("feedback", "ack"));
}

#[test]
fn each_alert_reports_its_end_reason_once_to_the_latest_callback() {
    let f = Fixture::new();
    f.plugin(
        "reasons",
        r#"
        for i = 1, 6 do
            local label = island.ui.text(tostring(i))
            local a = island.alert {
                view = {compact = {leading = label}, expanded = {center = label}},
                on_click = function() island.activity {id = "clicked"} end,
                duration = -1, ttl = -2, on_end = function() error("replaced callback") end,
            }
            a:update {on_end = function(reason)
                a:dismiss()
                a:update {}
                island.activity {id = reason}
            end}
        end
        island.activity {id = "ready"}
        island.on("presentation", function() island.activity {id = "ack"} end)
    "#,
    );
    let host = f.start();
    // A consumer may see both snapshots for an id before the mailbox can coalesce them.
    let mut published = std::collections::BTreeMap::new();
    loop {
        match next(&host) {
            HostCommand::Alert(a) => {
                assert_eq!((a.duration, a.ttl), (Some(Duration::ZERO), Duration::ZERO));
                published.insert(a.id, a.revision);
            }
            HostCommand::Upsert(a) if &*a.id.id == "ready" => break,
            other => panic!("unexpected startup command {other:?}"),
        }
    }
    assert_eq!(published.len(), 6, "anonymous Alert ids must be distinct");
    let reasons = [
        (AlertEndReason::Timeout, "timeout"),
        (AlertEndReason::User, "user"),
        (AlertEndReason::Preempted, "preempted"),
        (AlertEndReason::Suppressed, "suppressed"),
        (AlertEndReason::Expired, "expired"),
        (AlertEndReason::Activated(1), "user"),
    ];
    for ((id, revision), (reason, expected)) in published.into_iter().zip(reasons) {
        let ended = StageEvent::AlertEnded(id, revision, reason);
        assert!(host.route(ended.clone()));
        if matches!(reason, AlertEndReason::Activated(_)) {
            assert_eq!(activity(&host).id, ActivityId::new("reasons", "clicked"));
        }
        assert_eq!(activity(&host).id, ActivityId::new("reasons", expected));
        host.route(ended);
    }
    assert!(host.send("reasons", PluginEvent::Presentation("ready".into(), None)));
    assert_eq!(activity(&host).id, ActivityId::new("reasons", "ack"));
    assert!(host.try_recv().is_none());
}

#[test]
fn presentation_readouts_migrate_without_leaving_controls_or_duplicate_text() {
    use island_core::{
        layout::{CompactKind, NodeId, Paint},
        view::ContentTransition::{Fade, Numeric},
    };

    let f = Fixture::new();
    f.plugin(
        "readouts",
        r#"
        local p = require "island.presentation"
        assert(not pcall(p.status, {key = "", icon = "Wifi", label = "在线"}))
        for _, blank in ipairs({" ", "\u{3000}", "\u{a0} \t"}) do
          assert(not pcall(p.status, {key = "net", icon = "Wifi", label = blank}))
        end
        for _, value in ipairs({1/0, "\n42", "4\t2", require("ffi").new("float", 1.2)}) do
          assert(not pcall(p.metric, {key = "rate", value = value, unit = "MB/s"}))
        end
        assert(not pcall(p.metric, {key = "rate", value = 1, unit = ""}))
        assert(not pcall(p.metric, {key = "rate", value = 1, unit = "MB/s", style = "title"}))
        for _, value in ipairs({-0.1, 1.1, 0/0}) do
          assert(not pcall(p.progress_row, {key = "sync", value = value}))
        end
        island.activity { view = function()
          local net = p.status {key = "net", icon = "Wifi", label = "在线"}
          local rate = p.metric {key = "rate", value = "9.0", unit = "MB"}
          return {
            compact = {leading = net, trailing = rate},
            expanded = {center = net, trailing = rate, bottom = p.progress_row {key = "sync", value = 0.999}},
          }
        end }
    "#,
    );
    let views = activity(&f.start()).views;
    let expanded = layout::expanded(&views, views.expanded.size, 1280., &Monospace);
    let compact = |anchor| layout::compact(&views, 320., CompactKind::Single, anchor, &Monospace);
    assert!(compact(None).has_elements());
    assert!(!compact(Some(&expanded)).has_elements());
    let items = expanded.primitives.as_slice();
    assert!(items.iter().all(|p| matches!(p.id, NodeId::Stable(_))));
    let [icon, status, value, unit, bar, percent] = items else {
        panic!("incomplete readouts: {items:?}");
    };
    assert!(matches!(icon.paint, Paint::Symbol(_)));
    assert!(matches!(bar.paint, Paint::Progress(p) if p.value == 0.999));
    for (item, label, transition) in [
        (status, "在线", Fade),
        (value, "9.0", Numeric),
        (unit, "MB", Fade),
        (percent, "99%", Numeric),
    ] {
        let Paint::Text(run) = &item.paint else {
            panic!("missing {label}");
        };
        assert_eq!(&*run.text.content, label);
        assert_eq!(run.text.transition, Some(transition));
    }
}

#[test]
fn progress_rows_round_half_up_without_shortening_the_track_on_completion() {
    let f = Fixture::new();
    f.plugin(
        "percent",
        r#"
        local p = require "island.presentation"
        for i, v in ipairs {-0.0, 0.14499, 0.145, 0.285, 0.565, 0.575, 0.999, 1} do
          island.activity {id = tostring(i), view = function()
            return {expanded = {bottom = p.progress_row {key = "sync", value = v}}}
          end}
        end
        "#,
    );
    let host = f.start();
    let mut track = None;
    for expected in ["0%", "14%", "15%", "29%", "57%", "58%", "99%", "100%"] {
        let a = activity(&host);
        let l = layout::expanded(&a.views, a.views.expanded.size, 1280., &Monospace);
        let [bar, label] = l.primitives.as_slice() else {
            panic!("expected a progress bar and percentage");
        };
        assert_eq!(*track.get_or_insert(bar.rect), bar.rect);
        assert!(matches!(&label.paint, layout::Paint::Text(t) if &*t.text.content == expected));
    }
}

#[test]
fn toggle_requests_use_the_latest_callback_and_drop_stale_or_mismatched_actions() {
    let f = Fixture::new();
    f.plugin(
        "focus",
        r##"
        local ui, act, retry = island.ui
        local opts = { key = "remind", color = "#30D158" }
        act = island.activity {
            state = {enabled = false},
            view = function(s)
                local action
                if s.button then
                    action = ui.button(ui.text("next"), function(...)
                        assert(select("#", ...) == 0)
                        act:set {button = false, slider = true}
                    end, opts)
                elseif s.slider then
                    action = ui.slider(0, function(value)
                        assert(value == 0.5)
                        act:finish()
                    end, opts)
                else
                    action = ui.toggle(s.enabled, function(next)
                        assert(s.ready and next == not s.enabled, "wrong toggle request")
                        if not retry then retry = true; error("toggle failed") end
                        act:set {enabled = next, button = not next}
                    end, opts)
                end
                if s.mode == "small" then return {expanded = {size = "s", bottom = action}} end
                if s.mode == "gap" then
                    action = ui.hstack{frame={w=8}, spacing=8, ui.symbol("Bell"), action}
                end
                return {expanded = {trailing = action}}
            end,
        }
        island.on("small", function() act:set {mode = "small"} end)
        island.on("gap", function() act:set {mode = "gap"} end)
        island.on("presentation", function() act:set {mode = "visible", ready = true} end)
    "##,
    );
    let mut host = f.start();
    let target = |a: &ActivitySnapshot| {
        layout::expanded(&a.views, a.views.expanded.size, 1280., &Monospace)
            .primitives
            .remove(0)
    };
    let first = activity(&host);
    let owner = Owner::Activity(first.id.clone());
    let click = |p: &layout::Primitive, toggle| StageEvent::Click {
        serial: 1,
        owner: owner.clone(),
        node: p.id.clone(),
        path: p.path.clone(),
        toggle,
    };
    let stale = click(&target(&first), Some(true));
    let spec = host.plugins()[0].clone();
    // SAFETY: 重载的仍是同一份受信任的临时插件。
    assert_eq!(
        unsafe { host.reload(spec, None) }.unwrap(),
        UnloadResult::Exited
    );
    let initial = target(&activity(&host));
    let enable = click(&initial, Some(true));
    let slider = StageEvent::SliderCommit {
        serial: 1,
        owner: owner.clone(),
        node: initial.id.clone(),
        path: initial.path.clone(),
        value: 0.5,
    };
    assert!(host.route(stale));
    assert!(host.route(click(&initial, None)));
    assert!(host.route(slider.clone()));
    // 重放原先 trailing 的点击。若不可见的同 Key 接管了它，回调会在 ready 前报错。
    for mode in ["small", "gap"] {
        send_event(&host, "focus", mode);
        let current = activity(&host);
        assert!(
            layout::expanded(
                &current.views,
                current.views.expanded.size,
                1280.,
                &Monospace
            )
            .primitives
            .is_empty()
        );
        assert!(host.route(enable.clone()));
    }
    assert!(host.send(
        "focus",
        PluginEvent::Presentation("main".into(), Some(Presentation::Expanded))
    ));
    activity(&host);
    assert!(host.route(enable.clone()));
    assert!(text(&alert(&host).views.expanded.center).contains("toggle failed"));
    assert!(host.route(enable.clone()));
    let enabled = activity(&host);
    assert!(matches!(
        &enabled.views.expanded.trailing.as_ref().unwrap().kind,
        ViewKind::Toggle {
            value: true,
            color: Some(Color::SEMANTIC_POSITIVE),
            ..
        }
    ));
    assert!(host.route(enable.clone()));
    assert!(host.route(click(&target(&enabled), Some(false))));
    let changed = activity(&host);
    assert!(host.route(enable.clone()));
    assert!(host.route(button(Owner::Activity(changed.id), &changed.views, 0)));
    let changed = activity(&host);
    assert!(host.route(enable));
    assert!(host.route(slider));
    assert_eq!(next(&host), HostCommand::End(changed.id));
}

#[test]
fn alert_bottom_toggle_and_slider_follow_the_effective_channel_on_delivery() {
    let f = Fixture::new();
    f.plugin_with_header(
        "notice",
        "==Channels==\nurgent={kind='alert',level='prominent'}\nnormal={kind='alert'}\nforced={kind='alert'}\n==/Channels==\n",
        r#"
        local ui, toggles, commits = island.ui, 0, 0
        local title = ui.text("notice")
        local row = ui.hstack{spacing=8,
            ui.toggle(false, function(v) assert(v == true); toggles = toggles + 1 end, {key="t"}),
            ui.slider(0, function(v) assert(v == 0.5); commits = commits + 1 end, {key="s"})}
        local a = island.alert{channel="urgent", view={compact={leading=title},
            expanded={size="s", center=title, bottom=row}}}
        island.on("normal", function() a:update{channel="normal"} end)
        island.on("forced", function() a:update{channel="forced"} end)
        island.on("report", function() island.activity{id=toggles..":"..commits} end)
        "#,
    );
    std::fs::write(
        f.dir.join("config.toml"),
        "[plugins.notice.channels.forced]\nlevel='prominent'",
    )
    .unwrap();
    let host = f.start();
    let mut stage = hidden_stage();
    stage.handle(Input::Hidden(false), Duration::ZERO);
    stage.handle(
        Input::Configure("notice".into(), host.plugins()[0].policy.clone()),
        Duration::ZERO,
    );
    stage.handle(Input::Command(next(&host)), Duration::ZERO);
    let frame = Duration::from_secs_f32(1. / 144.);
    for i in 1..=144 {
        stage.advance(frame.as_secs_f32(), frame * i);
    }
    let now = frame * 144;
    let mut points = vec![];
    stage.draw_commands(|c| {
        if c.interactive && c.path.slot == layout::Slot::Bottom {
            points.push(c.rect.midpoint());
        }
    });
    assert_eq!(points.len(), 2);
    for p in points {
        stage.handle(Input::Down(p, Gesture::Left), now);
        stage.handle(Input::Up(p), now);
    }
    let events = stage.drain_events().collect::<Vec<_>>();
    assert!(
        matches!(
            events.as_slice(),
            [
                StageEvent::Click {
                    toggle: Some(true),
                    ..
                },
                StageEvent::SliderCommit { .. }
            ]
        ),
        "{events:?}"
    );
    // 同一组 XL 实际输入延迟到普通 S 再送达，只有再次提升为强提醒后才可接管。
    for (channel, counts) in [("urgent", "1:1"), ("normal", "1:1"), ("forced", "2:2")] {
        if channel != "urgent" {
            send_event(&host, "notice", channel);
            assert_eq!(alert(&host).channel.as_ref(), channel);
        }
        for event in &events {
            assert!(host.route(event.clone()));
        }
        send_event(&host, "notice", "report");
        assert_eq!(activity(&host).id.id.as_ref(), counts, "{channel}");
    }
}

#[test]
fn list_reorders_with_keyboard_focus_and_recovers_after_a_rejected_update() {
    use island_core::{layout::Slot, stage::NavigationKey as Key};

    // 键盘操作的序号由 Stage 分配；夹具只提供预期的按钮和路径。
    let clicked = |stage: &mut Stage<Monospace>, mut expected: StageEvent| {
        let actual = stage_event(stage);
        if let (StageEvent::Click { serial, .. }, StageEvent::Click { serial: want, .. }) =
            (&actual, &mut expected)
        {
            assert!(stage.take_expansion(*serial));
            *want = *serial;
        }
        assert_eq!(actual, expected);
        actual
    };
    let f = Fixture::new();
    f.plugin(
        "list",
        r#"
        local ui, act, tried = island.ui
        act = island.activity {state={step=0}, view=function(s)
            local a = {key="finish", title="结束", on_click=function() act:finish() end}
            local b = {key="read", title=s.step == 0 and "开始阅读" or "继续阅读",
                       trailing=(20 + s.step) .. "%"}
            if s.step < 2 then
                b.on_click = function()
                    if not tried then
                        tried = true
                        act:set {overflow=true}
                    else
                        act:set {step=s.step+1}
                    end
                end
            end
            if s.step > 0 then a, b = b, a end
            return {compact={leading=ui.text("阅读")}, expanded={
                size=s.overflow and "m" or "l", center=ui.text(tostring(s.step), {key="read"}),
                bottom=ui.list {key="tasks", a, b},
            }}
        end}
    "#,
    );
    let host = f.start();
    let initial = activity(&host);
    let owner = Owner::Activity(initial.id.clone());
    let read = button(owner.clone(), &initial.views, 1);
    let mut stage = expanded_stage(HostCommand::Upsert(Box::new(initial)), false);
    stage.handle(Input::Key(Key::Tab), Duration::ZERO);
    for i in 1..=100 {
        stage.advance(0.02, Duration::from_millis(i * 20));
    }
    let now = Duration::from_secs(2);
    let y = stage.focus_ring().unwrap().contour.center.y;
    stage.handle(Input::Key(Key::Space), now);
    let read = clicked(&mut stage, read);
    assert!(host.route(read.clone()));
    assert!(text(&alert(&host).views.expanded.center).contains("ui.list"));
    assert!(host.route(read.clone()));
    let reordered = activity(&host);
    let moved = button(owner, &reordered.views, 0);
    stage.handle(
        Input::Command(HostCommand::Upsert(Box::new(reordered))),
        now,
    );
    let now = now + Duration::from_millis(25);
    stage.advance(0.025, now);
    let dy = y - stage.focus_ring().unwrap().contour.center.y;
    assert!(dy > 0. && dy < 48.);
    let (mut rolling, mut replaced) = (false, false);
    stage.draw_commands(|c| {
        if c.path.slot == Slot::Bottom
            && let layout::Paint::Text(run) = c.paint
        {
            assert_eq!(c.blur, 0.);
            rolling |= c.digit_window.is_some();
            assert_ne!(&*run.text.content, "开始阅读");
            replaced |= &*run.text.content == "继续阅读" && c.opacity < 1.;
        }
    });
    assert!(rolling && replaced);
    stage.handle(Input::Key(Key::Enter), now);
    clicked(&mut stage, moved);
    // 迟到的旧路径仍应命中最新闭包；变为只读后，再投递同一事件则必须丢弃。
    assert!(host.route(read.clone()));
    let done = activity(&host);
    assert_eq!(text(&done.views.expanded.center), "2");
    assert!(host.route(read));
    let id = done.id.clone();
    stage.handle(Input::Command(HostCommand::Upsert(Box::new(done))), now);
    stage.handle(Input::Key(Key::Space), now);
    assert!(host.route(stage.drain_events().next().unwrap()));
    assert_eq!(next(&host), HostCommand::End(id));
}

#[test]
fn stack_limits_recover_from_invalid_bounds_and_drop_actions_in_zero_area_subtrees() {
    let f = Fixture::new();
    f.plugin(
        "limits",
        r#"
        local ui, act = island.ui
        local fail = true
        act = island.activity { view = function(s)
            local function hide()
                assert(not s.hidden, "stale action")
                if fail then
                    fail = false
                    act:set {invalid = true}
                else
                    act:set {hidden = true}
                end
            end
            return {expanded = {
                center = ui.button(ui.text("done"), function() act:finish() end, {key="finish"}),
                bottom = ui.hstack {spacing=8,
                    ui.hstack {frame={max_w=s.hidden and 4 or 96}, padding={2, 0},
                        ui.button(ui.text("hide"), hide, {key="hide", shrink=false,
                            frame={w=56, min_w=20, max_w=s.invalid and 12 or 88, min_h=38}}),
                        ui.text("name", {frame={w=60}}),
                        ui.text("x", {layout_priority=1, frame={w=16}})},
                    ui.slider(0.5, hide, {key="bar",
                        frame={w="fill", max_h=s.hidden and 0 or 6}}),
                }
            }}
        end }
        "#,
    );
    let host = f.start();
    let first = activity(&host);
    let owner = Owner::Activity(first.id.clone());
    let click = button(owner.clone(), &first.views, 1);
    let layout =
        |a: &ActivitySnapshot| layout::expanded(&a.views, a.views.expanded.size, 1280., &Monospace);
    let before = layout(&first);
    assert_eq!(before.buttons().nth(1).unwrap().rect.width, 56.);
    assert_eq!(before.primitives[4].rect.width, 20.);
    assert_eq!(before.primitives[5].rect.width, 16.);
    let bar = before.primitives.last().unwrap();
    assert_eq!(bar.rect.width, 236.);
    assert!(host.route(click.clone()));
    assert!(text(&alert(&host).views.expanded.center).contains("min_w"));
    assert!(host.route(click.clone()));
    let next_view = activity(&host);
    assert!(
        layout(&next_view)
            .primitives
            .iter()
            .all(|p| p.path.slot != layout::Slot::Bottom)
    );
    assert!(host.route(click));
    assert!(host.route(StageEvent::SliderCommit {
        serial: 1,
        owner: owner.clone(),
        node: bar.id.clone(),
        path: bar.path.clone(),
        value: 0.75,
    }));
    assert!(host.route(button(owner, &next_view.views, 0)));
    assert_eq!(next(&host), HostCommand::End(first.id));
}

#[test]
fn button_hold_recovers_and_rejects_old_gestures_and_inert_clicks() {
    let f = Fixture::new();
    f.plugin(
        "buttons",
        r#"
        local ui, act = island.ui
        local fail = true
        act = island.activity {
            state = {n = 0},
            view = function(s)
                local function hold(...)
                    assert(select('#', ...) == 0)
                    if fail then fail = false; error("hold failed") end
                    act:set {n=s.n+1}
                end
                local b = ui.button(ui.symbol("Add"), function() act:set {n=99} end, {
                    key="add", accessible_name="增加", repeat_ms=100, loading=s.n==2,
                    on_long_press=hold,
                })
                if s.n==1 then b = ui.hstack {b} end
                return {expanded={center=ui.text(tostring(s.n)),bottom=b,
                    trailing=ui.button(ui.text("结束"),function() act:finish() end)}}
            end,
        }
    "#,
    );
    let host = f.start();
    let a = activity(&host);
    let owner = Owner::Activity(a.id.clone());
    let click = button(owner.clone(), &a.views, 1);
    let hold = |long_press: bool| {
        let StageEvent::Click {
            owner, node, path, ..
        } = click.clone()
        else {
            unreachable!()
        };
        StageEvent::ButtonHold {
            serial: 1,
            owner,
            node,
            path,
            hold: island_core::view::ButtonHold {
                long_press,
                repeat_ms: std::num::NonZeroU16::new(100),
            },
            repeat: None,
        }
    };
    let mut stale = hold(true);
    if let StageEvent::ButtonHold { path, .. } = &mut stale {
        path.generation += 1;
    }
    assert!(host.route(stale));
    assert!(host.route(hold(false)));
    assert!(host.route(hold(true)));
    assert!(text(&alert(&host).views.expanded.center).contains("hold failed"));
    for n in ["1", "2"] {
        assert!(host.route(hold(true)));
        assert_eq!(text(&activity(&host).views.expanded.center), n);
    }
    assert!(host.route(hold(true)));
    assert!(host.route(click));
    assert!(host.route(button(owner, &a.views, 0)));
    assert_eq!(next(&host), HostCommand::End(a.id));
}

#[test]
fn a_stalled_vm_keeps_first_holds_but_only_the_latest_live_repeat() {
    use island_core::stage::Gesture;

    let f = Fixture::new();
    let resume = Gate::new();
    f.plugin(
        "repeat",
        &r#"
        local ui, ffi = island.ui, require "ffi"
        ffi.cdef [[unsigned long WaitForSingleObject(void*, unsigned long);]]
        local count = 0
        island.activity {view=function()
            return {compact={leading=ui.button(ui.text("+"), function() count=count+1 end,
                {key="add", repeat_ms=50})}}
        end}
        island.on("probe", function() island.activity {id=tostring(count)} end)
        assert(ffi.C.WaitForSingleObject(ffi.cast("void*", GATE), 5000) == 0)
        "#
        .replace("GATE", &resume.raw().to_string()),
    );
    let host = f.start();
    let mut stage = hidden_stage();
    let mut now = Duration::ZERO;
    stage.handle(Input::Command(next(&host)), now);
    stage.handle(Input::Hidden(false), now);
    for _ in 0..144 {
        now += Duration::from_secs_f32(1. / 144.);
        stage.advance(1. / 144., now);
    }
    let mut center = None;
    stage.draw_commands(|c| {
        if c.interactive && matches!(c.paint, layout::Paint::Button(_)) {
            center = Some(c.rect.midpoint());
        }
    });
    let p = center.unwrap();
    // 两次按压均已越过阈值，VM 恢复前只松开第一次。
    for release in [true, false] {
        stage.handle(Input::Down(p, Gesture::Left), now);
        for ms in [500, 50, 50, 50] {
            now += Duration::from_millis(ms);
            stage.expire(now);
            for event in stage.drain_events() {
                assert!(host.route(event));
            }
        }
        if release {
            stage.handle(Input::Up(p), now);
        }
    }
    send_event(&host, "repeat", "probe");
    resume.open();
    assert_eq!(&*activity(&host).id.id, "3");
}

#[test]
fn actions_keep_three_equal_columns_and_one_target_per_icon_label_pair() {
    use island_core::layout::Paint;
    let f = Fixture::new();
    f.plugin(
        "actions",
        r#"
        local p = require "island.presentation"
        local act
        for _, invalid in ipairs {{key="a"}, {key=" ", icon="Play"}, {key="a", label="　"},
            {key="a", icon="Add", disabled=true, on_click=function() end}}
        do assert(not pcall(p.actions, {invalid})) end
        act = island.activity {view=function(s)
            return {expanded={bottom=p.actions {
                {key="pin", icon="Pin", label="置顶", selected=not s.working, loading=s.working,
                    accessible_name="置顶当前项目", on_click=function() act:set {working=true} end},
                {key="save", icon="Save", label="保存", disabled=true},
                {key="sync", label="同步", loading=true},
            }}}
        end}
    "#,
    );
    let host = f.start();
    let first = activity(&host);
    let row =
        |a: &ActivitySnapshot| layout::expanded(&a.views, a.views.expanded.size, 1280., &Monospace);
    let l = row(&first);
    assert_eq!(l.buttons().count(), 1);
    let button = l.buttons().next().unwrap();
    assert!(
        matches!(&button.paint, Paint::Button(b) if b.selected && b.accessible_name.as_deref()==Some("置顶当前项目"))
    );
    let children = l
        .primitives
        .iter()
        .filter(|p| p.parent_button.as_ref() == Some(&button.id))
        .collect::<Vec<_>>();
    assert!(matches!(children[0].paint, Paint::Symbol(_)));
    assert!(matches!(children[1].paint, Paint::Text(_)));
    assert_eq!(children[1].rect.x - children[0].rect.right(), 6.);
    assert!(l.primitives.iter().any(
        |p| matches!(&p.paint, Paint::Text(run) if run.text.color==Some(Color::TEXT_DISABLED))
    ));
    assert!(host.route(StageEvent::Click {
        serial: 1,
        owner: Owner::Activity(first.id),
        node: button.id.clone(),
        path: button.path.clone(),
        toggle: None,
    }));
    let loading = row(&activity(&host));
    assert_eq!(loading.buttons().count(), 0);
    for layout in [&l, &loading] {
        let columns = layout
            .primitives
            .iter()
            .filter(|p| matches!(p.paint, Paint::Button(_)))
            .collect::<Vec<_>>();
        assert_eq!(columns.len(), 3);
        for p in columns {
            assert!((p.rect.width - 320. / 3.).abs() < 0.001);
            assert_eq!(p.rect.height, 38.);
        }
    }
}

fn edit(a: &ActivitySnapshot, text: &str) -> TextEdit {
    let layout = layout::expanded(&a.views, a.views.expanded.size, 1280., &Monospace);
    let body = layout
        .primitives
        .into_iter()
        .find(|p| matches!(p.paint, layout::Paint::ScrollText(_)))
        .unwrap();
    TextEdit {
        id: a.id.clone(),
        node: body.id,
        path: body.path,
        text: text.into(),
        selection: Default::default(),
        kind: EditorEvent::Commit,
    }
}

fn editor_commit(a: &ActivitySnapshot, value: &str) -> StageEvent {
    StageEvent::TextEditor(edit(a, value))
}

#[test]
fn text_editor_reentrant_set_cannot_revive_an_old_document() {
    let f = Fixture::new();
    f.plugin(
        "notes",
        r#"
        local ui, note = island.ui
        note = island.activity {
            state={key="A", body="初稿"},
            view=function(s)
                if s.body == "切回" then note:set {key="B", body="插入"} end
                return {expanded={bottom=ui.text_editor(s.body, {
                    key=s.key, on_commit=function(text)
                        assert(text ~= "迟到", "stale editor")
                        note:set {body=text}
                    end,
                })}}
            end,
        }
    "#,
    );
    let host = f.start();
    let document = |a: &ActivitySnapshot| {
        let ViewKind::TextEditor {
            content,
            generation,
            ..
        } = &a.views.expanded.bottom.as_ref().unwrap().kind
        else {
            panic!("expected editor")
        };
        (content.clone(), *generation)
    };
    let first = activity(&host);
    assert!(host.route(editor_commit(&first, "切回")));
    // 发件箱可以合并中间的 B，但 A → B → A 的文档代次必须中断。
    let mut current = activity(&host);
    if &*document(&current).0 == "插入" {
        current = activity(&host);
    }
    assert_eq!(&*document(&current).0, "切回");
    assert_ne!(document(&current).1, document(&first).1);
    assert!(host.route(editor_commit(&first, "迟到")));
    assert!(host.route(editor_commit(&current, "新稿")));
    assert_eq!(&*document(&activity(&host)).0, "新稿");
}

#[test]
fn text_editor_commits_to_the_live_generation_and_recovers_from_lua_errors() {
    let f = Fixture::new();
    f.plugin(
        "notes",
        r#"
        local ui, note = island.ui
        local opts = {key="body", on_commit=function(text)
            if text == "fail" then error("rejected edit") end
            if text == "reopen" then
                note:finish()
                note = island.activity {
                    state={body="重建"},
                    view=function(s)
                        return {expanded={bottom=ui.text_editor(s.body, {
                            key="body", on_commit=function(value)
                                assert(value ~= "迟到", "stale editor reached recreated activity")
                                note:set {body=value}
                            end,
                        })}}
                    end,
                }
                return
            end
            note:set {body=text}
        end}
        assert(not pcall(ui.text_editor, "a\0b", opts))
        assert(not pcall(ui.text_editor, ("😀"):rep(16383).."\n", opts))
        assert(not pcall(ui.text_editor, "a\u{2028}b", {key="b", readonly=true, max_length=3}))
        assert(not pcall(ui.text_editor, "", {key="body"}))
        assert(not pcall(ui.text_editor, "", {key=" ", on_commit=opts.on_commit}))
        local view = {compact={leading=ui.text("记")}, expanded={bottom=ui.text_editor("", opts)}}
        assert(not pcall(island.alert, {view=view}))
        assert(not pcall(island.transient, {view=view}))
        note = island.activity {
            state={body="一\r\n二\u{2028}三\u{2029}四"},
            view=function(s)
                return {expanded={bottom=ui.text_editor(s.body, opts)}}
            end,
        }
    "#,
    );
    let mut host = f.start();
    let old = activity(&host);
    assert!(matches!(&old.views.expanded.bottom.as_ref().unwrap().kind,
        ViewKind::TextEditor { content, .. } if &**content == "一\n二\n三\n四"));
    let spec = host.plugins()[0].clone();
    // SAFETY: 重载的是测试目录里同一份受信任的临时插件。
    assert_eq!(
        unsafe { host.reload(spec, None) }.unwrap(),
        UnloadResult::Exited
    );
    let current = activity(&host);
    assert!(host.route(editor_commit(&old, "旧文档")));
    assert!(host.route(editor_commit(&current, "fail")));
    assert!(text(&alert(&host).views.expanded.center).contains("rejected edit"));
    assert!(host.route(editor_commit(&current, "新正文\n😀")));
    assert!(
        matches!(&activity(&host).views.expanded.bottom.unwrap().kind,
        ViewKind::TextEditor { content, .. } if &**content == "新正文\n😀")
    );
    // 允许发件箱合并 End/Upsert，但同一 VM 内撤回后重建也必须隔离旧草稿。
    assert!(host.route(editor_commit(&current, "reopen")));
    let mut command = next(&host);
    if matches!(command, HostCommand::End(_)) {
        command = next(&host);
    }
    let HostCommand::Upsert(reopened) = command else {
        panic!("expected recreated editor")
    };
    assert!(host.route(editor_commit(&current, "迟到")));
    assert!(host.route(editor_commit(&reopened, "新稿")));
    assert!(
        matches!(&activity(&host).views.expanded.bottom.unwrap().kind,
        ViewKind::TextEditor { content, .. } if &**content == "新稿")
    );
}

#[test]
fn text_editor_validates_options_and_routes_the_current_callbacks_with_selection() {
    use island_core::view::TextSelection;
    let f = Fixture::new();
    f.plugin("editor", r##"
        local ui, log, note = island.ui, ""
        local function record(name)
            return function(text, sel)
                assert(text == "😀\n甲" and sel.start == 2 and sel.length == 1)
                island.open_settings()
                log = log .. name
                if name == "M" or name == "X" then note:set { hidden=true } end
            end
        end
        assert(ui.text_editor("只读", {key="r",readonly=true}))
        assert(ui.text_editor("😀", {key="s",multiline=false,max_length=2,on_submit=record("S")}))
        for _, pair in ipairs({
            {"max_length",0}, {"max_length",32768}, {"max_length",1.5}, {"max_length",2},
            {"multiline",false}, {"readonly",1}, {"autofocus","true"}, {"enter_behavior","return"},
            {"selection",{start=-1}}, {"selection",{start=0,length=1.2}}, {"selection",{}},
            {"font",("a"):rep(32)}, {"font","a\0b"}, {"font_size",0/0}, {"font_size",49},
            {"style","body"}, {"color","#xyz"}, {"on_change",false}, {"on_cancel",1}
        }) do
            local opts = {key="e",on_commit=function() end}
            opts[pair[1]] = pair[2]
            assert(not pcall(ui.text_editor, "😀\n", opts), pair[1])
        end
        assert(not pcall(ui.text_editor, "", {key="e",readonly=true,multiline=false,enter_behavior="newline"}))
        note = island.activity {
            state={ log="" },
            view=function(s)
                return { expanded={ center=ui.text(s.log), bottom=ui.text_editor("😀\n甲", {
                    key="body", opacity=s.hidden and 0 or 1, autofocus=true, selection={start=2,length=1}, max_length=5,
                    font="Consolas", font_size=18, style="title", color="#56D3AA", enter_behavior="submit",
                    on_focus=record("F"), on_change=record("C"), on_selection_change=record("R"),
                    on_commit=record("M"), on_submit=record("S"), on_cancel=record("X"), on_blur=record("B")
                }) } }
            end
        }
        island.on("report", function() note:set { log=log, hidden=false } end)
    "##);
    let host = f.start();
    let actions = host_actions(&host);
    let a = activity(&host);
    let ViewKind::TextEditor { options, .. } = &a.views.expanded.bottom.as_ref().unwrap().kind
    else {
        unreachable!()
    };
    assert_eq!(options.style.font.as_deref(), Some("Consolas"));
    assert_eq!(
        (options.style.size, options.style.role),
        (18., TextStyle::Title)
    );
    assert_eq!(options.color, Color::rgb(0x56D3AA));
    assert!(options.autofocus && options.submit_on_enter && options.max_length == 5);
    let selection = TextSelection {
        start: 2,
        length: 1,
    };
    assert_eq!(options.selection, Some(selection));
    let input = edit(&a, "😀\n甲");
    let send = |kind| {
        assert!(host.route(StageEvent::TextEditor(TextEdit {
            kind,
            selection,
            ..input.clone()
        })))
    };
    // 提交或取消回调先隐藏编辑框，仍须向同一文档交付后续确认、失焦通知。
    let finish = |events: &[EditorEvent], expected| {
        let hidden = activity(&host).views.expanded.bottom.unwrap();
        assert_eq!(hidden.common.opacity, 0.);
        for &event in events {
            send(event);
        }
        send_event(&host, "editor", "report");
        assert_eq!(text(&activity(&host).views.expanded.center), expected);
    };
    for kind in [
        EditorEvent::Focus,
        EditorEvent::Change,
        EditorEvent::SelectionChange,
        EditorEvent::Commit,
    ] {
        send(kind);
    }
    finish(&[EditorEvent::Submit, EditorEvent::Blur], "FCRMSB");
    send(EditorEvent::Focus);
    send(EditorEvent::Cancel);
    finish(&[EditorEvent::Blur], "FCRMSBFXB");
    assert!(actions.try_recv().is_err());
}

#[test]
fn slider_recovers_after_an_error_and_rejects_stale_generation_and_button_events() {
    let f = Fixture::new();
    f.plugin(
        "volume",
        r#"
        local ui, act = island.ui
        act = island.activity {
            state = {level = 0},
            view = function(s)
                local bar = ui.slider(s.level, function(value)
                    if value == 0.25 then error("rejected value") end
                    act:set {level = value}
                end, {key = "level"})
                if s.level == 0.75 then
                    bar = ui.button(ui.text("done"), function(...)
                        assert(select('#', ...) == 0, "slider dispatched to a button")
                        act:finish()
                    end, {key = "level"})
                end
                return {expanded = {center = ui.text(tostring(s.level)), bottom = bar}}
            end,
        }
    "#,
    );
    let mut host = f.start();
    let event = |a: &ActivitySnapshot, value| {
        let l = layout::expanded(&a.views, a.views.expanded.size, 1280., &Monospace);
        let bar = l
            .primitives
            .iter()
            .find(|p| matches!(p.paint, layout::Paint::Slider(_)))
            .unwrap();
        StageEvent::SliderCommit {
            serial: 1,
            owner: Owner::Activity(a.id.clone()),
            node: bar.id.clone(),
            path: bar.path.clone(),
            value,
        }
    };
    let stale = event(&activity(&host), 0.75);
    let spec = host.plugins()[0].clone();
    // SAFETY: 重载的仍是同一份受信任的临时插件。
    assert_eq!(
        unsafe { host.reload(spec, None) }.unwrap(),
        UnloadResult::Exited
    );
    let current = activity(&host);
    assert!(host.route(stale));
    assert!(host.route(event(&current, 0.25)));
    assert!(text(&alert(&host).views.expanded.center).contains("rejected value"));
    assert!(host.route(event(&current, 0.75)));
    let changed = activity(&host);
    assert_eq!(text(&changed.views.expanded.center), "0.75");
    assert!(host.route(event(&current, 0.5)));
    assert!(host.route(button(
        Owner::Activity(changed.id.clone()),
        &changed.views,
        0
    )));
    assert_eq!(next(&host), HostCommand::End(changed.id));
}

#[test]
fn pager_recovers_invalid_pages_and_resolves_the_latest_action_after_reorder() {
    let f = Fixture::new();
    f.plugin(
        "pages",
        r#"
        local ui, act = island.ui
        local fail = true
        act = island.activity {
            state = {n = 0},
            view = function(s)
                local action = ui.button(ui.text("Next"), function()
                    if fail then
                        fail = false
                        act:set {n = -1}
                    else
                        act:set {n = s.n + 1}
                    end
                end, {key = "next"})
                local info = ui.text("Info", {key = "info"})
                local pages = s.n == 0 and {action, info} or {info, action}
                if s.n < 0 then pages = {ui.spacer()} end
                return {expanded = {
                    center = ui.text(tostring(s.n)),
                    bottom = ui.pager(pages),
                }}
            end,
        }
    "#,
    );
    let host = f.start();
    let a = activity(&host);
    let click = button(Owner::Activity(a.id.clone()), &a.views, 0);
    assert!(host.route(click.clone()));
    assert!(text(&alert(&host).views.expanded.center).contains("pager pages require content"));
    for n in ["1", "2"] {
        assert!(host.route(click.clone()));
        assert_eq!(text(&activity(&host).views.expanded.center), n);
    }
}

#[test]
fn pager_grid_reflows_one_lua_snapshot_and_recovers_the_original_action() {
    use island_core::{
        prefs::PreviewRequest,
        theme::{ExpandedMetrics, Theme},
    };

    let f = Fixture::new();
    f.plugin(
        "queue",
        r#"
        local ui, builds, act, current = island.ui, 0
        island.preferences {
            mount=function() error("unexpected mount") end,
            preview=function() return {view=current} end,
        }
        act = island.activity {view=function(s)
            builds = builds + 1
            local jobs = {key="jobs", grid={min_w=100, min_h=56, spacing=s.bad and -1 or 8}}
            for i=1,9 do
                local function pick()
                    assert(i == 5)
                    if builds == 1 then act:set {bad=true} end
                    assert(builds == 2 and not act.state.bad)
                    island.activity {id="picked"..i}
                end
                jobs[i] = ui.hstack {key="job"..i, ui.button(ui.text(tostring(i)), pick)}
            end
            current = {compact={leading=ui.text("打印")}, expanded={
                size="xl", header_height=0, bottom=ui.pager(jobs),
            }}
            return current
        end}
        "#,
    );
    let host = f.start();
    let a = activity(&host);
    let preview = host
        .router()
        .request_preview(
            "queue",
            PreviewRequest::Activity {
                channel: a.channel.to_string(),
            },
        )
        .unwrap()
        .wait()
        .unwrap();
    assert_eq!(preview.views.expanded, a.views.expanded);
    let mut stage = expanded_stage(HostCommand::Upsert(Box::new(a)), true);
    let mut now = Duration::ZERO;
    for _ in 0..4 {
        stage.handle(Input::Key(NavigationKey::Tab), now);
    }
    // 同一份快照中，第五项随正文宽度换页，内部按钮始终按原始相对路径路由。
    for (width, expected) in [(368., 0..6), (268., 4..8), (368., 0..6)] {
        let mut theme = Theme::default();
        theme.layout.xl = ExpandedMetrics {
            width: Some(width),
            height: Some(160.),
            padding_x: Some(24.),
            padding_y: Some(20.),
            ..Default::default()
        };
        stage.handle(Input::Theme(Some(theme.into())), now);
        settle_stage(&mut stage, &mut now);
        let mut visible = Vec::new();
        stage.draw_commands(|c| {
            if c.interactive && matches!(c.paint, layout::Paint::Button(_)) {
                visible.push(c.path.children[0]);
            }
        });
        assert_eq!(visible, expected.collect::<Vec<_>>());
        let point = stage.focus_ring().unwrap().contour.center;
        let (_, path) = stage.hit_test(point).unwrap().button.unwrap();
        assert_eq!(path.children.as_ref(), [4, 0]);
    }
    let point = stage.focus_ring().unwrap().contour.center;
    stage.handle(Input::Down(point, Gesture::Left), now);
    stage.handle(Input::Up(point), now);
    let click = stage_event(&mut stage);
    assert!(host.route(click.clone()));
    assert!(text(&alert(&host).views.expanded.center).contains("pager grid"));
    assert!(host.route(click));
    assert_eq!(activity(&host).id, ActivityId::new("queue", "picked5"));
}

#[test]
fn pager_can_reclaim_the_header_and_restore_it_without_losing_the_current_page() {
    let f = Fixture::new();
    f.plugin(
        "pages",
        r#"
        local ui, p, act = island.ui, require "island.presentation"
        local function page(key)
            return ui.button(ui.text(key), function() end, {key=key, frame={h=120}})
        end
        act = island.activity {state={height=32}, view=function(s)
            return p.activity {
                size="m", header_height=s.height, icon="Download", color=p.color.accent, title="资料",
                bottom=ui.pager {
                    key="details", page("summary"), page("full"),
                    on_change=function(i) act:set {height=i == 1 and 32 or 0} end,
                },
            }
        end}
        for _, h in ipairs {false, "32", -1, -1e-60, 1e-60, 1e60, 0/0, math.huge} do
            assert(not pcall(act.set, act, {height=h}))
            assert(act.state.height == 32)
        end
        "#,
    );
    let host = f.start();
    let mut stage = expanded_stage(next(&host), false);
    let mut now = Duration::ZERO;
    for (turn, key, height) in [
        (None, "summary", 64.),
        (Some(NavigationKey::PageDown), "full", 108.),
        (Some(NavigationKey::PageUp), "summary", 64.),
    ] {
        if let Some(turn) = turn {
            stage.handle(Input::Key(turn), now);
            assert!(host.route(stage_event(&mut stage)));
            stage.handle(Input::Command(next(&host)), now);
        }
        settle_stage(&mut stage, &mut now);
        let mut buttons = 0;
        stage.draw_commands(|c| {
            if c.interactive && matches!(c.paint, layout::Paint::Button(_)) {
                buttons += 1;
                assert_eq!(
                    c.node,
                    &layout::NodeId::Stable(layout::Identity::Key(key.into()))
                );
                assert!((c.rect.height - height).abs() < 0.01);
                assert!(stage.hit_test(c.rect.midpoint()).unwrap().button.is_some());
            }
        });
        assert_eq!(buttons, 1);
    }
}

#[test]
fn pager_reports_lua_page_numbers_recovers_and_drops_retired_callbacks() {
    use NavigationKey::{PageDown, PageUp};

    let f = Fixture::new();
    f.plugin(
        "pages",
        r#"
        local ui, act, calls = island.ui, nil, 0
        act = island.activity {state={n=0, page=1}, view=function(s)
            local function changed(page, key)
                calls = calls + 1
                island.open_settings()
                if calls == 1 then act:set {page=0} end
                act:set {n=s.n+1, page=page, title=page..":"..tostring(key)}
            end
            local pages = ui.pager {
                key="details", initial_page=s.page, on_change=s.n < 2 and changed or nil,
                ui.text("one"), ui.text("two"), ui.text("three", {key="third"}),
            }
            local expanded = {trailing=ui.text(s.title or "start")}
            expanded[s.n == 0 and "bottom" or "center"] = pages
            return {compact={leading=ui.text("open")}, expanded=expanded}
        end}
        island.on("report", function() island.activity {id="calls"..calls} end)
        "#,
    );
    let host = f.start();
    let rx = host_actions(&host);
    let mut stage = expanded_stage(next(&host), true);
    let now = Duration::ZERO;
    let turn = |stage: &mut Stage<Monospace>, key| {
        stage.handle(Input::Key(key), now);
        stage_event(stage)
    };
    let first = turn(&mut stage, PageDown);
    assert!(host.route(first.clone()));
    assert!(text(&alert(&host).views.expanded.center).contains("initial_page"));
    let mut stale = first;
    if let StageEvent::PageChanged(page) = &mut stale {
        page.path.generation += 1;
    }
    assert!(host.route(stale));
    for (key, expected) in [(PageDown, "3:third"), (PageUp, "2:nil")] {
        let event = turn(&mut stage, key);
        assert!(host.route(event.clone()));
        let updated = activity(&host);
        assert_eq!(text(&updated.views.expanded.trailing), expected);
        stage.handle(Input::Command(HostCommand::Upsert(Box::new(updated))), now);
        // 首次更新把同 Key 分页器换到另一个 Slot，第二次移除回调；旧通知均应失效。
        assert!(host.route(event));
        // 从保存的第三页重新展开，向上翻一页应到第二页，首显本身不发通知。
        stage.handle(Input::Key(NavigationKey::Escape), now);
        stage.handle(Input::BeginNavigation, now);
        stage.handle(Input::Key(NavigationKey::Enter), now);
        assert!(stage.drain_events().next().is_none());
    }
    stage.handle(Input::Key(PageUp), now);
    assert!(stage.drain_events().next().is_none());
    send_event(&host, "pages", "report");
    assert_eq!(activity(&host).id, ActivityId::new("pages", "calls3"));
    assert!(rx.try_recv().is_err());
}

#[test]
fn timeline_seeks_in_seconds_and_rejects_commits_for_the_previous_target() {
    use island_core::{
        layout::Paint,
        view::{ContentTransition, TextStyle},
    };

    let f = Fixture::new();
    f.plugin(
        "timeline",
        r#"
        local p = require "island.presentation"
        for _, duration in ipairs {0, -1, math.huge, 0/0} do
            assert(not pcall(p.timeline, {key = "bad", position = 0, duration = duration}))
        end
        assert(not pcall(p.timeline, {key = "bad", position = 0/0, duration = 1}))
        assert(not pcall(p.timeline, {key = "", position = 0, duration = 1, on_seek = function() end}))
        local act
        act = island.activity {
            state = {clip = "a", position = -1, duration = 7201.5},
            view = function(s)
                local function seek(seconds)
                    assert(s.clip == "a" and seconds == 3600.75)
                    act:set {position = seconds}
                end
                local function advance()
                    if s.clip == "a" then act:set {clip = "b", position = 200, duration = 123.5}
                    else act:set {locked = true} end
                end
                return {expanded = {size = s.locked and "m" or "l", bottom = p.timeline {
                    key = s.clip .. ":seek", position = s.position, duration = s.duration, color = p.color.positive,
                    on_seek = not s.locked and seek or nil,
                    controls = not s.locked and p.actions {
                        {key = s.clip .. ":next", icon = "Next", on_click = advance},
                    } or nil,
                }}}
            end,
        }
    "#,
    );
    let host = f.start();
    let panel = |a: &ActivitySnapshot, pos: &str, dur: &str| {
        let l = layout::expanded(&a.views, a.views.expanded.size, 1280., &Monospace);
        for (i, time, transition) in [
            (1, pos, ContentTransition::Numeric),
            (2, dur, ContentTransition::Fade),
        ] {
            let Paint::Text(run) = &l.primitives[i].paint else {
                panic!("expected timeline caption");
            };
            assert_eq!(&*run.text.content, time);
            assert_eq!(run.text.style, TextStyle::Caption);
            assert_eq!(run.text.style.color(run.text.color), Color::TEXT_TERTIARY);
            assert_eq!(run.text.transition, Some(transition));
        }
        l
    };
    let first = activity(&host);
    let owner = Owner::Activity(first.id.clone());
    let tint = Some(Color::SEMANTIC_POSITIVE);
    let l = panel(&first, "0:00", "2:00:01");
    let bar = &l.primitives[0];
    assert!(matches!(bar.paint, Paint::Slider(p) if p.value == 0. && p.color == tint));
    assert_eq!(bar.rect, Rect::new(20., 88., 340., 6.));
    assert_eq!(l.primitives[1].rect.y, bar.rect.bottom() + 8.);
    assert_eq!(l.primitives[2].rect.right(), bar.rect.right());
    let action = l.buttons().next().unwrap();
    assert_eq!(action.rect, Rect::new(20., 148., 340., 38.));
    let seek = StageEvent::SliderCommit {
        serial: 1,
        owner: owner.clone(),
        node: bar.id.clone(),
        path: bar.path.clone(),
        value: 0.5,
    };
    assert!(host.route(seek.clone()));
    let updated = activity(&host);
    let l = panel(&updated, "1:00:00", "2:00:01");
    assert_eq!(l.primitives[0].id, bar.id);
    assert!(matches!(l.primitives[0].paint, Paint::Slider(p) if p.value == 0.5));

    assert!(host.route(button(owner.clone(), &updated.views, 0)));
    let other = activity(&host);
    // 旧目标的提交先于锁定按钮到达，新目标仍可拖动，不能凭相同路径误投。
    assert!(host.route(seek));
    assert!(host.route(button(owner, &other.views, 0)));
    let locked = panel(&activity(&host), "2:03", "2:03");
    assert!(
        matches!(locked.primitives[0].paint, Paint::Progress(p) if p.value == 1. && p.color == tint)
    );
    assert_eq!(locked.primitives.len(), 3);
}

#[test]
fn timeline_hours_do_not_overflow_luajit_integers() {
    let f = Fixture::new();
    f.plugin(
        "long-time",
        r#"
        local p = require "island.presentation"
        island.activity { view = function()
            return {expanded = {bottom = p.timeline {key = "long", position = 1e25, duration = 1e25}}}
        end }
        "#,
    );
    let host = f.start();
    let a = activity(&host);
    let l = layout::expanded(&a.views, a.views.expanded.size, 1280., &Monospace);
    let layout::Paint::Text(run) = &l.primitives[1].paint else {
        panic!("expected a position caption");
    };
    assert!(run.text.content.starts_with("277777777777777"));
}

#[test]
fn stepper_keys_skip_disabled_sides_and_late_clicks_use_the_latest_value() {
    use NavigationKey::{Space, Tab};

    let f = Fixture::new();
    f.plugin("gain", r#"
        local ui, act = island.ui
        local first = true
        act = island.activity {
            state = {n = 0},
            view = function(s)
                local step = ui.stepper(s.n, function(n)
                    if first then first = false; error("rejected step") end
                    assert(n ~= s.n and n == tonumber(string.format("%.1f", n)))
                    act:set {n = n}
                end, {key="gain", min=0, max=.3, step=.1})
                return {compact={trailing=step}, expanded={center=ui.text(tostring(s.n)), bottom=step}}
            end,
        }
    "#);
    let host = f.start();
    let mut stage = expanded_stage(next(&host), true);
    let mut now = Duration::ZERO;
    let activate = |stage: &mut Stage<Monospace>, now: &mut Duration| {
        // 先让新按钮淡入，旧轮廓和未到位的控件不能接受键盘激活。
        for _ in 0..40 {
            *now += Duration::from_millis(20);
            stage.advance(0.02, *now);
        }
        stage.handle(Input::Key(Tab), *now);
        stage.handle(Input::Key(Space), *now);
        stage.handle(Input::KeyUp(Space), *now);
        stage_event(stage)
    };
    let plus = activate(&mut stage, &mut now);
    assert!(host.route(plus.clone()));
    assert!(text(&alert(&host).views.expanded.center).contains("rejected step"));
    let apply = |stage: &mut Stage<Monospace>, click, expected: &str, now| {
        assert!(host.route(click));
        let a = activity(&host);
        assert_eq!(text(&a.views.expanded.center), expected);
        stage.handle(Input::Command(HostCommand::Upsert(Box::new(a))), now);
    };
    for expected in ["0.1", "0.2", "0.3"] {
        apply(&mut stage, plus.clone(), expected, now);
    }
    // 两端均丢弃刚禁用的方向；Tab 只能激活反向按钮，离开边界后两侧重新可达。
    assert!(host.route(plus));
    let minus = activate(&mut stage, &mut now);
    for expected in ["0.2", "0.1", "0"] {
        apply(&mut stage, minus.clone(), expected, now);
    }
    assert!(host.route(minus));
    for expected in ["0.1", "0", "0.1"] {
        let click = activate(&mut stage, &mut now);
        apply(&mut stage, click, expected, now);
    }
    assert_eq!(
        stage.focused_button().unwrap().accessible_name.as_deref(),
        Some("增加")
    );
    stage.handle(Input::Key(Space), now);
    for (ms, expected) in [(500, "0.2"), (100, "0.3")] {
        now += Duration::from_millis(ms);
        stage.expire(now);
        let hold = stage.drain_events().next().unwrap();
        assert!(matches!(hold, StageEvent::ButtonHold { .. }));
        apply(&mut stage, hold, expected, now);
    }
    stage.expire(now + Duration::from_secs(1));
    stage.handle(Input::KeyUp(Space), now + Duration::from_secs(1));
    assert!(stage.drain_events().next().is_none());
    assert_eq!(
        stage.focused_button().unwrap().accessible_name.as_deref(),
        Some("减少")
    );
}

#[test]
fn segmented_rechecks_the_latest_key_after_reorder_error_and_duplicate_clicks() {
    let f = Fixture::new();
    f.plugin(
        "filter",
        r#"
        local ui, act = island.ui
        act = island.activity {
            state = {value = "all", count = 0},
            view = function(s)
                local all = {key="all", label="全部"}
                local work = {key="work", label="工作"}
                local rest = {key="rest", label="休息", disabled=s.value == "work"}
                local fail = {key="fail", label="失败"}
                local opts = {key="mode", all, work, rest, fail}
                if s.count > 0 then opts = {key="mode", rest, work, all} end
                local row = ui.segmented(s.value, function(key)
                    if key == "fail" then error("rejected choice") end
                    assert(key ~= s.value and key ~= "rest")
                    act:set {value=key, count=s.count+1}
                end, opts)
                return {expanded={center=ui.text(s.value..s.count),bottom=row}}
            end,
        }
    "#,
    );
    let host = f.start();
    let first = activity(&host);
    let event = |i| button(Owner::Activity(first.id.clone()), &first.views, i);
    let mut stale = event(1);
    if let StageEvent::Click { path, .. } = &mut stale {
        path.generation += 1;
    }
    assert!(host.route(stale));
    assert!(host.route(event(3)));
    assert!(text(&alert(&host).views.expanded.center).contains("rejected choice"));
    assert!(host.route(event(1)));
    assert_eq!(text(&activity(&host).views.expanded.center), "work1");
    // 旧布局中的已选、禁用、已移除项都不应调用回调；重排后的同名项按最新闭包处理。
    for i in [1, 2, 3, 0] {
        assert!(host.route(event(i)));
    }
    assert_eq!(text(&activity(&host).views.expanded.center), "all2");
    assert!(host.try_recv().is_none());
}

#[test]
fn segmented_late_click_follows_the_effective_alert_tier_and_inner_height() {
    let f = Fixture::new();
    f.plugin_with_header(
        "notice",
        "==Channels==\nforced={kind='alert'}\n==/Channels==\n",
        r#"
        local ui, count = island.ui, 0
        local function page(size, height)
            local title = ui.text("notice")
            local row = ui.segmented("a", function(key)
                assert(key == "b")
                count = count + 1
            end, {key="g", frame={h=height}, {key="a",label="A"}, {key="b",label="B"}})
            return {compact={leading=title}, expanded={size=size, center=title, bottom=row}}
        end
        local a = island.alert{view=page("m")}
        island.on("small", function() a:update{view=page("s")} end)
        island.on("xl", function() a:update{channel="forced"} end)
        island.on("tiny", function() a:update{view=page("s", 6)} end)
        island.on("report", function() island.activity{id=tostring(count)} end)
        "#,
    );
    std::fs::write(
        f.dir.join("config.toml"),
        "[plugins.notice.channels.forced]\nlevel='prominent'",
    )
    .unwrap();
    let host = f.start();
    let initial = alert(&host);
    let old = button(Owner::Alert(initial.id), &initial.views, 1);
    // 同一条旧点击只有强提醒的 XL 排版留出了可见选项。
    for (mode, count) in [("small", "0"), ("xl", "1"), ("tiny", "1")] {
        send_event(&host, "notice", mode);
        alert(&host);
        assert!(host.route(old.clone()));
        send_event(&host, "notice", "report");
        assert_eq!(activity(&host).id.id.as_ref(), count, "{mode}");
    }
}

#[test]
fn a_bad_timed_update_keeps_the_clock_and_the_next_sample_recovers() {
    let f = Fixture::new();
    f.plugin("coach", r#"
        local ui = island.ui
        local act = island.activity {
            state = {clock = island.clock {position_ms=1000, rate=2}, sample=0.3},
            view = function(s)
                local p = s.clock:progress(0, 60000)
                return {compact = {
                    leading = ui.text({{text="stretch and breathe", progress=p}}, {
                        key="note", frame={w=80}, scroll={progress=p, speed=s.invalid},
                    }),
                    trailing = ui.waveform({0, s.sample}, {key="level", progress=p, transition="none"}),
                }}
            end,
        }
        island.on("fail", function()
            act.state.clock:at(0, function() act:set {invalid=32} end)
        end)
        island.on("refresh", function()
            act:set {sample=0.7}
        end)
    "#);
    let mut host = f.start();
    let first = activity(&host);
    send_event(&host, "coach", "fail");
    assert_eq!(alert(&host).channel.as_ref(), HOST_ALERT_CHANNEL);
    send_event(&host, "coach", "refresh");
    let updated = activity(&host);
    assert_eq!(first.views.compact_leading, updated.views.compact_leading);
    let ViewKind::Series(previous) = first.views.compact_trailing.unwrap().kind else {
        unreachable!()
    };
    let ViewKind::Series(series) = updated.views.compact_trailing.unwrap().kind else {
        unreachable!()
    };
    assert_eq!(previous.progress, series.progress);
    assert_eq!(&*series.samples, &[0., 0.7]);
    let ViewKind::Text(t) = first.views.compact_leading.unwrap().kind else {
        unreachable!()
    };
    assert!(series.binding.is_some());
    assert_eq!(t.spans[0].progress, series.binding);
    assert_eq!(
        t.scroll,
        series.binding.map(island_core::view::TextScroll::Progress)
    );
    assert_eq!(host.unload("coach"), UnloadResult::Exited);
}

#[test]
fn a_failed_view_reports_one_host_alert_and_the_next_click_can_publish() {
    let f = Fixture::new();
    f.plugin(
        "recover",
        r#"
        local act
        local attempts = 0
        act = island.activity {
            state = {value = 41},
            view = function(s)
                if s.fail == "canvas" then
                    island.ui.canvas(8, 8, function(g)
                        g:clip(1, 1, 6, 6, function(g)
                            g:arc(4, 4, 3, 0, 180)
                            error("view failed")
                        end)
                    end)
                end
                return {expanded = {
                    center = island.ui.text({{text = tostring(s.value), highlight = s.fail and "bad" or true}}),
                    bottom = island.ui.button(island.ui.text("try"), function()
                        attempts = attempts + 1
                        if attempts == 1 then error("boom")
                        elseif attempts == 2 then act:set {fail = "canvas"}
                        elseif attempts == 3 then act:set {fail = "text"}
                        else act:set {value = act.state.value + 1} end
                    end),
                }}
            end,
        }
    "#,
    );
    let host = f.start();
    let initial = activity(&host);
    let click = button(Owner::Activity(initial.id.clone()), &initial.views, 0);
    assert!(host.route(click.clone()));
    let error = alert(&host);
    assert_eq!(
        (&*error.id.plugin, &*error.channel),
        (HOST_ALERT_CHANNEL, HOST_ALERT_CHANNEL)
    );
    assert!(text(&error.views.expanded.center).contains("boom"));
    assert!(host.route(click.clone()));
    assert!(host.route(click.clone()));
    assert!(host.route(click));
    let recovered = activity(&host);
    assert_eq!(recovered.id, initial.id);
    assert_eq!(text(&recovered.views.expanded.center), "42");
    assert!(host.try_recv().is_none());
}

#[test]
fn canvas_hover_coalesces_slow_plugin_backpressure_recovers_from_errors_and_denies_settings() {
    use island_core::stage::CanvasHover;

    let entered = Gate::new();
    let release = Gate::new();
    let f = Fixture::new();
    f.plugin_with_header(
        "hover",
        "==Channels==\npeek={kind='alert', level='peek'}\nurgent={kind='alert', level='prominent'}\nnormal={kind='alert'}\n==/Channels==\n",
        &format!(
            r#"
        local ffi = require "ffi"
        ffi.cdef [[
            int SetEvent(void*);
            unsigned long WaitForSingleObject(void*, unsigned long);
        ]]
        local entered = ffi.cast("void*", {entered}ULL)
        local release = ffi.cast("void*", {release}ULL)
        local ui = island.ui
        local log, fail = {{}}, true
        local act
        local function record(tag)
            return function(...)
                assert(select('#', ...) == 2)
                local x, y = ...
                island.open_settings()
                local entry = x and string.format("%s:%.2f,%.2f", tag, x, y) or (tag .. ":nil")
                log[#log + 1] = entry
                if tag == "a" and fail then
                    fail = false
                    error("hover boom")
                end
                if tag == "a" then
                    act:set {{cursor = x or false, off = not x}}
                end
            end
        end
        local function bar(key, cb)
            return ui.canvas(40, 16, function(g) g:rect(0, 0, 40, 16) end, {{
                key = key, transition = "none", on_hover = cb,
            }})
        end
        act = island.activity {{
            state = {{cursor = false, off = false}},
            view = function(s)
                return {{
                    compact = {{leading = bar("compact", record("c"))}},
                    expanded = {{
                        center = ui.text(s.cursor and string.format("%.2f", s.cursor) or "idle"),
                        bottom = ui.hstack {{
                            bar("a", not s.off and record("a") or nil),
                            bar("b", record("b")),
                        }},
                    }},
                }}
            end,
        }}
        island.alert {{
            id = "peek",
            channel = "peek",
            view = {{
                compact = {{leading = bar("peek", record("p"))}},
                expanded = {{center = ui.text("alert")}},
            }},
        }}
        local urgent = island.alert {{
            id = "urgent",
            channel = "urgent",
            view = {{
                compact = {{leading = ui.text("urgent")}},
                expanded = {{size = "s", center = ui.text("urgent"), bottom = bar("urgent", record("u"))}},
            }},
        }}
        island.on("downgrade_normal", function() urgent:update {{channel = "normal"}} end)
        island.on("downgrade_peek", function() urgent:update {{channel = "peek"}} end)
        assert(not pcall(island.transient, {{
            view = {{
                compact = {{leading = bar("trans", record("t"))}},
                expanded = {{center = ui.text("trans")}},
            }},
        }}))
        island.transient {{
            view = {{
                compact = {{leading = ui.text("trans")}},
                expanded = {{bottom = bar("trans", record("t"))}},
            }},
        }}
        island.on("block", function()
            assert(ffi.C.SetEvent(entered) ~= 0)
            assert(ffi.C.WaitForSingleObject(release, 5000) == 0)
        end)
        island.on("report", function()
            island.activity {{id = "report", view = function()
                return {{expanded = {{center = ui.text(table.concat(log, "|"))}}}}
            end}}
        end)
        "#,
            entered = entered.raw(),
            release = release.raw(),
        ),
    );
    let mut host = f.start();
    let rx = host_actions(&host);
    let act = activity(&host);
    let peek = alert(&host);
    let urgent = alert(&host);
    let trans = transient(&host);

    let expanded = layout::expanded(&act.views, act.views.expanded.size, 1280., &Monospace);
    let canvases: Vec<_> = expanded
        .primitives
        .iter()
        .filter(|p| p.path.slot == layout::Slot::Bottom)
        .collect();
    let (canvas_a, canvas_b) = (canvases[0], canvases[1]);
    let hover = |owner: &Owner, p: &layout::Primitive, point| {
        StageEvent::CanvasHover(CanvasHover {
            owner: owner.clone(),
            node: p.id.clone(),
            path: p.path.clone(),
            point,
        })
    };
    let owner = Owner::Activity(act.id.clone());

    // 阻塞插件线程期间连续灌入多帧悬停坐标，每幅画布只保留最新状态。
    send_event(&host, "hover", "block");
    entered.wait();
    for i in 1..=32 {
        assert!(host.route(hover(&owner, canvas_a, Some((i as f32 / 32. * 0.75, 0.25)))));
    }
    for i in 1..=16 {
        assert!(host.route(hover(&owner, canvas_b, Some((i as f32 / 16., 0.5)))));
    }
    assert!(host.route(hover(&owner, canvas_b, None)));
    let mut stale = hover(&owner, canvas_a, Some((0.1, 0.1)));
    if let StageEvent::CanvasHover(h) = &mut stale {
        h.path.generation += 1;
    }
    assert!(host.route(stale));
    release.open();

    // 首次回调报错只发一条宿主诊断提醒，VM 随后继续消费最新事件并恢复更新。
    let diag = alert(&host);
    assert_eq!(diag.channel.as_ref(), HOST_ALERT_CHANNEL);
    assert!(text(&diag.views.expanded.center).contains("hover boom"));

    assert!(host.route(hover(&owner, canvas_a, Some((0.5, 0.5)))));
    let hovered = activity(&host);
    assert_eq!(hovered.id, act.id);
    assert_eq!(text(&hovered.views.expanded.center), "0.50");
    assert!(host.route(hover(&owner, canvas_a, None)));
    let updated = activity(&host);
    assert_eq!(updated.id, act.id);
    assert_eq!(text(&updated.views.expanded.center), "idle");
    // 移除 on_hover 后的迟到坐标不再触发旧闭包。
    assert!(host.route(hover(&owner, canvas_a, Some((0.9, 0.9)))));

    let peek_layout = layout::compact(
        &peek.views,
        500.,
        layout::CompactKind::Single,
        None,
        &Monospace,
    );
    assert!(host.route(hover(
        &Owner::Alert(peek.id),
        &peek_layout.primitives[0],
        Some((0.2, 0.8))
    )));
    // 强提醒按 XL 展开 bottom 画布；热降级到 S 或 peek 后屏蔽迟到命中，但仍放行 nil 退出清理。
    let urgent_layout = layout::expanded(
        &urgent.views,
        island_core::activity::ExpandedSize::Xl,
        1280.,
        &Monospace,
    );
    let urgent_canvas = urgent_layout
        .primitives
        .iter()
        .find(|p| p.path.slot == layout::Slot::Bottom)
        .unwrap();
    let urgent_owner = Owner::Alert(urgent.id.clone());
    assert!(host.route(hover(&urgent_owner, urgent_canvas, Some((0.3, 0.7)))));
    send_event(&host, "hover", "downgrade_normal");
    assert_eq!(alert(&host).id, urgent.id);
    assert!(host.route(hover(&urgent_owner, urgent_canvas, Some((0.8, 0.8)))));
    assert!(host.route(hover(&urgent_owner, urgent_canvas, None)));
    send_event(&host, "hover", "downgrade_peek");
    assert_eq!(alert(&host).id, urgent.id);
    assert!(host.route(hover(&urgent_owner, urgent_canvas, Some((0.6, 0.6)))));
    assert!(host.route(hover(&urgent_owner, urgent_canvas, None)));

    let trans_layout = layout::expanded(&trans.views, trans.views.expanded.size, 1280., &Monospace);
    assert!(host.route(hover(
        &Owner::Activity(trans.id),
        &trans_layout.primitives[0],
        Some((0.4, 0.6))
    )));

    send_event(&host, "hover", "report");
    let report = activity(&host);
    assert_eq!(
        text(&report.views.expanded.center),
        "a:0.75,0.25|b:nil|a:0.50,0.50|a:nil|p:0.20,0.80|u:0.30,0.70|u:nil|u:nil|t:0.40,0.60"
    );
    assert!(rx.try_recv().is_err());
    assert_eq!(host.unload("hover"), UnloadResult::Exited);
}
