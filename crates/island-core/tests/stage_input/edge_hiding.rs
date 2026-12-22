use super::*;
use island_core::{
    AutoHideDelay, DockEdge,
    activity::Presentation::{Compact, Expanded},
    geometry::Taskbar,
    stage::NavigationKey as Key,
};

fn hidden_edges() -> Host {
    let mut h = Host::new(false);
    h.stage.set_taskbars(vec![Taskbar {
        bounds: Rect::new(-320., 1032., 1920., 48.),
        left: -190.0..-6.,
        right: 1146.0..1330.,
    }]);
    h.input(restore(
        id("side"),
        Placement {
            edge: Some(DockEdge::Left),
            ..Placement::clamped(0., 0.5)
        },
    ));
    h.input(restore(id("tray"), Placement::on_taskbar(None, 1.)));
    h.input(restore(id("free"), Placement::clamped(0.5, 0.5)));
    // 同插件的分组中，任务栏优先于后发布的自由停放项；Dock 不参与比较。
    for (name, priority) in [("dock", 3), ("side", 1), ("tray", 2), ("free", 1)] {
        h.upsert(snapshot(name, priority));
    }
    h.ticks(180);
    h.input(Input::AutoHideDock(true));
    h.ticks(720);
    h
}

#[test]
fn edge_and_taskbar_fold_but_only_the_hovered_bar_reveals() {
    let mut h = hidden_edges();
    let side = BlobId::Anchor(h.anchor("side"));
    let tray = BlobId::Anchor(h.anchor("tray"));
    let left = h.blob(&side).contour.rect();
    near(h.blob(&side).contour.flat_edge, -1.);
    near(left.x, viewport().work.x);
    near(left.width, 8.);
    near(left.height, 64.);
    let slot = h.blob(&tray).taskbar_slot.unwrap();
    let bar = h.blob(&tray).contour.rect();
    near(h.blob(&tray).contour.flat_edge, 1.);
    near(bar.right(), slot.right());
    near(bar.bottom(), slot.bottom());
    near(bar.width, 64.);
    near(bar.height, 8.);
    assert_eq!(h.stage.presentation(&id("free")), Some(Compact));
    assert_eq!(h.stage.next_deadline(), None);

    // 跨过 200 ms 停稳门槛，按布局目标判断唤出，不依赖弹簧帧数。
    h.input(Input::Move(bar.midpoint()));
    h.now += Duration::from_millis(150);
    h.stage.expire(h.now);
    assert_eq!(h.stage.presentation(&id("tray")), None);
    h.now += Duration::from_millis(100);
    h.stage.expire(h.now);
    assert_eq!(h.stage.presentation(&id("tray")), Some(Compact));
    h.ticks(180);
    assert_eq!(h.blob(&side).contour.rect(), left);
    near(h.blob(&DOCK).contour.rect().height, 8.);
    h.input(Input::Move(h.segment_center("tray")));
    h.ticks(720);
    near(h.blob(&tray).contour.rect().height, 34.);
    h.input(Input::Leave);
    let due = h.now + Duration::from_secs(3);
    assert_eq!(h.stage.next_deadline(), Some(due));
    h.ticks(720);
    assert_eq!(h.blob(&tray).contour.rect(), bar);
    assert_eq!(h.stage.next_deadline(), None);
    assert_eq!(h.ticks(60), 0);

    h.input(Input::AutoHideDock(false));
    h.ticks(180);
    near(h.blob(&side).contour.rect().width, 34.);
    near(h.blob(&tray).contour.rect().height, 34.);
}

#[test]
fn immediate_hide_gives_a_stationary_pointer_one_chance_to_enter_on_every_edge() {
    use DockEdge::*;
    for edge in [Top, Right, Bottom, Left] {
        let mut h = Host::new(true);
        h.input(restore(
            id("edge"),
            Placement {
                edge: Some(edge),
                ..Placement::clamped(0.25, 0.5)
            },
        ));
        h.upsert(snapshot("edge", 1));
        h.input(Input::AutoHideDelay(AutoHideDelay::from_secs(0).unwrap()));
        h.input(Input::AutoHideDock(true));
        h.ticks(240);
        let blob = BlobId::Anchor(h.anchor("edge"));
        let contour = h.blob(&blob).contour;
        let bar = contour.rect();
        let work = viewport().work;
        match edge {
            Top => near(bar.y, work.y),
            Right => near(bar.right(), work.right()),
            Bottom => near(bar.bottom(), work.bottom()),
            Left => near(bar.x, work.x),
        }
        let flat = if matches!(edge, Top | Left) { -1. } else { 1. };
        near(contour.flat_edge, flat);
        h.input(Input::Move(bar.midpoint()));
        h.ticks(180);
        assert!(h.stage.presentation(&id("edge")).is_some());
        let due = h.stage.next_deadline().unwrap();
        h.input(Input::Leave);
        h.input(Input::Move(bar.midpoint()));
        assert_eq!(h.stage.next_deadline(), Some(due));
        h.ticks(720);
        assert_eq!(h.blob(&blob).contour.rect(), bar);
        assert_eq!(h.stage.next_deadline(), None);
        assert_eq!(h.ticks(60), 0);
    }
}

#[test]
fn alert_reveals_only_the_plugins_top_detached_anchor_and_restarts_its_hide_delay() {
    let mut h = hidden_edges();
    let tray = h.anchor("tray");
    h.input(Input::AutoHideDelay(AutoHideDelay::from_secs(2).unwrap()));
    h.input(alert("notice", "alert"));
    let until = h.stage.arbiter().next_deadline().unwrap();
    h.ticks(180);
    assert_eq!(
        h.stage.arbiter().decision().expanded(tray),
        Some(&Owner::Alert(id("notice")))
    );
    near(h.blob(&BlobId::Anchor(tray)).contour.rect().height, 34.);
    assert_eq!(h.stage.presentation(&id("dock")), None);
    assert_eq!(h.stage.presentation(&id("side")), None);
    assert_eq!(h.stage.next_deadline(), Some(until));

    h.now = until;
    h.stage.expire(h.now);
    h.ticks(180);
    assert!(h.stage.arbiter().decision().expanded(tray).is_none());
    assert_eq!(h.stage.presentation(&id("tray")), Some(Compact));
    let due = until + Duration::from_secs(2);
    assert_eq!(h.stage.next_deadline(), Some(due));
    h.ticks(720);
    near(h.blob(&BlobId::Anchor(tray)).contour.rect().height, 8.);
    assert_eq!(h.stage.next_deadline(), None);
}

#[test]
fn only_live_members_can_draw_their_plugins_alert_to_a_shared_bar() {
    let mut h = Host::new(false);
    let other = other_snapshot("side", 100);
    let peer = other.id.clone();
    h.input(Input::Restore(DetachedGroup {
        members: vec![id("side"), peer.clone()],
        placement: Placement {
            edge: Some(DockEdge::Left),
            ..Placement::clamped(0., 0.5)
        },
    }));
    h.upsert(other);
    h.upsert(snapshot("dock", 2));
    h.input(Input::AutoHideDock(true));
    h.ticks(720);
    let side = h.stage.anchor_for(&peer).unwrap();
    let bar = h.blob(&BlobId::Anchor(side)).contour.rect();
    near(bar.width, 8.);
    near(h.blob(&DOCK).contour.rect().height, 8.);

    // 同组另一个插件的同名活动仍在发布，不能代替本插件承接提醒。
    let notice = Owner::Alert(id("notice"));
    let due = h.now + island_core::activity::BANNER_DURATION;
    h.input(alert("notice", "alert"));
    let check = |h: &mut Host, anchor| {
        h.ticks(120);
        let arbiter = h.stage.arbiter();
        assert!(arbiter.decision().expansions().eq([(anchor, &notice)]));
        let card = h.blob(&BlobId::Expanded(anchor));
        assert_eq!(card.owner.as_ref(), Some(&notice));
        assert_eq!(arbiter.next_deadline(), Some(due));
    };
    check(&mut h, Anchor::Dock);
    assert_eq!(h.blob(&BlobId::Anchor(side)).contour.rect(), bar);
    h.upsert(snapshot("side", 1));
    check(&mut h, side);
    near(h.blob(&BlobId::Anchor(side)).contour.rect().width, 34.);
    h.input(Input::Command(HostCommand::End(id("side"))));
    check(&mut h, Anchor::Dock);
    h.now = due;
    h.stage.expire(due);
    assert!(h.stage.drain_events().eq([StageEvent::AlertEnded(
        id("notice"),
        0,
        AlertEndReason::Timeout
    )]));
    h.ticks(720);
    h.upsert(snapshot("side", 1));
    h.ticks(180);
    assert!(!h.stage.arbiter().decision().any_expanded());
    assert_eq!(h.blob(&BlobId::Anchor(side)).contour.rect(), bar);
    near(h.blob(&DOCK).contour.rect().height, 8.);
    assert_eq!(h.stage.next_deadline(), None);
    assert!(h.stage.drain_events().next().is_none());
}

#[test]
fn waking_the_dock_keeps_the_other_bars_scroll_position() {
    use island_core::view::{ScrollMode, TextScroll, ViewKind};

    let mut h = Host::new(false);
    h.input(restore(
        id("notes"),
        Placement {
            edge: Some(DockEdge::Bottom),
            ..Placement::clamped(0.25, 1.)
        },
    ));
    let mut notes = snapshot("notes", 1);
    let mut line = View::text("0123456789abcdefghijklmno", TextStyle::Title).frame(Some(80.), None);
    let ViewKind::Text(text) = &mut line.kind else {
        unreachable!()
    };
    text.scroll = Some(TextScroll::Auto {
        mode: ScrollMode::Once,
        speed: 32.,
        duration_ms: Some(1000),
        delay_ms: 0,
        end_delay_ms: 0,
        gap: 0.,
    });
    notes.views.compact_leading = Some(line);
    h.upsert(notes);
    h.upsert(snapshot("dock", 1));
    let offset = |h: &Host| {
        let mut offset = None;
        h.stage.draw_commands(|c| offset = offset.or(c.text_offset));
        offset
    };
    h.ticks(240);
    let end = offset(&h).unwrap();
    assert!(end > 0.);
    h.input(Input::AutoHideDock(true));
    h.ticks(720);
    h.input(Input::BeginNavigation);
    assert_eq!(h.stage.focus_anchor(), Some(Anchor::Dock));
    assert_eq!(h.stage.presentation(&id("dock")), Some(Compact));
    assert_eq!(h.stage.presentation(&id("notes")), None);
    let bar = h.blob(&BlobId::Anchor(h.anchor("notes"))).contour.rect();
    near(bar.bottom(), viewport().work.bottom());
    h.input(Input::Move(bar.midpoint()));
    h.now += Duration::from_millis(200);
    h.stage.expire(h.now);
    h.ticks(55);
    // 停稳唤出后尚不足滚完一轮，仍应显示之前的末尾。
    assert_eq!(offset(&h), Some(end));
}

#[test]
fn shortcut_wakes_only_the_target_and_waits_for_pointer_entry() {
    for target in ["dock", "side", "tray"] {
        let mut h = hidden_edges();
        h.input(Input::OpenActivity(id(target), true));
        h.ticks(180);
        for name in ["dock", "side", "tray"] {
            let want = (name == target).then_some(Expanded);
            assert_eq!(h.stage.presentation(&id(name)), want, "{target} → {name}");
        }
        assert_eq!(h.stage.next_deadline(), None);
        assert_eq!(h.ticks(60), 0);

        // 切入当前展开体及其菜单时，别组仍应留在黑条，不能产生新的移出计时。
        h.input(Input::BeginNavigation);
        assert_eq!(h.stage.focus_anchor(), Some(h.anchor(target)));
        h.input(Input::Key(Key::ContextMenu));
        assert!(h.stage.menu_open());
        for name in ["dock", "side", "tray"] {
            let want = (name == target).then_some(Expanded);
            assert_eq!(h.stage.presentation(&id(name)), want);
        }
        assert_eq!(h.stage.next_deadline(), None);
    }
}

#[test]
fn cycling_controls_and_crossing_islands_preserve_other_bars_and_deadlines() {
    let mut h = hidden_edges();
    let mut dock = snapshot("dock", 1);
    dock.views.expanded.center = Some(View::hstack(
        6.,
        vec![
            View::button(View::symbol("Play")).key("play"),
            View::button(View::symbol("Next")).key("next"),
        ],
    ));
    h.upsert(dock);
    h.input(Input::OpenActivity(id("dock"), true));
    h.ticks(180);
    h.input(Input::BeginNavigation);
    let first = h.stage.focus_ring().unwrap().contour.center;
    h.input(Input::Key(Key::Tab));
    assert!(h.stage.focus_ring().unwrap().contour.center.x > first.x);
    h.input(Input::Key(Key::BackTab));
    assert_eq!(h.stage.focus_ring().unwrap().contour.center, first);
    h.input(Input::Key(Key::Right));
    assert_eq!(h.stage.focus_anchor(), Some(Anchor::Dock));
    assert_eq!(h.stage.presentation(&id("side")), None);
    assert_eq!(h.stage.presentation(&id("tray")), None);
    assert_eq!(h.stage.next_deadline(), None);

    h.input(Input::Key(Key::Tab));
    assert_eq!(h.stage.focus_anchor(), Some(h.anchor("side")));
    assert!(h.stage.presentation(&id("side")).is_some());
    assert_eq!(h.stage.presentation(&id("tray")), None);
    h.input(Input::Key(Key::BackTab));
    let due = h.now + Duration::from_secs(3);
    h.ticks(120);
    // 反向越过首个按钮、自由胶囊，直到真正选中任务栏才唤出它。
    h.input(Input::Key(Key::Left));
    h.input(Input::Key(Key::BackTab));
    assert_eq!(h.stage.focus_anchor(), Some(h.anchor("free")));
    assert_eq!(h.stage.presentation(&id("tray")), None);
    h.input(Input::Key(Key::Left));
    assert_eq!(h.stage.focus_anchor(), Some(h.anchor("tray")));
    h.ticks(180);
    assert_eq!(h.stage.next_deadline(), Some(due));
    h.stage.expire(due);
    assert_eq!(h.stage.presentation(&id("side")), None);
    assert_eq!(h.stage.presentation(&id("tray")), Some(Compact));
}

#[test]
fn entering_a_folded_group_resolves_the_first_or_last_real_segment() {
    for key in [Key::Tab, Key::Right, Key::BackTab, Key::Left] {
        let mut h = hidden_edges();
        h.input(Input::Restore(DetachedGroup {
            members: ["first", "last"].map(id).into(),
            placement: Placement {
                edge: Some(DockEdge::Bottom),
                ..Placement::clamped(0.25, 1.)
            },
        }));
        h.upsert(snapshot("first", 2));
        h.upsert(snapshot("last", 1));
        h.ticks(720);
        let reverse = matches!(key, Key::BackTab | Key::Left);
        if !reverse {
            h.input(Input::OpenActivity(id("free"), true));
        }
        h.input(Input::BeginNavigation);
        assert_eq!(h.stage.presentation(&id("first")), None);
        h.input(Input::Key(key));
        let group = h.anchor("first");
        assert_eq!(h.stage.focus_anchor(), Some(group));
        assert_eq!(h.stage.presentation(&id("side")), None);
        assert_eq!(h.stage.presentation(&id("tray")), None);
        h.ticks(180);
        h.input(Input::Key(Key::Enter));
        let expected = if reverse { "last" } else { "first" };
        assert_eq!(
            h.stage.arbiter().decision().expanded(group),
            Some(&Owner::Activity(id(expected))),
            "{key:?}"
        );
    }
}

#[test]
fn a_folded_dock_without_residents_keeps_idle_last_unless_it_can_summon() {
    for summon in [false, true] {
        let mut h = hidden_edges();
        h.input(Input::Command(HostCommand::End(id("dock"))));
        if summon {
            h.input(Input::Configure("test".into(), manual_policy()));
            let mut manual = snapshot("manual", 1);
            manual.channel = "manual".into();
            h.upsert(manual);
        }
        h.ticks(180);
        assert!(h.stage.can_navigate());
        assert!(h.stage.arbiter().decision().dock.is_empty());
        h.input(Input::BeginNavigation);
        if summon {
            assert_eq!(h.stage.presentation(&id("manual")), Some(Compact));
            assert_eq!(h.stage.presentation(&id("side")), None);
        } else {
            assert_eq!(h.stage.focus_anchor(), Some(h.anchor("side")));
            h.input(Input::Key(Key::BackTab));
            assert!(h.stage.arbiter().decision().dock.is_empty());
        }
        assert_eq!(h.stage.focus_anchor(), Some(Anchor::Dock));
        assert_eq!(h.stage.presentation(&id("tray")), None);
        h.ticks(180);
        assert!(h.blob(&DOCK).contour.rect().height > 8.);
    }
}

#[test]
fn fullscreen_navigation_stays_on_the_permitted_alert() {
    let mut h = hidden_edges();
    let tray = h.anchor("tray");
    regressions::enable_prominent(&mut h);
    h.input(Input::Foreground(Foreground::Fullscreen));
    h.ticks(180);
    assert!(!h.stage.can_navigate());
    h.input(alert("call", "urgent"));
    h.ticks(180);
    h.input(Input::BeginNavigation);
    for key in [Key::Tab, Key::BackTab, Key::Right, Key::Left] {
        h.input(Input::Key(key));
        assert_eq!(h.stage.focus_anchor(), Some(tray));
        assert_eq!(
            h.stage.focus_ring().unwrap().outline_of,
            Some(BlobId::Expanded(tray))
        );
        assert!(h.stage.frame().blobs.iter().all(|b| *b.id.anchor() == tray));
    }
}
