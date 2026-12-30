use super::*;
use island_core::{
    DockEdge, DockPosition, MinimalThreshold,
    activity::Presentation,
    geometry::Taskbar,
    stage::{HidePolicy, MenuAction, NavigationKey},
};

fn dock_drop(h: &mut Host) -> DockPosition {
    let mut events = h.stage.drain_events();
    let Some(StageEvent::Menu(MenuAction::DockPosition(position))) = events.next() else {
        panic!("Dock 松手应保存停靠位置");
    };
    assert!(events.next().is_none());
    position
}

fn vertical(name: &str, priority: u8) -> ActivitySnapshot {
    let mut s = snapshot(name, priority);
    s.views.compact_vertical = Some(View::vstack(
        4.,
        vec![
            View::symbol("Timer").key("timer"),
            View::text("25", TextStyle::Metric),
        ],
    ));
    s
}

fn short_side() -> Host {
    let mut h = Host::new(true);
    let work = Rect::new(0., 0., 800., 240.);
    h.input(Input::Viewport(Viewport {
        monitor: work,
        work,
    }));
    h.input(Input::DockPosition(DockPosition::RightCenter));
    h
}

#[test]
fn side_overflow_stays_reachable_when_focus_leaves_the_expanded_slot() {
    let mut h = short_side();
    for (name, priority) in [("first", 3), ("second", 2), ("last", 1)] {
        let mut s = snapshot(name, priority);
        s.views.compact_vertical = Some(View::symbol("Timer").frame(None, Some(128.)));
        s.views.minimal = None;
        h.upsert(s);
    }
    h.ticks(180);
    h.click(h.segment_center("first"));
    h.ticks(180);
    h.input(Input::Wheel {
        point: h.segment_center("first"),
        delta: 120,
    });
    h.ticks(180);
    let more = h.stage.segments(&DOCK).last().unwrap();
    assert_eq!(more.kind, SegmentKind::Overflow(1));
    let dock = h.blob(&DOCK).contour.rect();
    assert!(dock.y >= 8. && dock.bottom() <= 232., "{dock:?}");
    assert_eq!(
        h.stage
            .hit_test(more.rect.midpoint())
            .unwrap()
            .owner
            .as_ref(),
        Some(more.owner)
    );
}

#[test]
fn xl_reflows_after_tearing_off_a_side_dock_and_returning_without_an_upsert() {
    let mut h = short_side();
    let mut s = vertical("timer", 1);
    s.views.expanded.size = island_core::activity::ExpandedSize::Xl;
    h.upsert(s);
    let open = |h: &mut Host| {
        h.ticks(180);
        h.click(h.segment_center("timer"));
        h.ticks(180);
        h.blob(&BlobId::Expanded(h.anchor("timer"))).contour.rect()
    };
    near(open(&mut h).height, 224.);
    h.input(Input::OutsideDown);
    h.ticks(180);
    h.input(left_down(h.segment_center("timer")));
    h.input(Input::Up(Point::new(400., 120.)));
    let card = open(&mut h);
    near(card.height, 184.);
    near(
        h.detached().next().unwrap().contour.rect().y,
        card.bottom() + 6.,
    );
    h.input(Input::ReturnMembers(vec![id("timer")]));
    near(open(&mut h).height, 224.);
}

#[test]
fn a_vertical_snapshot_falling_back_to_minimal_waits_for_a_real_dwell() {
    let mut h = short_side();
    h.upsert(vertical("timer", 1));
    h.ticks(180);
    let p = h.segment_center("timer");
    h.input(Input::Move(p));
    h.ticks(15);
    h.upsert(snapshot("timer", 1));
    h.ticks(180);
    assert_eq!(
        h.stage.presentation(&id("timer")),
        Some(Presentation::Minimal)
    );
    assert!(h.stage.reading_owners().next().is_none());
    h.input(Input::Move(Point::new(p.x + 1., p.y)));
    h.now += Duration::from_millis(299);
    h.stage.expire(h.now);
    assert!(h.stage.reading_owners().next().is_none());
    h.now += Duration::from_millis(1);
    h.stage.expire(h.now);
    assert!(h.stage.reading_owners().eq([&Owner::Activity(id("timer"))]));
}

#[test]
fn dismissing_a_side_readout_does_not_cancel_a_pending_command() {
    let mut h = Host::new(false);
    h.input(Input::DockPosition(DockPosition::LeftCenter));
    h.upsert(snapshot("minimal", 2));
    h.ticks(180);
    h.input(Input::Move(h.segment_center("minimal")));
    h.ticks(180);
    near(h.blob(&CARD).contour.rect().height, 34.);
    let serial = h.stage.next_interaction();
    h.input(Input::Leave);
    h.ticks(180);
    assert!(h.stage.reading_owners().next().is_none());
    assert!(h.stage.take_expansion(serial));
}

#[test]
fn side_readouts_keep_compact_shapes_until_expansion_and_through_retirement() {
    use island_core::{geometry::Polygon, theme::Theme};

    // 上下相反的凹口；探针远离液桥，且都在回退圆角框内。
    let notch = |edge: f32| {
        Polygon::new(vec![
            Point::new(0., edge),
            Point::new(0.5, if edge == 0. { 0.35 } else { 0.65 }),
            Point::new(1., edge),
            Point::new(1., 1. - edge),
            Point::new(0., 1. - edge),
        ])
        .unwrap()
    };
    let check = |h: &mut Host, shape: &Polygon, edge: f32| {
        let b = h.blob(&CARD);
        assert_eq!(b.shape.as_ref(), Some(shape));
        let r = b.contour.rect();
        let at = |v| Point::new(r.midpoint().x, r.y + v * r.height);
        let cut = at(0.2 + 0.6 * edge);
        let keep = at(0.8 - 0.6 * edge);
        for (p, inside) in [(cut, false), (keep, true)] {
            near(b.sdf(p), shape.sdf(b.contour, p));
            assert_eq!(h.stage.frame().hit(p).map(|b| b.id), inside.then_some(CARD));
            assert_eq!(h.stage.hit_test(p).map(|v| v.blob), inside.then_some(CARD));
        }
        h.stage.set_theme_shader_active(false);
        assert_eq!(h.stage.hit_test(cut).unwrap().blob, CARD);
        h.stage.set_theme_shader_active(true);
        assert!(h.stage.hit_test(cut).is_none());
        keep
    };
    let retire = |h: &mut Host, shape: &Polygon| {
        assert!(h.stage.theme_motion(CARD).retiring);
        h.stage.set_theme_shader_active(false);
        h.tick();
        assert!(h.blob(&CARD).shape.is_none());
        h.stage.set_theme_shader_active(true);
        for _ in 0..180 {
            if let Some(b) = h.stage.frame().blobs.iter().find(|b| b.id == CARD) {
                assert_eq!(b.shape.as_ref(), Some(shape));
                assert!(!b.interactive);
            }
            h.tick();
        }
        assert!(h.stage.frame().blobs.iter().all(|b| b.id != CARD));
    };
    for pos in [DockPosition::LeftCenter, DockPosition::RightCenter] {
        for reduced in [false, true] {
            for edge in [0., 1.] {
                let mut h = Host::new(reduced);
                h.input(Input::DockPosition(pos));
                h.input(with_peek(PluginPolicy::default()));
                let compact = notch(edge);
                let expanded = notch(1. - edge);
                let theme = Theme {
                    shape: Some(compact.clone()),
                    expanded_shape: Some(expanded.clone()),
                    ..Default::default()
                };
                h.input(Input::Theme(Some(theme.into())));
                h.upsert(snapshot("minimal", 1));
                h.ticks(180);
                h.input(alert("peek", "brief"));
                h.ticks(180);
                assert_eq!(h.blob(&CARD).owner, Some(Owner::Alert(id("peek"))));
                let keep = check(&mut h, &compact, edge);
                h.click(keep);
                retire(&mut h, &compact);

                h.input(Input::Move(h.segment_center("minimal")));
                h.ticks(180);
                let item = id("minimal");
                assert_eq!(h.stage.presentation(&item), Some(Presentation::Compact));
                let keep = check(&mut h, &compact, edge);
                h.click(keep);
                h.ticks(180);
                assert_eq!(h.stage.presentation(&item), Some(Presentation::Expanded));
                check(&mut h, &expanded, 1. - edge);
                h.input(Input::OutsideDown);
                retire(&mut h, &expanded);
            }
        }
    }
}

#[test]
fn side_fallback_readout_and_expansion_keep_the_other_slots_still() {
    for (pos, reduced) in [
        (DockPosition::LeftCenter, false),
        (DockPosition::RightCenter, true),
    ] {
        let mut h = Host::new(reduced);
        h.input(Input::DockPosition(pos));
        h.upsert(vertical("timer", 3));
        h.upsert(snapshot("minimal", 2));
        let mut icon = snapshot("icon", 1);
        icon.views.minimal = None;
        icon.views.plugin_icon = Some(View::symbol("Music").key("plugin"));
        h.upsert(icon);
        h.ticks(180);
        let dock = h.blob(&DOCK).contour.rect();
        near(dock.width, 34.);
        let top = h.segment_center("timer");
        let mid = h.segment_center("minimal");
        let bottom = h.segment_center("icon");
        assert!(top.y < mid.y && mid.y < bottom.y);
        assert_eq!(
            h.stage.presentation(&id("timer")),
            Some(Presentation::Compact)
        );
        assert_eq!(
            h.stage.presentation(&id("icon")),
            Some(Presentation::Minimal)
        );
        let mut slots = Vec::new();
        h.stage.draw_commands(|c| slots.push(c.path.slot));
        assert!(slots.contains(&Slot::CompactVertical));
        assert_eq!(slots.iter().filter(|&&s| s == Slot::Minimal).count(), 2);
        h.input(Input::Move(mid));
        h.ticks(180);
        let readout = h.blob(&CARD).contour.rect();
        assert_eq!(
            h.stage.presentation(&id("minimal")),
            Some(Presentation::Compact)
        );
        near(readout.height, 34.);
        near(readout.midpoint().y, mid.y);
        let inward = |r: Rect| {
            if pos == DockPosition::LeftCenter {
                near(r.x, dock.right() + 6.);
            } else {
                near(r.right(), dock.x - 6.);
            }
        };
        inward(readout);
        let sign = (readout.midpoint().x - mid.x).signum();
        for i in 1..=32 {
            h.stage
                .sample_pointer(Some(Point::new(mid.x + sign * i as f32, mid.y)), h.now);
            h.tick();
            assert!(
                h.stage
                    .reading_owners()
                    .eq([&Owner::Activity(id("minimal"))])
            );
        }
        h.input(Input::Move(readout.midpoint()));
        h.ticks(60);
        h.input(left_down(readout.midpoint()));
        h.upsert(vertical("timer", 3));
        h.input(Input::Up(readout.midpoint()));
        h.ticks(180);
        assert_eq!(
            h.stage.presentation(&id("minimal")),
            Some(Presentation::Expanded)
        );
        inward(h.blob(&CARD).contour.rect());
        near(h.segment_center("timer").y, top.y);
        near(h.segment_center("icon").y, bottom.y);
        assert_eq!(h.ticks(10), 0);
    }
}

#[test]
fn dock_whole_drag_saves_on_release_only_and_cancel_restores_idle() {
    let work = viewport().work;
    let mut h = Host::new(false);
    h.ticks(180);
    let start = h.center(Anchor::Dock);
    let right = Point::new(work.right() - 8., work.y + work.height * 0.35);
    let grab = |p: Point| Point::new(p.x + 4., p.y - 8.);
    let down = grab(start);
    h.input(Input::Down(down, Gesture::Right));
    // 首次自由预览和最后贴底的轮廓重合，不能停在中途的 150 DIP 处。
    for dy in [28., 150., 8.] {
        h.input(Input::Move(Point::new(down.x, work.bottom() - dy)));
    }
    h.ticks(90);
    near(h.center(Anchor::Dock).y, work.bottom() - 20.);
    h.input(Input::Move(right));
    h.ticks(180);
    assert!(h.stage.capturing() && h.stage.needs_escape());
    assert!(h.stage.drain_events().next().is_none());
    near(h.center(Anchor::Dock).x, work.right() - 8. - 12.);
    h.input(Input::CancelInteraction);
    h.ticks(180);
    assert!(!h.stage.capturing());
    near(h.center(Anchor::Dock).distance(start), 0.);
    h.input(Input::Down(start, Gesture::Right));
    h.input(Input::Up(right));
    h.ticks(180);
    let (edge, offset) = (DockEdge::Right, 3500);
    assert_eq!(dock_drop(&mut h), DockPosition::Custom { edge, offset });
    // 从竖排偏心抓取，首帧前松手也应按横排胶囊的实际中心停放。
    let target = Point::new(start.x, work.bottom() - 180.);
    h.input(Input::Down(grab(h.center(Anchor::Dock)), Gesture::AltLeft));
    h.input(Input::Up(grab(target)));
    h.ticks(180);
    assert_eq!(dock_drop(&mut h), DockPosition::Free { x: 5000, y: 8200 });
    assert_eq!(h.center(Anchor::Dock), target);
    assert!(!h.stage.menu_open());
    assert_eq!(h.detached().count(), 0);
    h.input(Input::Hidden(true));
    h.ticks(8);
    assert_eq!(h.center(Anchor::Dock), target);
}

// 落点在任务栏内、胶囊吸附框外，用来区分同侧排队和主动合体。
const LEFT_DROP: Point = Point::new(-270., 1050.);
const RIGHT_DROP: Point = Point::new(1500., 1050.);

fn taskbar(left_width: f32) -> Vec<Taskbar> {
    vec![Taskbar {
        bounds: Rect::new(-320., 1032., 1920., 48.),
        left: -190.0..(-190. + left_width),
        right: 1146.0..1330.,
    }]
}

fn drop_activity(h: &mut Host, name: &str, to: Point) {
    h.upsert(snapshot(name, 1));
    h.ticks(180);
    h.input(left_down(h.segment_center(name)));
    h.input(Input::Up(to));
    h.ticks(180);
}

fn parked(h: &Host, name: &str) -> bool {
    h.blob(&BlobId::Anchor(h.anchor(name)))
        .taskbar_slot
        .is_some()
}

fn crowded_taskbar(reduced: bool) -> Host {
    let mut h = Host::new(reduced);
    h.stage.set_taskbars(taskbar(184.));
    for name in ["one", "two", "three", "four", "five", "six", "seven"] {
        h.upsert(snapshot(name, 1));
    }
    h
}

#[test]
fn taskbar_preview_commit_cancellation_and_drag_out_are_distinct() {
    let mut h = Host::new(false);
    h.ticks(180);
    h.input(Input::Down(h.center(Anchor::Dock), Gesture::Right));
    h.input(Input::Move(LEFT_DROP));
    assert_eq!(h.stage.committed_dock_position(), DockPosition::TopCenter);
    assert!(h.stage.drain_events().next().is_none());
    // 松手早于首份测量，也必须记住侧别；只有实测通过才能进入任务栏。
    h.input(Input::Up(RIGHT_DROP));
    assert_eq!(dock_drop(&mut h), DockPosition::TaskbarRight);
    assert!(h.blob(&DOCK).contour.rect().bottom() < viewport().work.bottom());
    h.stage.set_taskbars(taskbar(510.));
    near(h.blob(&DOCK).contour.rect().right(), 1322.);
    h.input(Input::Down(h.center(Anchor::Dock), Gesture::AltLeft));
    h.input(Input::Move(LEFT_DROP));
    // 捕获中工作区改变，指针未再移动也要释放旧空隙、恢复预览。
    let mut resized = viewport();
    resized.work.height -= 16.;
    h.input(Input::Viewport(resized));
    assert!(h.blob(&DOCK).contour.rect().bottom() <= resized.work.bottom());
    h.input(Input::Viewport(viewport()));
    near(h.blob(&DOCK).contour.rect().x, -182.);
    h.input(Input::Key(NavigationKey::Escape));
    near(h.blob(&DOCK).contour.rect().right(), 1322.);
    assert!(h.stage.drain_events().next().is_none());
    h.input(Input::Down(h.center(Anchor::Dock), Gesture::Right));
    // 指针距左边 30 DIP，未吸附；保存 Idle 留出边距后的中心（56 / 1920）。
    h.input(Input::Up(Point::new(viewport().work.x + 30., 990.)));
    assert!(h.blob(&DOCK).contour.rect().bottom() < viewport().work.bottom());
    assert_eq!(dock_drop(&mut h), DockPosition::Free { x: 292, y: 9580 });
    assert!(h.stage.taskbar_slot().is_none());
}

#[test]
fn detached_taskbar_preview_switches_sides_and_waits_for_measurement() {
    let mut h = Host::new(false);
    h.upsert(snapshot("timer", 1));
    h.ticks(180);
    h.begin_drag(Anchor::Dock, LEFT_DROP);
    assert!(h.stage.watches_taskbar());
    // 首次测量晚于指针移动；不再移动也要预览，不能提前写 Placement。
    h.stage.set_taskbars(taskbar(184.));
    let timer = h.anchor("timer");
    let left = h.center(timer);
    assert!(parked(&h, "timer"));
    let threshold = viewport().work.midpoint().x + 8.;
    h.input(Input::Move(Point::new(threshold, LEFT_DROP.y)));
    assert_eq!(h.center(timer), left);
    h.input(Input::Move(RIGHT_DROP));
    let right = h.center(timer);
    assert!(right.x > viewport().work.midpoint().x);
    // 左侧挤满时，指针进出空隙都应即刻显示落点，包括从桌面首次拖入。
    h.stage.set_taskbars(taskbar(183.));
    h.input(Input::Move(Point::new(400., 500.)));
    h.input(Input::Move(LEFT_DROP));
    assert!(!parked(&h, "timer"));
    h.stage.set_taskbars(taskbar(184.));
    assert_eq!(h.center(timer), left);
    h.input(Input::Move(RIGHT_DROP));
    // 缩放后任务栏低于紧凑高度，仍可松手记住右侧。
    let mut short = viewport();
    short.work.height += 16.;
    let mut bars = taskbar(184.);
    bars[0].bounds.y = short.work.bottom();
    bars[0].bounds.height = short.monitor.bottom() - short.work.bottom();
    h.input(Input::Viewport(short));
    h.stage.set_taskbars(bars);
    assert!(h.stage.drain_events().next().is_none());
    h.input(Input::Up(RIGHT_DROP));
    assert!(h.take_placement().placement.taskbar && h.stage.watches_taskbar());
    assert!(!parked(&h, "timer"));
    h.input(Input::Viewport(viewport()));
    h.stage.set_taskbars(taskbar(184.));
    assert_eq!(h.center(timer), right);
    h.click(h.center(timer));
    h.ticks(180);
    let card = h.blob(&BlobId::Expanded(timer)).contour.rect();
    assert!(card.bottom() <= viewport().work.bottom());
    h.input(Input::OutsideDown);
    h.ticks(180);
    h.begin_drag(timer, LEFT_DROP);
    h.input(Input::Key(NavigationKey::Escape));
    h.ticks(180);
    assert_eq!(h.center(timer), right);
    assert!(h.stage.drain_events().next().is_none());
    let away = Point::new(400., 500.);
    h.begin_drag(timer, Point::new(away.x, viewport().work.bottom() - 1.));
    assert!(h.blob(&BlobId::Anchor(timer)).contour.rect().bottom() <= viewport().work.bottom());
    h.input(Input::Up(away));
    h.ticks(180);
    assert!(!h.take_placement().placement.taskbar && !h.stage.watches_taskbar());
    near(h.center(timer).distance(away), 0.);
    assert_eq!(h.ticks(60), 0);
}

#[test]
fn taskbar_allows_one_capsule_per_side_and_merges_only_at_the_pointer() {
    let mut h = Host::new(true);
    h.stage.set_taskbars(taskbar(184.));
    drop_activity(&mut h, "first", LEFT_DROP);
    drop_activity(&mut h, "other", RIGHT_DROP);
    drop_activity(&mut h, "waiting", LEFT_DROP);
    assert!(parked(&h, "first") && parked(&h, "other"));
    assert!(!parked(&h, "waiting"));
    let waiting = h.center(h.anchor("waiting"));
    let contour = |name| h.blob(&BlobId::Anchor(h.anchor(name))).contour;
    near(contour_gap(contour("first"), contour("waiting")), 16.);
    h.begin_drag(h.anchor("first"), Point::new(300., 300.));
    h.input(Input::Key(NavigationKey::Escape));
    assert!(parked(&h, "first") && !parked(&h, "waiting"));
    assert_eq!(h.center(h.anchor("waiting")), waiting);
    h.input(Input::DockPosition(DockPosition::TaskbarLeft));
    assert!(!parked(&h, "first") && parked(&h, "other"));
    h.input(Input::DockPosition(DockPosition::TopCenter));
    assert!(parked(&h, "first") && !parked(&h, "waiting"));
    let target = h.center(h.anchor("first"));
    h.input(left_down(h.segment_center("other")));
    h.input(Input::Up(target));
    h.ticks(180);
    assert_eq!(h.anchor("first"), h.anchor("other"));
    assert!(parked(&h, "first") && !parked(&h, "waiting"));
    let merged = BlobId::Anchor(h.anchor("first"));
    assert!(h.blob(&merged).contour.rect().width <= 168.);
    h.input(Input::Down(h.center(h.anchor("first")), Gesture::Right));
    h.input(Input::Up(RIGHT_DROP));
    h.ticks(180);
    near(h.blob(&merged).contour.rect().right(), 1322.);
    assert_eq!(h.center(h.anchor("waiting")), target);
    assert_eq!(h.ticks(60), 0);
}

#[test]
fn releasing_a_taskbar_slot_restores_the_displaced_bottom_capsule() {
    let mut h = Host::new(false);
    h.stage.set_taskbars(taskbar(184.));
    drop_activity(
        &mut h,
        "bottom",
        Point::new(-98., viewport().work.bottom() - 1.),
    );
    h.upsert(snapshot("timer", 1));
    h.ticks(180);
    let bottom = h.anchor("bottom");
    let original = h.center(bottom);
    for cancel in [true, false] {
        h.begin_drag(Anchor::Dock, LEFT_DROP);
        h.ticks(180);
        assert_ne!(h.center(bottom), original);
        if cancel {
            h.input(Input::Key(NavigationKey::Escape));
        } else {
            h.input(Input::Up(LEFT_DROP));
            h.input(Input::ReturnMembers(vec![id("timer")]));
        }
        h.ticks(180);
        near(h.center(bottom).distance(original), 0.);
    }
}

#[test]
fn taskbar_queue_survives_a_side_change_and_reverse_publication() {
    let mut h = Host::new(false);
    h.stage.set_taskbars(taskbar(184.));
    drop_activity(&mut h, "a", RIGHT_DROP);
    drop_activity(&mut h, "b", LEFT_DROP);
    h.begin_drag(h.anchor("a"), LEFT_DROP);
    h.input(Input::Up(LEFT_DROP));
    let Some(StageEvent::Placements(saved)) = h.stage.drain_events().last() else {
        panic!("未保存停放顺序");
    };
    let mut h = Host::new(false);
    h.stage.set_taskbars(taskbar(184.));
    for group in saved {
        h.input(Input::Restore(group));
    }
    for name in ["a", "b"] {
        h.upsert(snapshot(name, 1));
        h.ticks(180);
    }
    assert!(parked(&h, "b") && !parked(&h, "a"));
    h.input(Input::Command(HostCommand::End(id("b"))));
    assert!(parked(&h, "a"));
    h.upsert(snapshot("b", 1));
    assert!(parked(&h, "b"));
}

#[test]
fn taskbar_merge_checks_the_pointer_even_above_the_taskbar() {
    // 快速松手和液桥接上后都只认指针；吸附框上缘在工作区内。
    for frames in [0, 180] {
        let mut h = Host::new(false);
        h.stage.set_taskbars(taskbar(184.));
        drop_activity(&mut h, "b", LEFT_DROP);
        h.upsert(snapshot("c", 1));
        h.ticks(180);
        let b = BlobId::Anchor(h.anchor("b"));
        let target = h.blob(&b).contour.rect().outset(16.);
        let at = |dy| Point::new(target.midpoint().x, target.y + dy);
        let dock = h.center(Anchor::Dock);
        h.input(left_down(Point::new(dock.x, dock.y - 15.)));
        h.input(Input::Move(at(-1.)));
        h.ticks(frames);
        h.input(Input::Up(at(-1.)));
        h.ticks(180);
        assert_ne!(h.anchor("c"), h.anchor("b"));
        h.begin_drag(h.anchor("c"), at(1.));
        h.input(Input::Up(at(1.)));
        assert_eq!(h.anchor("c"), h.anchor("b"));
    }
}

#[test]
fn taskbar_folds_then_retreats_and_recovers_on_the_same_side() {
    let mut h = crowded_taskbar(true);
    h.input(Input::DockPosition(DockPosition::TaskbarLeft));
    h.ticks(180);
    let r = h.blob(&DOCK).contour.rect();
    near(r.x, -182.);
    assert!(r.width <= 168. && r.y >= 1032.);
    let more = h
        .stage
        .segments(&DOCK)
        .find(|s| matches!(s.owner, Owner::Overflow(_)))
        .unwrap();
    h.click(more.rect.midpoint());
    h.ticks(180);
    let row = h
        .blob(&BlobId::Anchor(Anchor::More(None, 0)))
        .contour
        .rect();
    assert!(row.bottom() <= 1032.);
    near(h.blob(&DOCK).contour.rect().y - row.bottom(), 6.);
    h.input(Input::Key(NavigationKey::Escape));
    // 回位后测空闲帧，避免原三点位置命中新单元引发悬停反馈。
    h.input(Input::Leave);
    h.ticks(180);
    h.stage.set_taskbars(taskbar(183.));
    let fallback = h.blob(&DOCK).contour.rect();
    near(fallback.x, -312.);
    assert!(fallback.bottom() < 1032.);
    h.stage.set_taskbars(taskbar(820.));
    h.ticks(180);
    let r = h.blob(&DOCK).contour.rect();
    near(r.x, -182.);
    near(h.stage.taskbar_slot().unwrap().width, 804.);
    assert!(r.width <= 804. && r.width > 168. && r.y >= 1032.);
    let mut resized = viewport();
    resized.work.height -= 16.;
    h.input(Input::Viewport(resized));
    assert!(h.blob(&DOCK).contour.rect().bottom() < resized.work.bottom());
    h.input(Input::Viewport(viewport()));
    assert_eq!(h.blob(&DOCK).contour.rect(), r);
    assert_eq!(h.stage.committed_dock_position(), DockPosition::TaskbarLeft);
    assert!(h.tick());
    assert_eq!(h.ticks(60), 0);
}

#[test]
fn maximized_windows_fold_only_an_edge_docked_capsule_in_the_work_area() {
    let mut h = Host::new(false);
    h.stage.set_taskbars(taskbar(184.));
    h.input(Input::DockPosition(DockPosition::TaskbarLeft));
    h.upsert(snapshot("timer", 1));
    let policy = HidePolicy {
        maximized: true,
        ..Default::default()
    };
    h.input(Input::HidePolicy(policy.clone(), None));
    h.ticks(180);
    let compact = h.blob(&DOCK).contour.rect();
    h.input(Input::Foreground(Foreground::Maximized));
    assert_eq!(h.stage.next_deadline(), None);
    assert_eq!(h.ticks(600), 0);

    // 前台已最大化，退回工作区仍给用户完整的 3 秒操作时间。
    h.stage.set_taskbars(taskbar(183.));
    let delay = Duration::from_secs(3);
    let due = h.now + delay;
    assert_eq!(h.stage.next_deadline(), Some(due));
    h.stage.expire(due - Duration::from_millis(1));
    assert!(h.stage.presentation(&id("timer")).is_some());
    h.now = due;
    h.stage.expire(h.now);
    assert!(h.stage.presentation(&id("timer")).is_none());
    h.ticks(180);
    near(h.blob(&DOCK).contour.rect().height, 8.);
    h.stage.set_taskbars(taskbar(184.));
    assert_eq!(h.blob(&DOCK).contour.rect(), compact);
    h.ticks(180);
    assert_eq!(h.stage.next_deadline(), None);

    // 空隙在最大化防抖期内失效，也不能把任务栏内的观测当作工作区新事件。
    h.input(Input::Foreground(Foreground::Normal));
    h.ticks(180);
    h.input(Input::Foreground(Foreground::Maximized));
    h.now += Duration::from_millis(100);
    let mut resized = viewport();
    resized.work.height -= 16.;
    h.input(Input::Viewport(resized));
    assert_eq!(h.stage.next_deadline(), Some(h.now + delay));
    h.input(Input::Move(h.center(Anchor::Dock)));
    h.ticks(600);
    assert!(h.stage.presentation(&id("timer")).is_some());
    h.input(Input::Leave);
    assert_eq!(h.stage.next_deadline(), Some(h.now + delay));
    h.input(Input::Viewport(viewport()));
    assert_eq!(h.blob(&DOCK).contour.rect(), compact);
    assert_eq!(h.stage.next_deadline(), None);

    // 关闭全屏隐藏时，从全屏切到最大化也没有显隐过渡。
    let mut visible = policy.clone();
    visible.fullscreen = false;
    h.input(Input::HidePolicy(visible, Some(Foreground::Fullscreen)));
    h.input(Input::Foreground(Foreground::Maximized));
    h.now += Duration::from_millis(100);
    h.input(Input::DockPosition(DockPosition::BottomLeft));
    assert_eq!(h.stage.next_deadline(), Some(h.now + delay));
    h.input(Input::DockPosition(DockPosition::TaskbarRight));
    assert_eq!(h.stage.next_deadline(), None);
    h.input(Input::HidePolicy(policy, None));
    h.input(Input::AutoHideDock(true));
    h.input(Input::DockPosition(DockPosition::Free { x: 3500, y: 6200 }));
    h.input(Input::Foreground(Foreground::Normal));
    h.input(Input::Foreground(Foreground::Maximized));
    assert_eq!(h.stage.next_deadline(), None);
    h.ticks(600);
    near(h.blob(&DOCK).contour.rect().height, compact.height);
    assert_eq!(h.stage.next_deadline(), None);
    h.input(Input::DockPosition(DockPosition::TaskbarRight));
    h.ticks(600);
    near(h.blob(&DOCK).contour.rect().height, 8.);
    h.input(Input::AutoHideDock(false));
    h.ticks(180);
    near(h.blob(&DOCK).contour.rect().height, compact.height);
    h.input(Input::Foreground(Foreground::Fullscreen));
    h.ticks(180);
    assert!(h.stage.concealed());
}

#[test]
fn activity_hold_ignores_folded_members_but_includes_minimal_ones() {
    let mut h = crowded_taskbar(true);
    h.stage.set_taskbars(taskbar(248.));
    h.input(Input::DockPosition(DockPosition::TaskbarLeft));
    h.ticks(180);
    let names = ["one", "two", "three", "four", "five", "six", "seven"];
    let folded = names
        .into_iter()
        .find(|name| h.stage.presentation(&id(name)).is_none())
        .unwrap();
    let minimal = names
        .into_iter()
        .find(|name| h.stage.presentation(&id(name)) == Some(Presentation::Minimal))
        .unwrap();
    let mut request = snapshot(folded, 1);
    request.prevent_auto_hide = true;
    h.upsert(request.clone());
    h.input(Input::AutoHideDock(true));
    h.ticks(700);
    near(h.blob(&DOCK).contour.rect().height, 8.);
    h.upsert(request);
    h.ticks(180);
    near(h.blob(&DOCK).contour.rect().height, 8.);
    let mut request = snapshot(minimal, 1);
    request.prevent_auto_hide = true;
    h.upsert(request);
    h.ticks(700);
    assert_eq!(
        h.stage.presentation(&id(minimal)),
        Some(Presentation::Minimal)
    );
    assert_eq!(h.stage.next_deadline(), None);
}

#[test]
fn theme_feedback_fits_each_screen_axis_through_overshoot_release_and_reset() {
    use island_core::{SpringPreset, theme::Theme};

    for (position, scale, damping, press) in [
        (DockPosition::TopCenter, 1000., 1., false),
        (DockPosition::TopCenter, f32::MAX, 0.12, true),
        (DockPosition::LeftCenter, f32::MAX, 0.12, false),
    ] {
        let mut h = Host::new(false);
        h.input(Input::DockPosition(position));
        h.upsert(vertical("timer", 1));
        h.ticks(180);
        let base = h.blob(&DOCK).contour;
        let work = viewport().work;
        let spring = SpringPreset {
            response: 0.01,
            damping_fraction: damping,
        };
        let mut theme = Theme {
            hover_scale: Some(if press { 1. } else { scale }),
            press_scale: Some(scale),
            micro: Some(spring),
            press: Some(spring),
            ..Default::default()
        };
        theme.transitions.max_speed_normalized = 0.;
        h.input(Input::Theme(Some(theme.into())));
        h.input(Input::Move(base.center));
        if press {
            h.input(left_down(base.center));
        }
        let check = |h: &mut Host, frames| {
            for _ in 0..frames {
                h.tick();
                let r = h.blob(&DOCK).contour.rect();
                let bounds = work.outset(0.001);
                assert!(r.width > 0. && r.height > 0.);
                assert!(bounds.contains(r.x, r.y) && bounds.contains(r.right(), r.bottom()));
                assert!(h.stage.theme_motion(DOCK).scale.is_finite());
                let canvas = h.stage.frame().clusters[0].bounds;
                let bleed = 2. * island_core::geometry::BLEED;
                assert!(canvas.width <= bounds.width + bleed);
                assert!(canvas.height <= bounds.height + bleed);
            }
        };
        check(&mut h, 90);
        let grown = h.blob(&DOCK).contour.rect();
        let fit = (work.width / base.blob.width).min(work.height / base.blob.height);
        near(grown.width, base.blob.width * fit);
        near(grown.height, base.blob.height * fit);
        let added = grown.midpoint();
        assert!(base.sdf(added) > 0.);
        assert_eq!(
            h.stage.hit_test(added).unwrap().owner,
            Some(Owner::Activity(id("timer")))
        );
        assert!(
            h.stage
                .hit_test(Point::new(grown.right() + 1., added.y))
                .is_none()
        );
        assert!(!h.tick());

        if press {
            h.input(Input::CaptureLost);
        } else {
            h.input(Input::Theme(None));
        }
        check(&mut h, 240);
        near(
            h.blob(&DOCK).contour.blob.width,
            base.blob.width * if press { 1. } else { 1.025 },
        );
        assert!(!h.tick());
        h.input(Input::Leave);
        check(&mut h, 180);
        assert_eq!(h.blob(&DOCK).contour, base);
        assert!(!h.tick());
        if press {
            // 首次过冲就松手，展开体会继承本帧倍率，固定画布也须留在本屏。
            h.input(left_down(base.center));
            h.tick();
            h.input(Input::Up(base.center));
            for _ in 0..180 {
                h.tick();
                let canvas = h.stage.frame().clusters[0].morph_bounds.unwrap();
                let limit = work.outset(island_core::geometry::BLEED + 0.001);
                assert!(canvas.width <= limit.width && canvas.height <= limit.height);
            }
            assert!(!h.tick());
        }
    }
}

#[test]
fn corner_hover_keeps_the_original_round_edge_under_a_stationary_pointer() {
    let mut h = Host::new(false);
    h.input(Input::DockPosition(DockPosition::TopLeft));
    h.upsert(snapshot("timer", 1));
    h.input(Input::Theme(Some(
        island_core::theme::Theme {
            hover_scale: Some(1000.),
            ..Default::default()
        }
        .into(),
    )));
    h.ticks(180);
    let base = h.blob(&DOCK).contour.rect();
    let p = Point::new(base.x + 5.5, base.y + 5.5);
    h.input(Input::Move(p));
    for _ in 0..180 {
        h.tick();
        assert_eq!(h.stage.hit_test(p).unwrap().blob, DOCK);
    }
    assert!(h.blob(&DOCK).contour.blob.width > base.width);
    assert_eq!(h.ticks(72), 0);
}

#[test]
fn extreme_press_scale_stays_local_to_the_pressed_segment() {
    let mut h = Host::new(false);
    h.upsert(snapshot("a", 2));
    h.upsert(snapshot("b", 1));
    let mut theme = island_core::theme::Theme {
        press_scale: Some(f32::MAX),
        ..Default::default()
    };
    theme.transitions.max_speed_normalized = 0.;
    h.input(Input::Theme(Some(theme.into())));
    h.ticks(180);
    let base = h.blob(&DOCK).contour;
    let r = h.segment("b").rect;
    h.input(left_down(r.midpoint()));
    h.ticks(180);
    assert_eq!(h.blob(&DOCK).contour, base);
    near(h.segment("a").scale, 1.);
    near(
        h.segment("b").scale,
        (base.blob.width / r.width).max(base.blob.height / r.height),
    );
    assert!(!h.tick());
}

#[test]
fn enlarged_detached_blob_changes_screen_before_the_first_drag_frame() {
    let (a, b) = (viewport(), small_monitor());
    let mut h = Host::new(false);
    h.stage.set_desktop(a, [(1, a), (2, b)], h.now);
    h.input(restore(id("timer"), Placement::clamped(0.5, 0.5)));
    h.upsert(snapshot("timer", 1));
    h.input(Input::Theme(Some(
        island_core::theme::Theme {
            hover_scale: Some(f32::MAX),
            ..Default::default()
        }
        .into(),
    )));
    h.ticks(180);
    let anchor = h.anchor("timer");
    let blob = BlobId::Anchor(anchor);
    let origin = h.center(anchor);
    h.input(Input::Move(origin));
    h.ticks(240);
    near(h.blob(&blob).contour.blob.width, a.work.width);

    let p = b.work.midpoint();
    h.input(left_down(origin));
    h.input(Input::Move(p));
    for _ in 0..5 {
        let r = h.blob(&blob).contour.rect();
        let work = b.work.outset(0.001);
        assert!(work.contains(r.x, r.y) && work.contains(r.right(), r.bottom()));
        assert_eq!(h.stage.hit_test(p).unwrap().blob, blob);
        // 换屏立即断开原屏液桥，首帧画布也不能跨过两屏之间的逻辑空隙。
        assert_eq!(h.stage.frame().clusters.len(), 2);
        h.tick();
    }
    h.input(Input::Up(p));
    h.ticks(240);
    near(h.blob(&blob).contour.blob.width, b.work.width);
    assert!(!h.tick());
}

#[test]
fn feedback_refits_when_the_work_area_changes_without_moving_the_dock() {
    let mut h = Host::new(false);
    h.upsert(snapshot("timer", 1));
    h.input(Input::Theme(Some(
        island_core::theme::Theme {
            hover_scale: Some(1000.),
            ..Default::default()
        }
        .into(),
    )));
    h.ticks(180);
    let mut screen = viewport();
    let p = h.center(Anchor::Dock);
    screen.work.height = 130.;
    h.input(Input::Viewport(screen));
    h.input(Input::Move(p));
    h.ticks(240);
    near(h.blob(&DOCK).contour.blob.height, 130.);
    h.input(Input::Viewport(viewport()));
    h.ticks(240);
    near(h.blob(&DOCK).contour.blob.width, screen.work.width);
    h.input(Input::Viewport(screen));
    near(h.blob(&DOCK).contour.blob.height, 130.);
    h.ticks(240);
    assert!(!h.tick());
}

#[test]
fn taskbar_remeasurement_revokes_a_retiring_detached_slot() {
    let mut h = Host::new(false);
    h.stage.set_taskbars(taskbar(184.));
    h.input(Input::DockPosition(DockPosition::TaskbarRight));
    drop_activity(&mut h, "timer", LEFT_DROP);
    let timer = BlobId::Anchor(h.anchor("timer"));
    h.input(Input::Command(HostCommand::End(id("timer"))));
    h.tick();
    assert!(h.blob(&timer).taskbar_slot.is_some());
    h.stage.set_taskbars(taskbar(0.));
    assert!(h.blob(&timer).taskbar_slot.is_none());
    assert!(h.blob(&DOCK).taskbar_slot.is_some());
    h.ticks(180);
    assert!(!h.tick());
}

#[test]
fn taskbar_focus_follows_the_expanded_body_after_absorption() {
    let mut h = Host::new(false);
    h.stage.set_taskbars(taskbar(184.));
    h.input(Input::DockPosition(DockPosition::TaskbarLeft));
    let mut a = snapshot("migrating", 1);
    a.views.compact_leading = Some(View::text("name", TextStyle::Label).key("name"));
    a.views.expanded.center = Some(View::text("name", TextStyle::Title).key("name"));
    h.upsert(a);
    h.ticks(180);
    h.input(Input::BeginNavigation);
    assert!(h.stage.focus_ring().unwrap().taskbar_slot.is_some());
    h.input(Input::Key(NavigationKey::Enter));
    h.ticks(180);
    let ring = h.stage.focus_ring().unwrap();
    assert_eq!(ring.outline_of, Some(CARD));
    assert!(ring.taskbar_slot.is_none());
}

#[test]
fn taskbar_resize_invalidates_a_stationary_secondary_surface() {
    let (a, mut b) = (viewport(), small_monitor());
    let mut h = Host::new(false);
    h.stage.set_desktop(a, [(1, a), (2, b)], h.now);
    drop_activity(&mut h, "timer", Point::new(b.work.midpoint().x, b.work.y));
    h.input(Input::Leave);
    h.ticks(240);
    let timer = BlobId::Anchor(h.anchor("timer"));
    let original = h.blob(&timer).contour;
    assert!(b.work.contains(original.center.x, original.center.y));
    assert!(!h.tick());
    b.work.height -= 12.;
    h.stage.resize_desktop(a, [(1, a), (2, b)], h.now);
    assert!(h.tick());
    assert_eq!(h.blob(&timer).contour, original);
    let frame = h.stage.frame();
    assert!(frame.clusters.iter().any(|c| {
        c.taskbar_top == b.taskbar_top()
            && c.dirty
            && c.blobs().iter().any(|&i| frame.blobs[i].id == timer)
    }));
    assert!(!h.tick());
}

#[test]
fn taskbar_preview_accepts_an_exact_physical_fit_before_measurement() {
    let mut h = Host::new(false);
    let mut screen = viewport();
    screen.monitor.height = 800. / 1.5;
    screen.work.height = 764. / 1.5 - screen.work.y;
    assert!(screen.monitor.bottom() - screen.work.bottom() < 24.);
    h.input(Input::Viewport(screen));
    let mut theme = island_core::theme::Theme::default();
    theme.layout.capsule.compact_height = 24.;
    h.input(Input::Theme(Some(theme.into())));
    h.ticks(180);
    h.input(Input::Down(h.center(Anchor::Dock), Gesture::Right));
    h.input(Input::Up(Point::new(1200., 520.)));
    assert_eq!(dock_drop(&mut h), DockPosition::TaskbarRight);
}

#[test]
fn taskbar_uses_themes_minimum_on_both_sides_and_releases_hits_on_reset() {
    let mut h = Host::new(false);
    let mut short = viewport();
    short.work.height += 24.;
    h.input(Input::Viewport(short));
    let mut bars = taskbar(112.);
    bars[0].bounds.y = short.work.bottom();
    bars[0].bounds.height = 24.;
    bars[0].right = 1218.0..1330.;
    let mut theme = island_core::theme::Theme::default();
    theme.layout.capsule.compact_min_width = 96.;
    theme.layout.capsule.compact_height = 24.;
    h.input(Input::Theme(Some(theme.into())));
    h.upsert(snapshot("one", 1));
    h.ticks(180);
    // 首份测量前，足以容纳主题的矮任务栏也可接收拖入。
    let drop = Point::new(1200., 1068.);
    h.input(left_down(h.segment_center("one")));
    h.input(Input::Up(drop));
    assert!(h.take_placement().placement.taskbar);
    h.input(Input::DockPosition(DockPosition::TaskbarLeft));
    h.upsert(snapshot("two", 1));
    h.ticks(180);
    h.stage.set_taskbars(bars.clone());
    let detached = BlobId::Anchor(h.anchor("one"));
    let points = [DOCK, detached].map(|id| {
        let r = h.blob(&id).contour.rect();
        assert_eq!(r, h.blob(&id).taskbar_slot.unwrap());
        assert_eq!((r.width, r.height), (96., 24.));
        assert_eq!(h.stage.hit_test(r.midpoint()).unwrap().blob, id);
        r.midpoint()
    });
    bars[0].left.end -= 1.;
    h.stage.set_taskbars(bars);
    assert!(h.stage.taskbar_slot().is_none() && parked(&h, "one"));
    h.input(Input::Theme(None));
    assert!(!parked(&h, "one"));
    assert!(points.into_iter().all(|p| h.stage.hit_test(p).is_none()));
    h.ticks(180);
    assert!(!h.tick());
}

#[test]
fn taskbar_theme_switch_moves_dock_immediately_and_uses_the_entire_gap() {
    let mut h = Host::new(false);
    h.stage.set_taskbars(taskbar(616.));
    h.input(Input::DockPosition(DockPosition::TaskbarLeft));
    h.upsert(snapshot("timer", 1));
    h.ticks(180);
    let center = h.center(Anchor::Dock);
    let theme = |width, height| {
        let mut t = island_core::theme::Theme::default();
        t.layout.capsule.compact_min_width = width;
        t.layout.capsule.compact_max_width = width;
        t.layout.capsule.compact_height = height;
        Input::Theme(Some(t.into()))
    };
    for (width, height) in [(601., 48.), (600., 49.)] {
        h.input(theme(width, height));
        assert!(h.stage.taskbar_slot().is_none());
        assert!(h.blob(&DOCK).taskbar_slot.is_none());
        assert!(h.stage.hit_test(center).is_none());
        h.input(theme(600., 48.));
        assert_eq!(
            h.blob(&DOCK).contour.rect(),
            Rect::new(-182., 1032., 600., 48.)
        );
        assert_eq!(h.stage.hit_test(center).unwrap().blob, DOCK);
    }
    h.ticks(180);
    assert!(!h.tick());
}

#[test]
fn taskbar_hover_scale_is_opt_in_and_stays_inside_the_measured_slot() {
    for (position, scale) in [
        (DockPosition::TaskbarLeft, 1.2),
        (DockPosition::TaskbarRight, 2.),
        (DockPosition::TaskbarLeft, f32::MAX),
    ] {
        let mut h = Host::new(false);
        h.stage.set_taskbars(taskbar(320.));
        h.input(Input::DockPosition(position));
        h.upsert(snapshot("timer", 1));
        h.ticks(180);
        let slot = h.stage.taskbar_slot().unwrap();
        let base = h.blob(&DOCK).contour;
        h.input(Input::Move(base.center));
        h.ticks(180);
        assert_eq!(h.blob(&DOCK).contour, base);
        h.input(Input::Theme(Some(
            island_core::theme::Theme {
                hover_scale: Some(scale),
                ..Default::default()
            }
            .into(),
        )));
        for _ in 0..180 {
            h.tick();
            let r = h.blob(&DOCK).contour.rect();
            let bounds = slot.outset(0.001);
            assert!(bounds.contains(r.x, r.y) && bounds.contains(r.right(), r.bottom()));
        }
        let grown = h.blob(&DOCK).contour.rect();
        let fit = |span: f32, room| span * scale.min(room / span);
        near(grown.width, fit(base.blob.width, slot.width));
        near(grown.height, fit(base.blob.height, slot.height));
        let added = Point::new(grown.midpoint().x, grown.y + 1.);
        assert!(base.sdf(added) > 0.);
        assert_eq!(h.stage.hit_test(added).unwrap().blob, DOCK);
        assert!(h.stage.hit_test(Point::new(added.x, slot.y - 1.)).is_none());
        assert_eq!(h.ticks(60), 0);
        h.input(Input::ReducedMotion(true));
        h.ticks(180);
        assert_eq!(h.blob(&DOCK).contour, base);
    }
}

#[test]
fn taskbar_wheel_and_auto_hide_keep_every_frame_inside_the_hit_slot() {
    let mut h = crowded_taskbar(false);
    for position in [DockPosition::TaskbarLeft, DockPosition::TaskbarRight] {
        h.input(Input::DockPosition(position));
        let slot = h.stage.taskbar_slot().unwrap().outset(0.001);
        let check = |h: &mut Host, ticks| {
            for _ in 0..ticks {
                h.tick();
                let r = h.blob(&DOCK).contour.rect();
                assert!(
                    slot.contains(r.x, r.y) && slot.contains(r.right(), r.bottom()),
                    "{r:?} outside {slot:?}"
                );
            }
        };
        check(&mut h, 180);
        for delta in [-120, 120] {
            let first = h.stage.segments(&DOCK).next().unwrap().owner.clone();
            h.input(Input::Wheel {
                point: h.center(Anchor::Dock),
                delta,
            });
            check(&mut h, 180);
            assert_ne!(h.stage.segments(&DOCK).next().unwrap().owner, &first);
        }
        h.input(Input::Leave);
        h.input(Input::AutoHideDock(true));
        check(&mut h, 600);
        near(h.blob(&DOCK).contour.rect().width, 64.);
        h.input(Input::Move(h.center(Anchor::Dock)));
        check(&mut h, 210);
        near(h.blob(&DOCK).contour.rect().height, 34.);
        h.input(Input::AutoHideDock(false));
        assert_eq!(h.ticks(60), 0);
    }
}

#[test]
fn taskbar_accepts_return_by_pointer_and_attaches_expansion_inside_work_area() {
    let mut h = Host::new(false);
    h.stage.set_taskbars(taskbar(184.));
    h.input(Input::DockPosition(DockPosition::TaskbarRight));
    h.upsert(snapshot("timer", 1));
    h.ticks(180);
    let p = h.center(Anchor::Dock);
    h.input(Input::Move(p));
    h.ticks(180);
    assert!(h.blob(&DOCK).contour.rect().width <= 168.);
    h.click(p);
    h.ticks(180);
    let card = h.blob(&CARD).contour.rect();
    assert!(card.bottom() <= viewport().work.bottom());
    near(h.blob(&DOCK).contour.rect().y - card.bottom(), 6.);
    h.input(Input::OutsideDown);
    h.ticks(180);
    let away = Point::new(550., 640.);
    h.begin_drag(Anchor::Dock, away);
    assert!(h.detached().next().unwrap().contour.rect().bottom() <= viewport().work.bottom());
    h.input(Input::Up(away));
    h.ticks(180);
    assert_eq!(h.detached().count(), 1);
    let target = h.center(Anchor::Dock);
    h.begin_drag(h.anchor("timer"), target);
    h.ticks(180);
    h.input(Input::Up(target));
    h.ticks(180);
    assert_eq!(h.detached().count(), 0);
    assert_eq!(h.anchor("timer"), Anchor::Dock);
}

#[test]
fn dock_release_keeps_the_preview_edge_until_the_pointer_enters_a_nearer_edge() {
    use DockEdge::{Left, Top};
    let work = viewport().work;
    for (x, y, expected) in [(32., 24., Left), (39., 26., Left), (33., 24., Top)] {
        let mut h = Host::new(true);
        h.input(Input::DockPosition(DockPosition::LeftCenter));
        h.ticks(180);
        h.input(Input::Down(h.center(Anchor::Dock), Gesture::Right));
        h.input(Input::Up(Point::new(work.x + x, work.y + y)));
        assert!(matches!(dock_drop(&mut h), DockPosition::Custom { edge, .. } if edge == expected));
    }
}

#[test]
fn a_full_edge_falls_back_to_free_parking_instead_of_merging() {
    let mut h = Host::new(true);
    let work = Rect::new(0., 0., 800., 192.);
    h.input(Input::Viewport(Viewport {
        monitor: work,
        work,
    }));
    // 两条 52 DIP 胶囊之间还剩 72 DIP：松手时两侧净距 10，不融合也放不下。
    for (name, fy) in [("upper", 0.), ("lower", 1.)] {
        h.input(restore(
            id(name),
            Placement {
                edge: Some(DockEdge::Left),
                ..Placement::clamped(0., fy)
            },
        ));
        h.upsert(snapshot(name, 1));
    }
    h.input(restore(id("moving"), Placement::clamped(0.5, 0.5)));
    h.upsert(snapshot("moving", 1));
    h.ticks(240);
    h.input(left_down(h.segment_center("moving")));
    h.input(Input::Up(Point::new(10., 96.)));
    h.ticks(180);
    assert_eq!(h.detached().count(), 3);
    let rect = h.blob(&BlobId::Anchor(h.anchor("moving"))).contour.rect();
    near(rect.height, 34.);
    assert!(matches!(
        h.stage.drain_events().next(),
        Some(StageEvent::Placements(groups)) if groups.iter()
            .any(|g| g.members == [id("moving")] && g.placement.edge.is_none())
    ));
}

#[test]
fn taskbar_clip_follows_the_projected_screen_when_drag_center_leaves_it() {
    let mut h = Host::new(true);
    let (a, b) = (viewport(), small_monitor());
    h.stage.set_desktop(a, [(1, a), (2, b)], h.now);
    h.upsert(snapshot("timer", 1));
    h.ticks(180);
    let c = h.center(Anchor::Dock);
    h.input(Input::Down(
        Point::new(c.x - 50., c.y - 13.),
        Gesture::Right,
    ));
    h.input(Input::Move(Point::new(4207.5, 333.5)));
    assert!(h.center(Anchor::Dock).x > b.monitor.right());
    let frame = h.stage.frame();
    assert_eq!(frame.clusters[0].taskbar_top, b.taskbar_top());
    assert!(frame.hit(Point::new(4224.5, 359.5)).is_some());
    assert!(frame.hit(Point::new(4224.5, 360.5)).is_none());
}

#[test]
fn dock_drag_uses_pointer_screen_for_snap_and_keeps_monitor_policy() {
    let mut h = Host::new(false);
    let (a, b) = (viewport(), small_monitor());
    h.stage.set_desktop(a, [(1, a), (2, b)], h.now);
    h.ticks(180);
    let point = Point::new(b.work.x + 3., b.work.y + b.work.height * 0.35);
    h.input(Input::Down(h.center(Anchor::Dock), Gesture::Right));
    h.input(Input::Move(point));
    let preview = h.center(Anchor::Dock);
    assert!(b.work.contains(preview.x, preview.y));
    h.input(Input::Up(point));
    near(h.center(Anchor::Dock).x, a.work.x + 20.);
    near(h.center(Anchor::Dock).y, a.work.y + a.work.height * 0.35);
    let (edge, offset) = (DockEdge::Left, 3500);
    assert_eq!(dock_drop(&mut h), DockPosition::Custom { edge, offset });
    h.upsert(snapshot("main", 1));
    h.ticks(180);
    let free = Placement::clamped(0.25, 0.5);
    let point = b.restore(free);
    h.input(Input::Down(h.center(Anchor::Dock), Gesture::Right));
    h.input(Input::Move(a.work.midpoint()));
    // 小屏上横幅会临时下移锚点，松手只能记住用户拖到的位置。
    let mut banner = AlertSnapshot::new(id("banner"), snapshot("main", 1).views);
    banner.views.expanded.size = island_core::activity::ExpandedSize::L;
    h.input(Input::Command(HostCommand::Alert(Box::new(banner))));
    h.input(Input::Move(b.work.midpoint()));
    h.input(Input::Move(point));
    h.ticks(90);
    assert!(h.blob(&DOCK).contour.rect().y > h.blob(&CARD).contour.rect().bottom());
    h.input(Input::Up(point));
    assert_eq!(dock_drop(&mut h), DockPosition::Free { x: 2500, y: 5000 });
    assert_eq!(h.center(Anchor::Dock), a.restore(free));
    h.input(Input::Command(HostCommand::Dismiss(id("banner"))));
    h.stage.set_desktop(b, [(1, a), (2, b)], h.now);
    h.ticks(180);
    assert_eq!(h.center(Anchor::Dock), point);
}

#[test]
fn side_minimal_and_icon_survive_tearing_while_the_bridge_is_connected() {
    let mut icon = snapshot("item", 1);
    icon.views.minimal = None;
    icon.views.plugin_icon = Some(View::symbol("Clock"));
    for (s, x) in [(icon, 41.), (vertical("item", 1), 30.)] {
        let mut h = Host::new(true);
        h.input(Input::DockPosition(DockPosition::LeftCenter));
        h.input(Input::MinimalThreshold(MinimalThreshold::fixed(5).unwrap()));
        h.upsert(s);
        h.upsert(snapshot("resident", 2));
        h.ticks(180);
        assert_eq!(h.segment("item").kind, SegmentKind::Minimal);
        let p = h.segment_center("item");
        h.input(left_down(p));
        h.input(Input::Move(Point::new(viewport().work.x + x, p.y)));
        h.ticks(180);
        let mut found = false;
        h.stage.draw_commands(|cmd| {
            found |= cmd.owner == &Owner::Activity(id("item")) && cmd.path.slot == Slot::Minimal;
        });
        assert!(found, "{x}");
    }
}

#[test]
fn fast_tear_out_does_not_reuse_the_source_bridge_and_avoids_dock_along_the_edge() {
    let mut h = Host::new(true);
    h.upsert(snapshot("resident", 2));
    h.upsert(snapshot("fast", 1));
    h.ticks(180);
    let work = viewport().work;
    h.input(left_down(h.segment_center("fast")));
    h.input(Input::Up(Point::new(work.x + 4., work.midpoint().y)));
    h.ticks(180);
    let parked = h.anchor("fast");
    assert!(matches!(parked, Anchor::Detached(_)));
    near(h.center(parked).x, work.x + 25.);
    h.input(Input::DockPosition(DockPosition::LeftCenter));
    h.ticks(180);
    near(h.center(parked).x, work.x + 25.);
    assert!((h.center(parked).y - work.midpoint().y).abs() >= 68.);
    h.input(Input::DockPosition(DockPosition::TopCenter));
    h.ticks(180);
    near(h.center(parked).y, work.midpoint().y);
}

#[test]
fn detached_snap_hysteresis_restore_and_merge_along_target_y() {
    let mut h = Host::new(true);
    let work = viewport().work;
    let members = [("first", 3), ("last", 2), ("free", 1)];
    for (name, priority) in members {
        h.upsert(snapshot(name, priority));
    }
    h.ticks(180);
    let edge = |x| Point::new(work.x + x, work.midpoint().y);
    h.input(left_down(h.segment_center("free")));
    for (distance, side) in [
        (25., false),
        (24., true),
        (40., true),
        (41., false),
        (10., true),
    ] {
        h.input(Input::Move(edge(distance)));
        h.ticks(180);
        let r = h.detached().next().unwrap().contour.rect();
        if side {
            near(r.width, 34.);
            near(r.height, 52.);
            near(r.x, work.x + 8.);
        } else {
            near(r.height, 34.);
        }
    }
    h.input(Input::Up(edge(10.)));
    h.ticks(180);
    let saved = h.take_placement();
    assert_eq!(saved.placement.edge, Some(DockEdge::Left));
    near(saved.placement.fy, 0.5);
    let mut h = Host::new(false);
    h.input(Input::Restore(saved));
    h.input(Input::DockPosition(DockPosition::RightCenter));
    for (name, priority) in members {
        h.upsert(snapshot(name, priority));
    }
    h.ticks(180);
    near(h.segment_center("free").x, work.x + 25.);
    let to = h.segment_center("last");
    let p = Point::new(work.right() - 15., to.y - 6.);
    h.begin_drag(h.anchor("free"), work.midpoint());
    h.ticks(180);
    h.input(Input::Move(p));
    h.ticks(180);
    h.input(Input::Up(p));
    h.ticks(180);
    assert_eq!(h.anchor("free"), Anchor::Dock);
    assert!(h.segment_center("first").y < h.segment_center("free").y);
    assert!(h.segment_center("free").y < h.segment_center("last").y);
}

#[test]
fn height_budget_and_vertical_navigation_are_independent_of_horizontal_width() {
    let mut h = Host::new(true);
    h.input(Input::DockPosition(DockPosition::LeftCenter));
    h.input(Input::MinimalThreshold(
        MinimalThreshold::fixed(30).unwrap(),
    ));
    for (i, name) in ["a", "b", "c", "d", "e", "f", "g"].into_iter().enumerate() {
        h.upsert(vertical(name, 90 - i as u8));
    }
    h.ticks(180);
    assert_eq!(h.segment("a").kind, SegmentKind::Compact);
    assert_eq!(h.segment("g").kind, SegmentKind::Minimal);
    assert!(h.blob(&DOCK).contour.blob.height <= 300.);
    h.input(Input::BeginNavigation);
    h.input(Input::Key(NavigationKey::Down));
    h.input(Input::Key(NavigationKey::Enter));
    h.ticks(180);
    assert_eq!(h.stage.presentation(&id("b")), Some(Presentation::Expanded));
}

#[test]
fn top_bar_pins_dock_flush_to_monitor_top_and_preserves_work_area_parking() {
    let mut h = Host::new(false);
    let monitor = Rect::new(0., 0., 1707., 960.);
    let work = Rect::new(0., 24., 1707., 888.);
    h.input(Input::Viewport(Viewport { monitor, work }));
    h.stage.set_top_bars(vec![monitor]);
    h.ticks(180);
    assert_eq!(h.stage.top_bar_slot(), Some(Rect::new(0., 0., 1707., 24.)));

    // Idle (96 x 24) aligns flush with y = 0 and matches the 24 DIP top bar height.
    let idle = h.blob(&DOCK).contour.rect();
    near(idle.y, 0.);
    near(idle.height, 24.);

    // Auto-hide small black bar flattens against y = 0 instead of work.y = 24.
    h.input(Input::AutoHideDock(true));
    h.now += Duration::from_secs(3);
    h.stage.expire(h.now);
    h.ticks(180);
    let bar = h.blob(&DOCK).contour;
    near(bar.rect().y, 0.);
    near(bar.rect().height, 8.);
    near(bar.flat_edge, -1.);
    h.input(Input::AutoHideDock(false));
    h.ticks(180);

    // Single-segment Compact sits at y = 0..34, and absorbed expansion stays anchored at y = 0.
    let mut first = snapshot("first", 2);
    first.views.compact_leading = Some(View::text("timer", TextStyle::Label).key("title"));
    first.views.expanded.center = Some(View::text("timer", TextStyle::Title).key("title"));
    h.upsert(first);
    h.ticks(180);
    near(h.blob(&DOCK).contour.rect().y, 0.);
    near(h.blob(&DOCK).contour.rect().height, 34.);
    h.click(h.segment_center("first"));
    h.ticks(180);
    near(h.blob(&BlobId::Expanded(Anchor::Dock)).contour.rect().y, 0.);
    h.input(Input::OutsideDown);
    h.ticks(180);

    // Multi-segment expansion keeps the anchor at y = 0..34 and attaches 6 DIP below at y = 40.
    h.upsert(snapshot("second", 1));
    h.ticks(180);
    h.click(h.segment_center("first"));
    h.ticks(180);
    near(h.blob(&DOCK).contour.rect().y, 0.);
    near(
        h.blob(&BlobId::Expanded(Anchor::Dock)).contour.rect().y,
        40.,
    );
    h.input(Input::OutsideDown);
    h.ticks(180);

    // Tearing off an Activity still clamps its parked Placement inside work (y >= 24 + 8 = 32),
    // and removing the top bar returns the Dock to work.y + 8 = 32.
    h.input(left_down(h.segment_center("second")));
    h.input(Input::Move(Point::new(300., 120.)));
    h.input(Input::Up(Point::new(300., 30.)));
    h.ticks(180);
    assert!(h.detached().next().unwrap().contour.rect().y >= work.y + 8. - 0.05);

    // Even on a 36 DIP top bar (100% DPI) where the clamped Detached Blob center cannot
    // enter the Dock zone, dropping with the pointer over the flush-top Dock merges back.
    let work_100 = Rect::new(0., 36., 1707., 876.);
    h.input(Input::Viewport(Viewport {
        monitor,
        work: work_100,
    }));
    h.ticks(180);
    let detached = h.detached().next().unwrap().contour.center;
    let dock_center = h.blob(&DOCK).contour.center;
    h.input(left_down(detached));
    h.input(Input::Move(dock_center));
    h.input(Input::Up(dock_center));
    h.ticks(180);
    assert_eq!(h.detached().count(), 0);

    h.stage.set_top_bars(vec![]);
    h.ticks(180);
    assert_eq!(h.stage.top_bar_slot(), None);
    near(h.blob(&DOCK).contour.rect().y, work_100.y + 8.);
}
