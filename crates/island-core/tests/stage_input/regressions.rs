use super::*;
use island_core::{AutoHideDelay, stage::HidePolicy};

fn fullscreen_hide(fullscreen: bool) -> Input {
    Input::HidePolicy(
        HidePolicy {
            fullscreen,
            ..Default::default()
        },
        None,
    )
}

#[path = "fusion.rs"]
mod fusion;

fn dock_rect(h: &Host) -> Rect {
    h.blob(&BlobId::Anchor(Anchor::Dock)).contour.rect()
}

fn coupling(h: &Host, a: &BlobId, b: &BlobId) -> Option<f32> {
    let frame = h.stage.frame();
    for cluster in &frame.clusters {
        for pair in cluster.couplings() {
            let [left, right] =
                [pair.a, pair.b].map(|i| &frame.blobs[cluster.blobs()[usize::from(i)]].id);
            if (left == a && right == b) || (left == b && right == a) {
                return Some(pair.k);
            }
        }
    }
    None
}

fn keyed_snapshot(name: &str, priority: u8) -> ActivitySnapshot {
    let mut a = snapshot(name, priority);
    a.views.compact_leading = Some(View::text("a", TextStyle::Label).key("element"));
    a.views.minimal = Some(View::text("a", TextStyle::Label).key("element"));
    a.views.expanded.center = Some(View::text("a", TextStyle::Title).key("element"));
    a
}

#[test]
fn dock_positions_keep_the_selected_edge_and_expand_inward() {
    use island_core::DockPosition::*;
    let work = viewport().work;
    let dock = BlobId::Anchor(Anchor::Dock);
    let card = BlobId::Expanded(Anchor::Dock);
    for (position, bottom, edge) in [
        (TopLeft, false, work.x + 8.),
        (TopCenter, false, work.midpoint().x),
        (TopRight, false, work.right() - 8.),
        (BottomLeft, true, work.x + 8.),
        (BottomCenter, true, work.midpoint().x),
        (BottomRight, true, work.right() - 8.),
    ] {
        let mut h = Host::new(false);
        h.input(Input::DockPosition(position));
        let check_edge = |h: &Host, expected_margin| {
            let r = dock_rect(h);
            let x = match position {
                TopLeft | BottomLeft => r.x,
                TopCenter | BottomCenter => r.midpoint().x,
                TopRight | BottomRight => r.right(),
                _ => unreachable!("此表只检查上下边预设"),
            };
            near(x, edge);
            near(h.blob(&dock).raster_x, edge);
            let margin = if bottom {
                work.bottom() - r.bottom()
            } else {
                r.y - work.y
            };
            near(margin, expected_margin);
        };
        h.ticks(240);
        check_edge(&h, 8.);
        h.input(Input::AutoHideDock(true));
        h.ticks(900);
        let bar = dock_rect(&h);
        near(bar.height, 8.);
        check_edge(&h, 0.);
        // 贴边一整行都能唤出，内侧圆角外仍可点穿。
        for x in [bar.x + 0.5, bar.right() - 0.5] {
            for (y, hit) in [(bar.y + 0.5, !bottom), (bar.bottom() - 0.5, bottom)] {
                assert_eq!(h.stage.hit_test(Point::new(x, y)).is_some(), hit);
            }
        }
        h.input(Input::AutoHideDock(false));
        for name in ["first", "second"] {
            h.upsert(snapshot(name, 1));
            h.ticks(180);
            check_edge(&h, 8.);
        }
        let p = h.segment_center("first");
        h.click(p);
        h.ticks(12);
        assert_eq!(h.blob(&card).contour.center.y < p.y, bottom);
        h.ticks(180);
        let r = h.blob(&card).contour.rect();
        let a = dock_rect(&h);
        assert!(r.x >= work.x + 8. && r.right() <= work.right() - 8.);
        let gap = if bottom {
            a.y - r.bottom()
        } else {
            r.y - a.bottom()
        };
        near(gap, 6.);
        near(coupling(&h, &dock, &card).unwrap(), 20.);
        assert!(h.stage.frame().hit(r.midpoint()).is_some());
        h.input(Input::OutsideDown);
        h.ticks(180);
        assert_eq!(h.stage.frame().blobs.len(), 1);
        assert_eq!(h.ticks(144), 0);
        h.input(Input::Hidden(true));
        h.ticks(8);
        assert_eq!(h.center(Anchor::Dock).y > p.y, bottom);
    }
}

#[test]
fn interrupting_dock_travel_with_a_reversal_and_an_activity_stays_on_screen() {
    use island_core::DockPosition::{BottomLeft, BottomRight};
    let mut h = Host::new(false);
    let work = viewport().work;
    h.input(Input::DockPosition(BottomLeft));
    h.ticks(12);
    let moving = dock_rect(&h);
    assert!(moving.midpoint().x < work.midpoint().x && moving.y > work.y + 8.);
    h.input(Input::DockPosition(BottomRight));
    assert_eq!(dock_rect(&h), moving);
    h.upsert(snapshot("a", 1));
    for _ in 0..240 {
        h.tick();
        let r = dock_rect(&h);
        assert!(
            r.right() <= work.right() && r.bottom() <= work.bottom(),
            "{r:?}"
        );
    }
    near(dock_rect(&h).right(), work.right() - 8.);
    near(dock_rect(&h).bottom(), work.bottom() - 8.);
    assert_eq!(h.ticks(144), 0);
}

#[test]
fn hidden_dock_reveals_and_absorbs_at_the_new_bottom_edge() {
    use island_core::DockPosition::BottomRight;
    let mut h = Host::new(false);
    h.upsert(keyed_snapshot("a", 1));
    h.input(Input::Hidden(true));
    h.ticks(180);
    h.input(Input::DockPosition(BottomRight));
    assert!(!h.tick());
    h.input(Input::Hidden(false));
    h.tick();
    let work = viewport().work;
    assert!(h.center(Anchor::Dock).y > work.bottom() - 25.);
    h.ticks(180);
    h.click(h.center(Anchor::Dock));
    h.ticks(180);
    let card = BlobId::Expanded(Anchor::Dock);
    let r = h.blob(&card).contour.rect();
    near(r.bottom(), work.bottom() - 8.);
    near(r.right(), work.right() - 8.);
    assert_eq!(element(&h, &id("a")).0, card);
    assert_eq!(h.stage.frame().blobs.len(), 1);
}

#[test]
fn a_relocated_dock_releases_the_old_placement_and_accepts_a_drop_after_auto_hide() {
    use island_core::DockPosition::{BottomLeft, BottomRight, TopCenter};
    let mut h = Host::new(false);
    let work = viewport().work;
    // 落点避开隐藏时的保底吸附区，但会与恢复后的宽 Dock 重叠。
    let wanted = Point::new(work.x + 284., work.bottom() - 25.);
    h.input(restore(id("a"), viewport().placement(wanted)));
    h.upsert(snapshot("a", 1));
    let mut wide = snapshot("wide", 1);
    wide.views.compact_leading = None;
    h.upsert(wide);
    h.ticks(180);
    let parked = h.anchor("a");
    near(h.center(parked).distance(wanted), 0.);
    h.input(Input::Hidden(true));
    h.ticks(180);
    h.input(Input::DockPosition(BottomLeft));
    h.input(Input::Hidden(false));
    h.ticks(180);
    let dock = h.blob(&BlobId::Anchor(Anchor::Dock)).contour;
    let other = h.blob(&BlobId::Anchor(parked)).contour;
    near(dock.rect().width, 216.);
    assert!(contour_gap(dock, other) >= 16., "{dock:?} {other:?}");
    h.input(Input::DockPosition(TopCenter));
    h.ticks(180);
    near(h.center(parked).distance(wanted), 0.);
    assert!(h.stage.drain_events().next().is_none());
    h.input(Input::Command(HostCommand::End(id("wide"))));
    h.input(Input::AutoHideDock(true));
    h.ticks(900);
    h.input(Input::DockPosition(BottomRight));
    assert!(h.tick());
    h.input(Input::DockPosition(BottomLeft));
    h.ticks(180);
    near(dock_rect(&h).height, 8.);
    // 起拖即还原 Idle，落点在保底吸附框内、液桥范围外。
    let to = Point::new(work.x + 184., work.bottom() - 54.);
    h.begin_drag(parked, to);
    h.ticks(180);
    near(dock_rect(&h).height, 24.);
    assert_eq!(h.stage.next_deadline(), None);
    h.input(Input::Up(to));
    h.ticks(180);
    assert_eq!(h.anchor("a"), Anchor::Dock);
    assert_eq!(h.detached().count(), 0);
    assert_eq!(
        h.stage.drain_events().next(),
        Some(StageEvent::Placements(vec![]))
    );
}

fn element(h: &Host, owner: &ActivityId) -> (BlobId, Rect) {
    let mut elements = Vec::new();
    h.stage.draw_commands(|c| {
        if c.owner == &Owner::Activity(owner.clone())
            && c.node == &NodeId::Stable(Identity::Key("element".into()))
            && c.opacity > 0.
        {
            elements.push((*c.blob, c.rect));
        }
    });
    assert_eq!(
        elements.len(),
        1,
        "visible migration instances for {owner:?}"
    );
    elements.pop().unwrap()
}

fn enable_prominent(h: &mut Host) {
    h.input(Input::Configure("test".into(), prominent_policy()));
}

fn prominent_policy() -> PluginPolicy {
    let mut p = manual_policy();
    p.channels.insert(
        "urgent".into(),
        ChannelPolicy::Alert {
            level: InterruptionLevel::Prominent,
            enabled: true,
        },
    );
    p.overrides.insert(
        "urgent".into(),
        ChannelOverride {
            break_fullscreen: Some(true),
            ..ChannelOverride::default()
        },
    );
    p
}

#[test]
fn returning_hidden_on_demand_members_only_removes_the_placement() {
    for (alert_first, active) in [
        (None, false),
        (Some(false), false),
        (Some(true), false),
        (None, true),
        (Some(true), true),
    ] {
        let mut h = Host::new(true);
        enable_prominent(&mut h);
        h.input(restore(id("parked"), Placement::clamped(0.25, 0.7)));
        let mut a = snapshot("parked", 1);
        a.channel = "manual".into();
        a.active = active;
        h.upsert(a);
        h.ticks(180);
        assert!(matches!(h.anchor("parked"), Anchor::Detached(_)));
        if alert_first.is_some() {
            h.input(Input::Foreground(Foreground::Fullscreen));
            advance_by(&mut h, Duration::from_millis(150));
        } else {
            h.input(Input::Hidden(true));
        }
        if alert_first == Some(true) {
            h.input(alert("active", "urgent"));
        }
        h.input(Input::ReturnMembers(vec![id("parked")]));
        if alert_first == Some(false) {
            h.input(alert("active", "urgent"));
        }
        assert!(h.stage.arbiter().hidden());
        assert!(h.stage.arbiter().decision().dock.is_empty());
        if alert_first.is_some() {
            h.ticks(180);
            assert_eq!(
                h.stage.arbiter().decision().expanded(Anchor::Dock),
                Some(&Owner::Alert(id("active")))
            );
            h.stage
                .draw_commands(|cmd| assert_ne!(*cmd.owner, Owner::Activity(id("parked"))));
            h.input(Input::Command(HostCommand::Dismiss(id("active"))));
            h.input(Input::Foreground(Foreground::Normal));
        } else {
            h.input(Input::Hidden(false));
        }
        h.ticks(180);
        if !active {
            assert_eq!(h.stage.anchor_for(&id("parked")), None);
            h.click(h.center(Anchor::Dock));
        }
        assert_eq!(h.anchor("parked"), Anchor::Dock);
        assert_eq!(h.stage.arbiter().next_deadline(), None);
    }
}

#[test]
fn manual_pause_suppresses_even_an_active_and_queued_fullscreen_exception() {
    let mut h = Host::new(false);
    enable_prominent(&mut h);
    h.input(Input::AutoHideDock(true));
    h.input(Input::Foreground(Foreground::Fullscreen));
    h.ticks(180);
    h.input(alert("active", "urgent"));
    h.input(alert("queued", "urgent"));
    h.ticks(180);
    let anchor = h.blob(&BlobId::Anchor(Anchor::Dock));
    assert_eq!(
        anchor.opacity, 1.,
        "the fullscreen Alert needs its Dock anchor"
    );
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("active")))
    );

    h.input(Input::Hidden(true));
    h.input(alert("paused", "urgent"));
    h.input(Input::Foreground(Foreground::Normal));
    h.ticks(180);
    h.input(alert("after-exit", "urgent"));
    assert!(h.stage.arbiter().hidden());
    assert!(h.stage.frame().blobs.is_empty());
    assert_eq!(h.stage.next_deadline(), None);
    assert_eq!(
        h.stage.drain_events().collect::<Vec<_>>(),
        ["active", "queued", "paused", "after-exit"].map(|name| StageEvent::AlertEnded(
            id(name),
            0,
            AlertEndReason::Suppressed
        ))
    );
    h.input(Input::Hidden(false));
    assert!(!h.stage.arbiter().hidden());
    assert!(!h.stage.arbiter().decision().any_expanded());
}

#[test]
fn a_prominent_alerts_inactive_anchor_has_no_press_feedback() {
    for reduced in [false, true] {
        for (fullscreen, residents) in [(false, 1), (false, 2), (true, 0), (true, 2)] {
            let mut h = Host::new(reduced);
            enable_prominent(&mut h);
            for (name, priority) in [("first", 2), ("second", 1)].into_iter().take(residents) {
                h.upsert(snapshot(name, priority));
            }
            if fullscreen {
                h.input(Input::Foreground(Foreground::Fullscreen));
            }
            h.ticks(180);
            h.input(alert("active", "urgent"));
            h.ticks(180);
            let dock = BlobId::Anchor(Anchor::Dock);
            let rest = h.blob(&dock).contour;
            let mut points = vec![rest.center];
            if residents == 2 {
                let left = h.segment("first").rect;
                let right = h.segment("second").rect;
                points = vec![
                    left.midpoint(),
                    Point::new((left.right() + right.x) * 0.5, rest.center.y),
                ];
            }
            for point in points {
                h.input(left_down(point));
                h.ticks(30);
                h.stage
                    .segment_surfaces(&dock, |_, _| panic!("inactive Dock lit up"));
                assert_eq!(h.blob(&dock).stroke_alpha, (0.18, 0.08));
                h.input(Input::Up(point));
                h.tick();
                assert_eq!(h.blob(&dock).contour, rest, "inactive Dock pulsed");
                assert_eq!(
                    h.stage.arbiter().decision().expanded(Anchor::Dock),
                    Some(&Owner::Alert(id("active")))
                );
            }
        }
    }
}

#[test]
fn prominent_blocks_compact_buttons_but_its_own_button_accepts_pointer_and_keyboard() {
    use island_core::stage::NavigationKey;

    for fullscreen in [true, false] {
        for keyboard in [false, true] {
            let mut h = Host::new(false);
            enable_prominent(&mut h);
            let mut a = snapshot("first", 2);
            a.views.compact_leading = Some(View::button(View::symbol("Play")).key("play"));
            h.upsert(a);
            h.upsert(snapshot("second", 1));
            h.ticks(180);
            let p = h.segment_center("first");
            assert!(h.stage.hit_test(p).unwrap().button.is_some());
            if fullscreen {
                h.input(Input::Foreground(Foreground::Fullscreen));
            }
            h.ticks(180);
            let mut urgent = alert("active", "urgent");
            if let Input::Command(HostCommand::Alert(a)) = &mut urgent {
                a.views.expanded.center = Some(View::button(View::symbol("Play")).key("answer"));
            }
            h.input(urgent);
            h.ticks(180);
            let p = h.segment_center("first");
            h.click(p);
            assert!(
                h.stage.drain_events().next().is_none(),
                "Compact 收到了点击"
            );
            assert!(h.stage.hit_test(p).unwrap().button.is_none());
            h.input(Input::Down(p, Gesture::Right));
            h.input(Input::Up(p));
            assert!(!h.stage.menu_open());
            h.ticks(180);
            let mut answer = None;
            h.stage.draw_commands(|c| {
                if matches!(c.paint, Paint::Button(_)) {
                    match c.blob {
                        BlobId::Anchor(_) => near(c.button_feedback, 0.),
                        BlobId::Expanded(_) => answer = Some(c.rect.midpoint()),
                    }
                }
            });
            assert_eq!(
                h.stage.arbiter().decision().expanded(Anchor::Dock),
                Some(&Owner::Alert(id("active")))
            );
            if keyboard {
                h.input(Input::BeginNavigation);
                assert!(h.stage.focus_ring().is_some());
                h.input(Input::Key(NavigationKey::Enter));
            } else {
                h.click(answer.unwrap());
            }
            let events: Vec<_> = h.stage.drain_events().collect();
            assert!(matches!(&events[..], [
                StageEvent::Click { owner: Owner::Alert(clicked), .. },
                StageEvent::AlertEnded(ended, 0, AlertEndReason::User)
            ] if *clicked == id("active") && clicked == ended));
            assert_eq!(h.stage.concealed(), fullscreen);
        }
    }
}

#[test]
fn a_replacement_expansion_cannot_inherit_the_previous_context_click() {
    let mut h = Host::new(false);
    enable_prominent(&mut h);
    h.input(alert("first", "alert"));
    h.ticks(180);
    let expanded = BlobId::Expanded(Anchor::Dock);
    let p = h.blob(&expanded).contour.center;
    h.input(Input::Down(p, Gesture::Right));
    assert!(h.stage.pointer_captured());
    h.input(alert("next", "urgent"));
    assert!(!h.stage.pointer_captured());
    h.input(Input::Up(p));
    assert!(!h.stage.menu_open());
    h.ticks(180);
    let p = h.blob(&expanded).contour.center;
    h.input(Input::Down(p, Gesture::Right));
    h.upsert(snapshot("unrelated", 1));
    assert!(h.stage.pointer_captured());
    h.input(Input::Up(p));
    assert!(h.stage.menu_open());
}

#[test]
fn prominent_restores_the_dock_before_attaching_and_cancels_the_drop() {
    let mut h = Host::new(true);
    enable_prominent(&mut h);
    h.upsert(snapshot("resident", 1));
    h.ticks(180);
    let start = h.center(Anchor::Dock);
    h.input(Input::Down(start, Gesture::Right));
    h.input(Input::Move(Point::new(start.x + 200., start.y)));
    assert!(h.stage.capturing());
    h.input(alert("active", "urgent"));
    assert!(!h.stage.pointer_captured());
    h.input(Input::Up(Point::new(start.x + 300., start.y)));
    h.ticks(180);
    near(h.center(Anchor::Dock).distance(start), 0.);
    near(h.blob(&CARD).contour.center.x, start.x);
    assert!(
        !h.stage
            .drain_events()
            .any(|e| matches!(e, StageEvent::Menu(_)))
    );
}

#[test]
fn prominent_cancels_pending_press_or_menu_only_on_its_own_anchor() {
    for local in [true, false] {
        let mut h = Host::new(true);
        let plugin = if local { "test" } else { "other" };
        h.input(Input::Configure(plugin.into(), prominent_policy()));
        let [active, next] = ["active", "next"].map(|name| ActivityId::new(plugin, name));
        h.input(restore(id("parked"), Placement::clamped(0.25, 0.7)));
        h.upsert(snapshot("parked", 1));
        h.ticks(180);
        let target = if local {
            h.anchor("parked")
        } else {
            Anchor::Dock
        };
        let p = h.segment_center("parked");
        let drag = Point::new(p.x + 5., p.y);
        h.input(left_down(p));
        h.input(alert_for(active.clone(), "urgent"));
        h.input(Input::Move(drag));
        assert_eq!(h.stage.capturing(), !local);
        h.input(Input::Up(p));
        h.input(Input::Command(HostCommand::Dismiss(active)));
        assert!(!h.stage.arbiter().decision().any_expanded());
        h.ticks(180);
        let p = h.segment_center("parked");
        h.input(Input::Down(p, Gesture::Right));
        h.input(Input::Up(p));
        assert!(h.stage.menu_open());
        h.input(alert_for(next.clone(), "urgent"));
        assert_eq!(h.stage.menu_open(), !local);
        if !local {
            h.input(Input::Key(island_core::stage::NavigationKey::Escape));
        }
        h.input(left_down(p));
        h.input(Input::Move(Point::new(p.x + 5., p.y)));
        assert_eq!(h.stage.capturing(), !local);
        assert_eq!(
            h.stage.arbiter().decision().expanded(target),
            Some(&Owner::Alert(next))
        );
    }
}

#[test]
fn fullscreen_and_prominent_clear_the_hover_expansion_of_a_minimal_segment() {
    let mut h = Host::new(true);
    let work = Rect::new(0., 0., 380., 700.);
    h.input(Input::Viewport(Viewport {
        monitor: work,
        work,
    }));
    for (name, priority) in [("first", 3), ("second", 2), ("third", 1)] {
        let mut item = snapshot(name, priority);
        item.views.compact_leading = Some(View::progress(0.5, None));
        h.upsert(item);
    }
    h.ticks(180);
    assert_eq!(h.segment("third").kind, SegmentKind::Minimal);
    h.input(Input::Move(h.segment_center("third")));
    advance_by(&mut h, Duration::from_millis(300));
    assert_eq!(h.segment("third").kind, SegmentKind::Compact);
    h.input(Input::Foreground(Foreground::Fullscreen));
    advance_by(&mut h, Duration::from_millis(150));
    h.input(fullscreen_hide(false));
    assert_eq!(h.segment("third").kind, SegmentKind::Minimal);
    enable_prominent(&mut h);
    h.input(Input::Leave);
    h.ticks(180);
    h.input(Input::Move(h.segment_center("third")));
    advance_by(&mut h, Duration::from_millis(300));
    assert_eq!(h.segment("third").kind, SegmentKind::Compact);
    h.input(alert("active", "urgent"));
    for hide in [false, true] {
        h.input(fullscreen_hide(hide));
        h.input(Input::Leave);
        h.ticks(180);
        assert_eq!(h.segment("third").kind, SegmentKind::Minimal);
        h.input(Input::Move(h.segment_center("third")));
        advance_by(&mut h, Duration::from_millis(300));
        assert_eq!(h.segment("third").kind, SegmentKind::Minimal);
    }
}

#[test]
fn pause_and_resume_preserve_a_pending_fullscreen_edge() {
    let mut h = Host::new(true);
    h.input(Input::Foreground(Foreground::Fullscreen));
    let deadline = h.stage.next_deadline();
    h.input(Input::Hidden(true));
    advance_by(&mut h, Duration::from_millis(100));
    h.input(Input::Foreground(Foreground::Fullscreen));
    assert_eq!(h.stage.next_deadline(), deadline);
    advance_by(&mut h, Duration::from_millis(50));
    h.input(Input::Hidden(false));
    assert!(h.stage.arbiter().hidden());
    assert_eq!(h.stage.next_deadline(), None);
    h.input(Input::Hidden(true));
    h.input(fullscreen_hide(false));
    assert!(h.stage.arbiter().hidden());
    h.input(Input::Hidden(false));
    assert!(!h.stage.arbiter().hidden());
}

#[test]
fn an_occluded_hide_sleeps_and_reveals_the_exception_from_zero_opacity() {
    let mut h = Host::new(false);
    enable_prominent(&mut h);
    h.upsert(snapshot("main", 1));
    h.ticks(180);
    h.input(Input::Foreground(Foreground::Fullscreen));
    advance_by(&mut h, Duration::from_millis(150));
    assert!(!h.stage.is_settled());
    h.stage.settle_occluded_hidden();
    assert!(h.stage.frame().blobs.is_empty());
    assert!(h.stage.is_settled());
    assert_eq!(h.ticks(4), 0);
    assert_eq!(h.stage.next_deadline(), None);

    h.input(alert("urgent", "urgent"));
    assert!(h.stage.frame().blobs.is_empty());
    h.tick();
    let partial = h.blob(&BlobId::Anchor(Anchor::Dock)).opacity;
    assert!(partial > 0. && partial < 1.);
    h.stage.settle_occluded_hidden();
    assert_eq!(h.blob(&BlobId::Anchor(Anchor::Dock)).opacity, partial);
}

#[test]
fn disabling_fullscreen_hide_cancels_edges_and_reenabling_uses_the_latest_observation() {
    let confirm = Duration::from_millis(150);
    let mut h = Host::new(false);
    h.input(Input::Foreground(Foreground::Fullscreen));
    advance_by(&mut h, Duration::from_millis(149));
    h.input(fullscreen_hide(false));
    assert_eq!(h.stage.next_deadline(), None);
    advance_by(&mut h, confirm);
    assert!(!h.stage.arbiter().hidden());
    h.input(Input::Foreground(Foreground::Normal));
    h.input(Input::Foreground(Foreground::Fullscreen));
    assert_eq!(h.stage.next_deadline(), None);

    h.input(fullscreen_hide(true));
    assert!(h.stage.arbiter().hidden());
    assert_eq!(h.stage.next_deadline(), None);
    h.input(Input::Foreground(Foreground::Normal));
    h.input(fullscreen_hide(false));
    assert!(!h.stage.arbiter().hidden());
    assert_eq!(h.stage.next_deadline(), None);
    advance_by(&mut h, confirm);
    h.input(fullscreen_hide(true));
    assert!(!h.stage.arbiter().hidden());
    assert_eq!(h.stage.next_deadline(), None);

    h.input(fullscreen_hide(false));
    h.input(Input::Foreground(Foreground::Fullscreen));
    let deadline = h.now + confirm;
    advance_by(&mut h, Duration::from_millis(100));
    h.input(fullscreen_hide(true));
    assert!(!h.stage.arbiter().hidden());
    assert_eq!(h.stage.next_deadline(), Some(deadline));
    h.input(Input::Foreground(Foreground::Normal));
    assert_eq!(h.stage.next_deadline(), None);
}

#[test]
fn maximized_windows_outside_the_allowlist_fold_only_the_dock_and_keep_auto_hide_unchanged() {
    let mut h = Host::new(false);
    h.input(Input::AutoHideDelay(AutoHideDelay::from_secs(10).unwrap()));
    h.input(restore(id("parked"), Placement::clamped(0.25, 0.5)));
    h.upsert(snapshot("parked", 1));
    h.upsert(snapshot("live", 1));
    h.ticks(180);
    let dock = dock_rect(&h);
    let parked = h.center(h.anchor("parked"));
    h.input(Input::Foreground(Foreground::Maximized));
    assert_eq!(h.stage.next_deadline(), None);
    assert_eq!(h.ticks(180), 0);
    h.input(Input::HidePolicy(
        HidePolicy {
            maximized: true,
            ..Default::default()
        },
        None,
    ));
    h.ticks(180);
    assert!(!h.stage.arbiter().hidden());
    assert_eq!(h.center(h.anchor("parked")), parked);
    let bar = dock_rect(&h);
    near(bar.height, 8.);
    near(bar.y, viewport().work.y);
    assert_eq!(h.stage.next_deadline(), None);
    assert_eq!(h.ticks(144), 0);
    h.input(Input::Move(bar.midpoint()));
    advance_by(&mut h, Duration::from_millis(200));
    h.input(Input::Leave);
    h.ticks(180);
    assert_eq!(dock_rect(&h), dock);
    let deadline = h.stage.next_deadline();
    let mut policy = h.stage.hide_policy().clone();
    policy.fullscreen_allowlist = ["player.exe".into()].into();
    h.input(Input::HidePolicy(policy, Some(Foreground::Maximized)));
    assert!(deadline.is_some());
    assert_eq!(h.stage.next_deadline(), deadline);
    h.ticks(360);
    assert_eq!(dock_rect(&h), bar);
    h.input(Input::Hidden(true));
    assert!(h.stage.concealed());
    h.input(Input::Hidden(false));
    h.ticks(180);
    assert_eq!(dock_rect(&h), bar);
    h.input(Input::Move(bar.midpoint()));
    advance_by(&mut h, Duration::from_millis(200));
    h.input(Input::Leave);
    assert!(h.stage.next_deadline().is_some());
    h.input(Input::Foreground(Foreground::Normal));
    h.ticks(180);
    assert_eq!(dock_rect(&h), dock);
    assert_eq!(h.stage.next_deadline(), None);
    assert_eq!(h.ticks(720), 0);
}

#[test]
fn enabling_hide_and_allowing_the_current_app_together_preserves_active_alerts() {
    let mut h = Host::new(true);
    h.input(fullscreen_hide(false));
    h.input(Input::Foreground(Foreground::Fullscreen));
    advance_by(&mut h, Duration::from_millis(150));
    h.input(alert("first", "alert"));
    let policy = HidePolicy {
        fullscreen_allowlist: ["app.exe".into()].into(),
        ..Default::default()
    };
    h.input(Input::HidePolicy(policy.clone(), Some(Foreground::Normal)));
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("first")))
    );
    h.input(Input::Foreground(Foreground::Fullscreen));
    h.now += Duration::from_millis(150);
    h.input(Input::HidePolicy(policy, Some(Foreground::Normal)));
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("first")))
    );
}

#[test]
fn switching_window_modes_debounces_the_latest_target_and_keeps_alerts_visible_when_maximized() {
    let mut h = Host::new(true);
    enable_prominent(&mut h);
    h.input(Input::HidePolicy(
        HidePolicy {
            maximized: true,
            ..Default::default()
        },
        None,
    ));
    h.input(Input::Foreground(Foreground::Maximized));
    advance_by(&mut h, Duration::from_millis(100));
    h.input(Input::Foreground(Foreground::Fullscreen));
    advance_by(&mut h, Duration::from_millis(100));
    assert!(!h.stage.arbiter().hidden());
    advance_by(&mut h, Duration::from_millis(50));
    h.input(alert("active", "urgent"));
    assert!(h.stage.arbiter().hidden() && !h.stage.concealed());
    h.input(Input::Foreground(Foreground::Maximized));
    advance_by(&mut h, Duration::from_millis(150));
    assert!(!h.stage.arbiter().hidden());
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("active")))
    );
    h.input(Input::Command(HostCommand::Dismiss(id("active"))));
    h.ticks(600);
    near(dock_rect(&h).height, 8.);
    h.input(alert("second", "alert"));
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("second")))
    );
}

#[test]
fn motion_overrides_take_effect_on_screen_and_remember_the_system_setting() {
    use island_core::stage::ReducedMotionPolicy::{Full, Reduced, System};
    let mut h = Host::new(false);
    h.upsert(snapshot("main", 1));
    h.ticks(180);
    let resting = dock_rect(&h);
    h.input(Input::Move(resting.midpoint()));
    for (input, scale) in [
        (Input::ReducedMotion(false), 1.025),
        (Input::ReducedMotionPolicy(Reduced), 1.),
        (Input::ReducedMotion(true), 1.),
        (Input::ReducedMotionPolicy(Full), 1.025),
        (Input::ReducedMotion(false), 1.025),
        (Input::ReducedMotion(true), 1.025),
        (Input::ReducedMotionPolicy(System), 1.),
        (Input::ReducedMotion(false), 1.025),
    ] {
        h.input(input);
        h.ticks(180);
        near(dock_rect(&h).width, resting.width * scale);
        assert_eq!(h.ticks(2), 0);
    }
}

#[test]
fn compact_waits_twenty_ms_for_idle_and_a_new_activity_cancels_that_shrink() {
    let mut h = Host::new(false);
    h.upsert(snapshot("first", 1));
    h.ticks(180);
    let original = dock_rect(&h);
    let wait = Duration::from_millis(20);
    h.input(Input::Command(HostCommand::End(id("first"))));
    assert_eq!(h.stage.next_deadline(), Some(h.now + wait));
    advance_by(&mut h, Duration::from_millis(19));
    assert_eq!(dock_rect(&h), original);
    h.upsert(snapshot("replacement", 1));
    for _ in 0..180 {
        h.tick();
        assert_eq!(dock_rect(&h), original);
    }
    h.input(Input::Command(HostCommand::End(id("replacement"))));
    assert_eq!(h.stage.next_deadline(), Some(h.now + wait));
    advance_by(&mut h, wait);
    assert_eq!(dock_rect(&h), original);
    h.tick();
    assert!(dock_rect(&h).width < original.width);
    h.ticks(180);
    assert_eq!(dock_rect(&h).width, 96.);
    assert_eq!(dock_rect(&h).height, 24.);
    assert!(h.stage.is_settled());
    assert_eq!(h.stage.next_deadline(), None);
    assert_eq!(h.ticks(180), 0);
}

#[test]
fn custom_expansion_keeps_the_bridge_during_speed_limited_travel() {
    use island_core::DockPosition::*;
    for position in [TopCenter, BottomCenter, LeftCenter, RightCenter] {
        let mut h = Host::new(false);
        h.input(Input::DockPosition(position));
        let mut main = snapshot("main", 1);
        main.views.expanded.width = Some(f32::MAX);
        main.views.expanded.height = Some(f32::MAX);
        h.upsert(main.clone());
        h.ticks(180);
        let connected = |h: &Host| {
            let card = h.blob(&CARD).contour;
            let gap = contour_gap(h.blob(&DOCK).contour, card);
            let k = coupling(h, &DOCK, &CARD).unwrap();
            assert!(gap * 2. < k, "{position:?} gap={gap} k={k} card={card:?}");
        };
        for frames in [15, 42] {
            for input in [Input::OpenActivity(id("main"), false), Input::OutsideDown] {
                h.input(input);
                for _ in 0..frames {
                    connected(&h);
                    advance_by(&mut h, Duration::from_millis(10));
                }
            }
            assert_eq!(h.stage.frame().blobs.len(), 1);
        }
        h.input(Input::OpenActivity(id("main"), false));
        h.ticks(180);
        let card = h.blob(&CARD).contour.rect();
        if position == TopCenter {
            near(card.width, viewport().monitor.width - 32.);
            near(card.height, viewport().work.height - 56.);
        }
        main.views.expanded.width = None;
        main.views.expanded.height = None;
        h.upsert(main);
        assert_eq!(h.blob(&CARD).contour.rect(), card);
        for _ in 0..180 {
            h.tick();
            connected(&h);
        }
        near(h.blob(&CARD).contour.rect().width, 380.);
        assert_eq!(h.ticks(144), 0);
    }
}

#[test]
fn collapse_retraces_expansion_even_when_interrupted() {
    for (sibling, duration, ms, custom) in [
        (false, 420, 10, false),
        (true, 420, 10, false),
        (true, 150, 10, false),
        (true, 420, 20, false),
        (false, 150, 10, true),
        (true, 300, 10, true),
    ] {
        let mut h = Host::new(false);
        let mut main = keyed_snapshot("main", 2);
        if custom {
            main.views.expanded.height = Some(900.);
            main.views.expanded.width = Some(1400.);
            main.views.compact_trailing = Some(View::symbol("Play"));
        }
        main.views.expanded.bottom = Some(View::button(View::symbol("Clock")).key("button"));
        h.upsert(main);
        if sibling {
            h.upsert(keyed_snapshot("second", 1));
        }
        h.ticks(180);
        let compact = dock_rect(&h);
        h.input(Input::OpenActivity(id("main"), false));
        let sample = |h: &Host| {
            let card = h.blob(&CARD);
            assert_eq!(card.opacity, 1.);
            let c = card.contour;
            let r = element(h, &id("main")).1;
            let mut button = (0., 0.);
            h.stage.draw_commands(|cmd| {
                if matches!(cmd.paint, Paint::Button(_)) {
                    // 延迟边界前后可能相差数纳秒，只比较可见按钮的缩放。
                    button = (cmd.opacity, cmd.scale * cmd.opacity);
                }
            });
            [
                c.center.x,
                c.center.y,
                c.blob.width,
                c.blob.height,
                c.blob.radius,
                card.shadows.key.sigma,
                h.segment("main").rect.width,
                r.x,
                r.y,
                r.width,
                r.height,
                c.blob.exponent,
                button.0,
                button.1,
            ]
        };
        let step = Duration::from_millis(ms);
        let frames = (duration / ms) as usize;
        let opening: Vec<_> = (0..frames)
            .map(|_| {
                advance_by(&mut h, step);
                sample(&h)
            })
            .collect();
        if duration == 420 {
            h.ticks(180);
        }
        let check = |h: &Host, frame: usize| {
            let actual = sample(h);
            for (i, (a, b)) in actual.into_iter().zip(opening[frame - 1]).enumerate() {
                assert!(
                    (a - b).abs() < if i >= 11 { 0.002 } else { 0.06 },
                    "sibling={sibling} frame={frame} index={i}: {a} vs {b}"
                );
            }
        };
        // 收起中段、内容已经隐去的末段各重开一次，再完整收回。
        for turn in [11, 1, 0] {
            // 同一胶囊来回切换单元，横向让行不应累加；仍与最初的展开逐帧对照。
            if sibling && duration == 420 && turn == 0 {
                for name in ["second", "main"] {
                    h.input(Input::OpenActivity(id(name), false));
                    for _ in 0..frames {
                        advance_by(&mut h, step);
                    }
                    h.ticks(180);
                }
            }
            h.input(Input::OutsideDown);
            for frame in (turn + 1..=frames).rev() {
                assert!(!h.blob(&CARD).interactive);
                check(&h, frame);
                advance_by(&mut h, step);
            }
            if turn > 0 {
                h.input(Input::OpenActivity(id("main"), false));
                check(&h, turn);
                for frame in turn + 1..=frames {
                    advance_by(&mut h, step);
                    check(&h, frame);
                }
            }
        }
        assert_eq!(h.stage.frame().blobs.len(), 1);
        assert_eq!(dock_rect(&h), compact);
        h.ticks(180);
        assert_eq!(h.ticks(144), 0);
    }
}

#[test]
fn expansion_collapses_only_the_selected_slot_and_keeps_its_sibling_live() {
    for (selected, sibling) in [("main", "second"), ("second", "main")] {
        let mut h = Host::new(false);
        h.upsert(keyed_snapshot("main", 2));
        h.upsert(keyed_snapshot("second", 1));
        h.ticks(180);
        let anchor = BlobId::Anchor(Anchor::Dock);
        let panel = BlobId::Expanded(Anchor::Dock);
        let selected_slot = h.segment(selected).rect;
        let sibling_slot = h.segment(sibling).rect;
        h.click(selected_slot.midpoint());
        assert_eq!(h.blob(&panel).contour.rect(), selected_slot);
        for _ in 0..200 {
            h.tick();
            element(&h, &id(selected));
            assert_eq!(element(&h, &id(sibling)).0, anchor);
        }
        let dock = h.blob(&anchor);
        assert!(dock.interactive && dock.opacity == 1.);
        assert_eq!(
            (dock.contour.blob.height, dock.contour.blob.radius),
            (34., 17.)
        );
        let collapsed = h.segment(selected).rect;
        near(collapsed.width, 0.);
        near(h.segment(sibling).rect.width, sibling_slot.width);
        near(h.blob(&panel).contour.center.x, collapsed.midpoint().x);
        near(contour_gap(dock.contour, h.blob(&panel).contour), 6.);
        assert_eq!(coupling(&h, &panel, &anchor), Some(20.));
        let mut updated = keyed_snapshot(sibling, 1);
        updated.views.compact_leading = Some(View::text("b", TextStyle::Label).key("element"));
        h.upsert(updated);
        h.ticks(180);
        let mut latest = false;
        h.stage.draw_commands(|c| {
            latest |= c.blob == &anchor
                && matches!(c.paint,Paint::Text(t) if t.text.content.as_ref()=="b")
        });
        assert!(latest);
        let closed = h.segment_center(selected);
        h.click(closed);
        h.ticks(180);
        assert!(!h.stage.arbiter().decision().any_expanded());
        near(h.segment(selected).rect.width, selected_slot.width);
    }
}

#[test]
fn switching_segments_preserves_ink_across_shared_and_distinct_anchors() {
    for detached in [false, true] {
        let mut h = Host::new(false);
        if detached {
            h.input(restore(id("second"), Placement::clamped(0.8, 0.5)));
        }
        h.upsert(keyed_snapshot("main", 2));
        h.upsert(keyed_snapshot("second", 1));
        h.ticks(240);
        h.click(h.segment_center("main"));
        h.ticks(200);
        let old = BlobId::Expanded(Anchor::Dock);
        assert_eq!(element(&h, &id("main")).0, old);
        let before = h.blob(&old).contour.rect();
        let second_slot = h.segment("second").rect;
        let second = h.anchor("second");
        let panel = BlobId::Expanded(second);
        let main_pos = element(&h, &id("main")).1.midpoint();
        let second_pos = element(&h, &id("second")).1.midpoint();
        h.click(second_slot.midpoint());
        assert_eq!(
            h.stage.arbiter().decision().expanded(second),
            Some(&Owner::Activity(id("second")))
        );
        if detached {
            assert_eq!(h.blob(&panel).contour.rect(), second_slot);
            // 跨岛单击只触发原阅读区的移出计时，不能立刻抢占它。
            assert!(h.blob(&old).interactive);
            assert_eq!(
                h.stage.collapse_deadline(),
                Some(h.now + Duration::from_millis(450))
            );
        } else {
            assert_eq!(old, panel);
            assert_eq!(h.blob(&panel).contour.rect(), before);
        }
        assert!(element(&h, &id("main")).1.midpoint().distance(main_pos) < 0.01);
        assert!(element(&h, &id("second")).1.midpoint().distance(second_pos) < 0.01);
        for _ in 0..200 {
            h.tick();
            element(&h, &id("main"));
            element(&h, &id("second"));
        }
        if detached {
            assert!(h.stage.frame().blobs.iter().all(|b| b.id != old));
        } else {
            near(
                h.blob(&panel).contour.center.x,
                h.segment_center("second").x,
            );
            assert!(h.blob(&panel).contour.center.x > before.midpoint().x);
        }
        assert_eq!(element(&h, &id("main")).0, BlobId::Anchor(Anchor::Dock));
        assert_eq!(element(&h, &id("second")).0, panel);
    }
}

#[test]
fn dock_alerts_keep_a_short_resident_in_full_compact_and_prominent_does_not_restore_user_expansion()
{
    for channel in ["alert", "urgent"] {
        let mut h = Host::new(false);
        enable_prominent(&mut h);
        h.upsert(keyed_snapshot("short", 1));
        h.ticks(180);
        let compact = dock_rect(&h);
        assert_eq!(compact.width, 168.);
        if channel == "urgent" {
            h.click(compact.midpoint());
            h.ticks(180);
            assert!(
                h.stage
                    .frame()
                    .blobs
                    .iter()
                    .all(|b| b.id != BlobId::Anchor(Anchor::Dock))
            );
        }
        h.input(alert("incoming", channel));
        let deadline = h.stage.arbiter().next_deadline().unwrap();
        h.input(Input::OutsideDown);
        for _ in 0..180 {
            h.tick();
            if channel == "alert" {
                assert_eq!(dock_rect(&h), compact);
            }
        }
        let anchor = h.blob(&BlobId::Anchor(Anchor::Dock));
        assert_eq!(anchor.contour.rect(), compact);
        assert!(anchor.interactive);
        assert_eq!(anchor.opacity, 1.);
        assert_eq!(anchor.owner, Some(Owner::Activity(id("short"))));
        near(
            contour_gap(
                anchor.contour,
                h.blob(&BlobId::Expanded(Anchor::Dock)).contour,
            ),
            6.,
        );
        // 岛外连点、输入窗收到落在轮廓外的按下，以及先到的失焦消息都不能提前结束提醒。
        h.click(viewport().work.midpoint());
        h.input(Input::BeginNavigation);
        assert!(h.stage.navigating());
        h.input(Input::EndNavigation);
        h.input(Input::OutsideDown);
        assert!(!h.stage.navigating());
        assert_eq!(h.stage.arbiter().next_deadline(), Some(deadline));
        assert_eq!(
            h.stage.arbiter().decision().expanded(Anchor::Dock),
            Some(&Owner::Alert(id("incoming")))
        );
        assert!(h.stage.drain_events().next().is_none());
        let left = deadline - h.now;
        advance_by(&mut h, left);
        h.ticks(180);
        assert!(!h.stage.arbiter().decision().any_expanded());
        assert_eq!(
            h.stage.drain_events().collect::<Vec<_>>(),
            [StageEvent::AlertEnded(
                id("incoming"),
                0,
                AlertEndReason::Timeout
            )]
        );
    }
}

#[test]
fn clicking_a_sibling_queues_the_banner_with_remaining_stay_then_its_anchor_dismisses_it() {
    let mut h = Host::new(true);
    h.upsert(snapshot("main", 2));
    h.upsert(snapshot("second", 1));
    h.ticks(180);
    h.input(alert("first", "alert"));
    h.input(alert("other", "alert"));
    h.ticks(100);
    h.input(Input::ExpandOnHover(true));
    h.input(Input::Move(h.segment_center("second")));
    advance_by(&mut h, Duration::from_millis(300));
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("first")))
    );
    let remaining = h.stage.arbiter().next_deadline().unwrap() - h.now;
    h.click(h.segment_center("second"));
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Activity(id("second")))
    );
    assert!(h.stage.drain_events().next().is_none());
    h.ticks(180);
    h.input(Input::OutsideDown);
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("first")))
    );
    assert_eq!(h.stage.arbiter().next_deadline(), Some(h.now + remaining));
    h.ticks(100);
    let blank = h.blob(&BlobId::Anchor(Anchor::Dock)).contour.rect();
    h.click(Point::new(blank.midpoint().x, blank.y + 1.));
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("other")))
    );
    assert_eq!(
        h.stage.drain_events().collect::<Vec<_>>(),
        [StageEvent::AlertEnded(id("first"), 0, AlertEndReason::User)]
    );
}

fn assert_fullscreen_frame(h: &Host, active: &ActivityId) {
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(active.clone()))
    );
    for b in &h.stage.frame().blobs {
        assert!(
            matches!(
                b.id,
                BlobId::Anchor(Anchor::Dock) | BlobId::Expanded(Anchor::Dock)
            ),
            "unexpected fullscreen Blob {:?} at {:?}",
            b.id,
            h.now
        );
        if matches!(b.id, BlobId::Expanded(_)) {
            assert_eq!(b.owner, Some(Owner::Alert(active.clone())));
        }
    }
    h.stage.draw_commands(|cmd| {
        if *cmd.blob == BlobId::Anchor(Anchor::Dock) {
            assert_eq!(*cmd.owner, Owner::Activity(id("main")));
        } else {
            assert_eq!(*cmd.blob, BlobId::Expanded(Anchor::Dock));
            assert_eq!(
                *cmd.owner,
                Owner::Alert(active.clone()),
                "old content leaked at {:?}",
                h.now
            );
        }
    });
}

#[test]
fn hidden_prominents_expose_only_the_current_content_even_across_an_interrupted_hide() {
    let parked = other_snapshot("parked", 1);
    for originally_open in [None, Some(id("main")), Some(parked.id.clone())] {
        let mut h = Host::new(false);
        enable_prominent(&mut h);
        h.input(restore(parked.id.clone(), Placement::clamped(0.75, 0.6)));
        h.upsert(parked.clone());
        h.upsert(snapshot("main", 2));
        h.ticks(240);
        let expires = originally_open.is_none();
        let queued = originally_open != Some(id("main"));
        if let Some(activity) = originally_open {
            let anchor = h.stage.anchor_for(&activity).unwrap();
            h.click(h.center(anchor));
            h.ticks(180);
            h.input(Input::Foreground(Foreground::Fullscreen));
            advance_by(&mut h, Duration::from_millis(150));
            h.tick();
        } else {
            h.input(Input::Foreground(Foreground::Fullscreen));
            h.ticks(180);
        }
        h.input(alert("first", "urgent"));
        if queued {
            h.input(alert("second", "urgent"));
        }
        for _ in 0..180 {
            h.tick();
            assert_fullscreen_frame(&h, &id("first"));
        }
        assert_eq!(h.blob(&BlobId::Expanded(Anchor::Dock)).opacity, 1.);
        if expires {
            let left = h.stage.arbiter().next_deadline().unwrap() - h.now;
            advance_by(&mut h, left);
        } else {
            h.input(Input::Command(HostCommand::Dismiss(id("first"))));
        }
        if !queued {
            assert!(!h.stage.arbiter().decision().any_expanded());
            h.tick();
            h.input(alert("second", "urgent"));
        }
        assert_eq!(
            h.stage.arbiter().decision().expanded(Anchor::Dock),
            Some(&Owner::Alert(id("second")))
        );
        for _ in 0..180 {
            h.tick();
            assert_fullscreen_frame(&h, &id("second"));
        }
        assert_eq!(h.blob(&BlobId::Expanded(Anchor::Dock)).opacity, 1.);
        h.input(Input::Command(HostCommand::Dismiss(id("second"))));
        h.ticks(180);
        assert!(h.stage.frame().blobs.is_empty() && h.stage.is_settled());
        assert_eq!(h.stage.next_deadline(), None);
    }
}

#[test]
fn updating_a_hidden_detached_blob_during_a_settled_prominent_preserves_its_deadline_and_placement()
{
    for reduced in [false, true] {
        let mut h = Host::new(reduced);
        enable_prominent(&mut h);
        let placement = Placement::clamped(0.25, 0.7);
        let mut parked = other_snapshot("parked", 1);
        h.input(restore(parked.id.clone(), placement));
        h.upsert(parked.clone());
        h.upsert(snapshot("main", 2));
        h.ticks(240);
        let detached = BlobId::Anchor(h.stage.anchor_for(&parked.id).unwrap());
        let original = h.blob(&detached).contour.center;
        let original_width = h.blob(&detached).contour.blob.width;
        assert_eq!(original, viewport().restore(placement));

        h.input(Input::Foreground(Foreground::Fullscreen));
        h.ticks(180);
        let active = id("prominent");
        let deadline = Some(h.now + Duration::from_secs(30));
        h.input(alert("prominent", "urgent"));
        h.ticks(240);
        assert_fullscreen_frame(&h, &active);
        assert_eq!(h.stage.frame().blobs.len(), 2);
        assert!(h.stage.is_settled());
        assert_eq!(h.stage.next_deadline(), deadline);
        assert_eq!(h.ticks(4), 0);

        let latest = "latest";
        parked.views.compact_leading =
            Some(View::text(latest, TextStyle::Label).frame(Some(132.), None));
        parked.views.compact_trailing = Some(View::symbol("Clock"));
        h.upsert(parked);
        assert!(h.stage.is_settled());
        assert_eq!(h.ticks(180), 0, "hidden snapshot update requested a frame");
        assert!(h.stage.is_settled());
        assert_fullscreen_frame(&h, &active);
        assert_eq!(h.stage.next_deadline(), deadline);
        assert_eq!(h.stage.arbiter().next_deadline(), deadline);

        h.input(Input::Foreground(Foreground::Normal));
        h.ticks(240);
        assert_eq!(h.blob(&detached).contour.center, original);
        assert!(h.blob(&detached).contour.blob.width > original_width);
        let mut texts = Vec::new();
        h.stage.draw_commands(|cmd| {
            if cmd.blob == &detached
                && let Paint::Text(run) = cmd.paint
            {
                texts.push(run.text.content.as_ref());
            }
        });
        assert_eq!(texts, [latest]);
        assert!(
            h.stage
                .drain_events()
                .all(|e| !matches!(e, StageEvent::Placements(_)))
        );
    }
}

fn wheel(h: &mut Host) {
    let primary = h.center(Anchor::Dock);
    h.input(Input::Wheel {
        point: primary,
        delta: 120,
    });
}

fn two_on_demand(reduced: bool) -> Host {
    let mut h = Host::new(reduced);
    h.input(Input::Configure("test".into(), manual_policy()));
    for (name, priority) in [("a", 2), ("b", 1)] {
        let mut a = keyed_snapshot(name, priority);
        a.channel = "manual".into();
        a.views.compact_trailing = Some(View::text(name, TextStyle::Metric));
        h.upsert(a);
    }
    h
}

#[test]
fn on_demand_wheel_over_a_shrunken_anchor_releases_its_expansion_but_not_over_expanded() {
    for reduced in [false, true] {
        let mut h = two_on_demand(reduced);
        h.click(h.center(Anchor::Dock));
        h.ticks(180);
        let initial = dock_rect(&h);
        h.click(h.segment_center("a"));
        h.ticks(180);
        assert!(dock_rect(&h).width < initial.width);
        let expanded = h.blob(&BlobId::Expanded(Anchor::Dock)).contour.center;
        h.input(Input::Wheel {
            point: expanded,
            delta: 120,
        });
        assert_eq!(
            h.stage.arbiter().decision().expanded(Anchor::Dock),
            Some(&Owner::Activity(id("a")))
        );
        wheel(&mut h);
        assert_eq!(owners(&h, Anchor::Dock), [Owner::Activity(id("b"))]);
        assert!(!h.stage.arbiter().decision().any_expanded());
        h.ticks(180);
        let p = h.segment_center("b");
        assert_eq!(
            h.stage.hit_test(p).unwrap().owner,
            Some(Owner::Activity(id("b")))
        );
        h.click(p);
        h.ticks(180);
        assert_eq!(
            h.stage.arbiter().decision().expanded(Anchor::Dock),
            Some(&Owner::Activity(id("b")))
        );
        h.input(Input::Wheel {
            point: h.center(Anchor::Dock),
            delta: -120,
        });
        assert_eq!(owners(&h, Anchor::Dock), [Owner::Activity(id("a"))]);
        assert!(!h.stage.arbiter().decision().any_expanded());
    }
}

#[test]
fn on_demand_wheel_preserves_an_unrelated_expansion_and_the_selected_segment_can_detach() {
    for detached in [false, true] {
        let mut h = two_on_demand(false);
        if detached {
            h.input(restore(id("reader"), Placement::clamped(0.25, 0.7)));
        }
        h.upsert(snapshot("reader", 3));
        h.ticks(180);
        h.click(h.segment_center("reader"));
        h.ticks(180);
        wheel(&mut h);
        h.ticks(21);
        wheel(&mut h);
        assert_eq!(
            h.stage.arbiter().decision().expanded(h.anchor("reader")),
            Some(&Owner::Activity(id("reader")))
        );
        assert_eq!(h.anchor("b"), Anchor::Dock);
        h.input(Input::OutsideDown);
        h.ticks(180);
        let at = h.segment_center("b");
        let to = Point::new(at.x, 400.);
        h.input(left_down(at));
        h.input(Input::Move(to));
        h.ticks(180);
        h.input(Input::Up(to));
        assert!(matches!(h.anchor("b"), Anchor::Detached(_)));
        h.ticks(180);
        wheel(&mut h);
        assert_eq!(h.anchor("a"), Anchor::Dock);
        h.input(Input::Leave);
        let due = h.now + Duration::from_secs(3);
        assert_eq!(h.stage.arbiter().next_deadline(), Some(due));
        h.stage.expire(due);
        assert_eq!(h.stage.anchor_for(&id("a")), None);
        assert!(matches!(h.anchor("b"), Anchor::Detached(_)));
    }
}

#[test]
fn on_demand_wheel_discards_partial_notches_from_cooldown_leave_and_other_blobs() {
    let mut h = two_on_demand(true);
    h.input(restore(id("other"), Placement::clamped(0.25, 0.7)));
    h.upsert(snapshot("other", 3));
    h.ticks(180);
    let dock = h.center(Anchor::Dock);
    let other = h.segment_center("other");
    let scroll = |h: &mut Host, point, delta| h.input(Input::Wheel { point, delta });
    scroll(&mut h, dock, 120);
    advance_by(&mut h, Duration::from_millis(139));
    scroll(&mut h, dock, -60);
    advance_by(&mut h, Duration::from_millis(1));
    scroll(&mut h, dock, 120);
    assert_eq!(owners(&h, Anchor::Dock), [Owner::Activity(id("b"))]);
    h.ticks(180);
    scroll(&mut h, dock, 60);
    h.input(Input::Leave);
    scroll(&mut h, dock, 60);
    assert_eq!(owners(&h, Anchor::Dock), [Owner::Activity(id("b"))]);
    scroll(&mut h, other, 60);
    scroll(&mut h, dock, -60);
    assert_eq!(owners(&h, Anchor::Dock), [Owner::Activity(id("b"))]);
    scroll(&mut h, dock, -60);
    assert_eq!(owners(&h, Anchor::Dock), [Owner::Activity(id("a"))]);
    h.ticks(180);
    scroll(&mut h, dock, 60);
    h.input(Input::Hidden(true));
    h.input(Input::Hidden(false));
    scroll(&mut h, dock, 60);
    h.input(Input::Configure("test".into(), manual_policy()));
    scroll(&mut h, dock, 60);
    assert!(h.stage.arbiter().decision().dock.is_empty());
    // 进入黑条时也要丢弃上次半格；黑条上的整格不能唤出按需项。
    h.input(Input::AutoHideDock(true));
    h.input(Input::Leave);
    h.ticks(900);
    let bar = h.center(Anchor::Dock);
    scroll(&mut h, bar, 120);
    h.ticks(180);
    assert_eq!(dock_rect(&h).height, 8.);
    h.input(Input::Move(Point::new(bar.x + 1., bar.y)));
    h.ticks(180);
    assert_eq!(h.center(Anchor::Dock), dock);
    scroll(&mut h, dock, 60);
    assert!(h.stage.arbiter().decision().dock.is_empty());
    scroll(&mut h, dock, 60);
    assert_eq!(owners(&h, Anchor::Dock), [Owner::Activity(id("a"))]);
}

#[test]
fn navigation_from_the_bar_focuses_the_first_available_on_demand_member() {
    use island_core::stage::NavigationKey;

    for (reduced, parked, expected) in [(false, false, "a"), (true, true, "b")] {
        let mut h = two_on_demand(reduced);
        if parked {
            h.input(restore(id("a"), Placement::clamped(0.25, 0.7)));
        }
        h.input(Input::AutoHideDock(true));
        h.ticks(900);
        assert!(h.stage.can_navigate());
        assert!(h.stage.arbiter().decision().dock.is_empty());
        h.input(Input::BeginNavigation);
        assert!(!h.stage.can_navigate());
        h.input(Input::BeginNavigation);
        assert_eq!(owners(&h, Anchor::Dock), [Owner::Activity(id(expected))]);
        assert!(!h.stage.arbiter().decision().any_expanded());
        h.input(Input::Leave);
        h.ticks(480);
        assert_eq!(h.stage.next_deadline(), None);
        let dock = BlobId::Anchor(Anchor::Dock);
        let ring = h.stage.focus_ring().unwrap();
        if parked {
            assert_eq!(ring.outline_of, Some(dock));
        } else {
            // 三点不属于正文，也不参与键盘轮换。焦点环只能包住将由 Enter 打开的单元。
            assert_eq!(ring.outline_of, None);
            let rect = h.segment(expected).rect;
            super::menu_navigation::ring(&h, rect, rect.height * 0.5);
        }
        h.input(Input::Key(NavigationKey::Enter));
        assert_eq!(
            h.stage.arbiter().decision().expanded(Anchor::Dock),
            Some(&Owner::Activity(id(expected)))
        );
        if parked {
            h.input(Input::Move(h.center(Anchor::Dock)));
        }
        h.input(Input::Key(NavigationKey::Escape));
        assert!(!h.stage.navigating() && h.stage.focus_ring().is_none());
        assert!(!h.stage.arbiter().decision().any_expanded());
        if parked {
            h.ticks(480);
            assert_eq!(h.stage.arbiter().next_deadline(), None);
            assert_eq!(owners(&h, Anchor::Dock), [Owner::Activity(id(expected))]);
            h.input(Input::Leave);
        }
        let due = h.now + Duration::from_secs(3);
        assert_eq!(h.stage.arbiter().next_deadline(), Some(due));
        h.stage.expire(due - Duration::from_millis(1));
        assert_eq!(owners(&h, Anchor::Dock), [Owner::Activity(id(expected))]);
        h.stage.expire(due);
        assert!(h.stage.arbiter().decision().dock.is_empty());
        assert!(h.stage.can_navigate());
    }
}

#[test]
fn on_demand_navigation_respects_hidden_off_and_existing_targets() {
    let mut h = two_on_demand(false);
    h.input(Input::AutoHideDock(true));
    let denied = |h: &mut Host| {
        h.ticks(180);
        assert!(!h.stage.can_navigate());
        h.input(Input::BeginNavigation);
        assert!(!h.stage.navigating());
        assert!(h.stage.arbiter().decision().dock.is_empty());
        assert_eq!(h.stage.next_deadline(), None);
    };
    h.input(Input::Foreground(Foreground::Fullscreen));
    denied(&mut h);
    h.input(Input::Hidden(true));
    h.input(Input::Foreground(Foreground::Normal));
    denied(&mut h);
    h.input(Input::Hidden(false));
    assert!(h.stage.can_navigate());
    let mut off = manual_policy();
    off.channels.insert(
        "manual".into(),
        ChannelPolicy::Activity {
            resident: Residency::Off,
        },
    );
    h.input(Input::Configure("test".into(), off));
    let focus_idle = |h: &mut Host| {
        h.ticks(900);
        h.input(Input::BeginNavigation);
        assert!(h.stage.navigating());
        assert!(h.stage.arbiter().decision().dock.is_empty());
        h.input(Input::EndNavigation);
    };
    focus_idle(&mut h);
    h.input(Input::Configure("test".into(), manual_policy()));
    h.upsert(snapshot("resident", 1));
    h.input(Input::BeginNavigation);
    assert_eq!(owners(&h, Anchor::Dock), [Owner::Activity(id("resident"))]);
    h.input(Input::EndNavigation);
    h.input(Input::Command(HostCommand::End(id("resident"))));
    h.input(alert("banner", "alert"));
    h.input(Input::BeginNavigation);
    assert!(h.stage.navigating());
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("banner")))
    );
    assert!(h.stage.arbiter().decision().dock.is_empty());
    h.input(Input::EndNavigation);
    h.input(Input::Unload("test".into()));
    focus_idle(&mut h);
}

#[test]
fn on_demand_keyboard_follows_the_visible_segment_and_an_absorbed_anchor_does_not_scroll() {
    use island_core::stage::NavigationKey;

    let mut h = two_on_demand(false);
    let mut b = keyed_snapshot("b", 1);
    b.channel = "manual".into();
    h.upsert(b);
    h.input(Input::BeginNavigation);
    h.input(Input::Key(NavigationKey::Enter));
    h.ticks(180);
    assert_eq!(owners(&h, Anchor::Dock), [Owner::Activity(id("a"))]);
    wheel(&mut h);
    h.input(Input::Key(NavigationKey::Space));
    h.ticks(180);
    let expanded = BlobId::Expanded(Anchor::Dock);
    assert_eq!(h.stage.focus_ring().unwrap().outline_of, Some(expanded));
    let at = viewport().dock();
    assert_eq!(h.stage.hit_test(at).unwrap().blob, expanded);
    h.input(Input::Wheel {
        point: at,
        delta: 120,
    });
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Activity(id("b")))
    );
    h.input(Input::Key(NavigationKey::Escape));
    h.ticks(180);
    assert!(h.stage.focus_ring().is_none());
    wheel(&mut h);
    assert!(h.stage.arbiter().decision().dock.is_empty());
}

#[test]
fn on_demand_remains_expanded_while_pointer_is_in_expanded_with_or_without_an_absorbed_anchor() {
    for (reduced, all_ink_migrates) in [(false, false), (false, true), (true, true)] {
        let mut h = Host::new(reduced);
        let mut a = if all_ink_migrates {
            keyed_snapshot("manual", 1)
        } else {
            snapshot("manual", 1)
        };
        a.channel = "manual".into();
        h.input(Input::Configure("test".into(), manual_policy()));
        h.upsert(a.clone());
        h.click(h.center(Anchor::Dock));
        h.ticks(180);
        h.click(h.center(Anchor::Dock));
        h.ticks(180);
        assert_eq!(
            h.stage
                .frame()
                .blobs
                .iter()
                .all(|b| b.id != BlobId::Anchor(Anchor::Dock)),
            all_ink_migrates && !reduced
        );
        let center = h.blob(&BlobId::Expanded(Anchor::Dock)).contour.center;
        h.input(Input::Move(center));
        // 开始再暂停，指针仍在展开体内，即使锚点已被吸收也不能中断操作。
        a.active = true;
        h.upsert(a.clone());
        a.active = false;
        h.upsert(a);
        h.ticks(600);
        assert_eq!(
            h.stage.arbiter().decision().dock.first().cloned(),
            Some(Owner::Activity(id("manual")))
        );
        assert_eq!(
            h.stage.arbiter().decision().expanded(Anchor::Dock),
            Some(&Owner::Activity(id("manual")))
        );
        assert_eq!(h.stage.next_deadline(), None);
    }
}

#[test]
fn a_second_wheel_notch_releases_the_only_on_demand_activity_to_idle() {
    let mut h = Host::new(true);
    h.input(Input::Configure("test".into(), manual_policy()));
    let mut a = snapshot("manual", 2);
    a.channel = "manual".into();
    h.upsert(a);
    wheel(&mut h);
    assert_eq!(
        h.stage.arbiter().decision().dock.first().cloned(),
        Some(Owner::Activity(id("manual")))
    );
    h.ticks(26);
    wheel(&mut h);
    assert!(h.stage.arbiter().decision().dock.is_empty());
    h.ticks(180);
    near(dock_rect(&h).width, 96.);
}

#[test]
fn priority_changes_sort_full_dock_members_without_evicting_the_on_demand_segment() {
    for reconfigure in [false, true] {
        let mut h = Host::new(true);
        h.input(Input::Configure("test".into(), manual_policy()));
        h.upsert(snapshot("initial", 70));
        let mut second = snapshot("manual", 60);
        second.channel = "manual".into();
        h.upsert(second);
        let fresh = ActivityId::new("other", "new");
        let mut candidate = snapshot("new", if reconfigure { 1 } else { 90 });
        candidate.id = fresh.clone();
        if reconfigure {
            h.upsert(candidate.clone());
        }
        h.ticks(180);
        wheel(&mut h);
        assert!(
            h.stage
                .arbiter()
                .decision()
                .dock
                .contains(&Owner::Activity(id("manual")))
        );
        if reconfigure {
            h.input(Input::Configure(
                "other".into(),
                PluginPolicy {
                    priority: Some(90),
                    ..Default::default()
                },
            ));
        } else {
            h.upsert(candidate);
        }
        assert_eq!(
            h.stage.arbiter().decision().dock,
            [
                Owner::Activity(fresh),
                Owner::Activity(id("initial")),
                Owner::Activity(id("manual"))
            ]
        );
    }
}

fn drift_without_click(h: &mut Host, at: Point) {
    let hit = h.stage.hit_test(at).expect("starts inside Blob");
    h.input(left_down(at));
    for dx in [2., 4., 5.] {
        let p = Point::new(at.x + dx, at.y);
        assert_eq!(h.stage.hit_test(p).as_ref(), Some(&hit));
        h.input(Input::Move(p));
        assert!(!h.stage.capturing());
    }
    h.input(Input::Up(Point::new(at.x + 5., at.y)));
}

#[test]
fn reaching_the_drag_threshold_on_an_ineligible_target_cancels_the_click() {
    let mut h = Host::new(true);
    h.input(with_peek(manual_policy()));
    let mut a = snapshot("manual", 2);
    a.channel = "manual".into();
    a.views.expanded.center = Some(View::button(View::symbol("Next")).key("button"));
    h.upsert(a);
    let idle = h.center(Anchor::Dock);
    drift_without_click(&mut h, idle);
    assert!(h.stage.arbiter().decision().dock.is_empty());
    h.click(idle);
    h.ticks(180);
    h.click(h.segment_center("manual"));
    h.ticks(180);
    let mut button = None;
    h.stage.draw_commands(|d| {
        if matches!(d.paint, Paint::Button(_)) {
            button = Some(d.rect.midpoint());
        }
    });
    drift_without_click(&mut h, button.unwrap());
    assert!(h.stage.drain_events().next().is_none());
    let anchor = h.center(Anchor::Dock);
    drift_without_click(&mut h, anchor);
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Activity(id("manual")))
    );
    h.input(Input::OutsideDown);
    h.input(alert("peek", "brief"));
    h.ticks(80);
    let peek = h
        .stage
        .segments(&BlobId::Anchor(Anchor::Dock))
        .find(|s| s.owner == &Owner::Alert(id("peek")))
        .unwrap()
        .rect
        .midpoint();
    drift_without_click(&mut h, peek);
    assert!(h.stage.drain_events().next().is_none());
    assert_eq!(
        h.stage.arbiter().decision().dock.first(),
        Some(&Owner::Alert(id("peek")))
    );
}

#[test]
fn activity_hold_wakes_a_bar_and_restarts_only_after_the_last_release() {
    for reduced in [false, true] {
        let mut h = Host::new(reduced);
        let mut first = snapshot("one", 2);
        h.upsert(first.clone());
        h.input(Input::AutoHideDock(true));
        h.ticks(700);
        near(dock_rect(&h).height, 8.);
        first.prevent_auto_hide = true;
        h.upsert(first.clone());
        let mut second = snapshot("two", 1);
        second.prevent_auto_hide = true;
        h.upsert(second.clone());
        h.ticks(700);
        assert!(h.stage.presentation(&id("one")).is_some());
        assert_eq!(h.stage.next_deadline(), None);
        assert_eq!(h.ticks(144), 0);
        first.prevent_auto_hide = false;
        h.upsert(first);
        assert_eq!(h.stage.next_deadline(), None);
        h.input(Input::Command(HostCommand::End(id("two"))));
        let due = h.now + Duration::from_secs(3);
        assert_eq!(h.stage.next_deadline(), Some(due));
        h.ticks(100);
        h.upsert(snapshot("one", 2));
        assert_eq!(h.stage.next_deadline(), Some(due));
        h.upsert(second);
        h.ticks(180);
        assert_eq!(h.stage.next_deadline(), None);
        h.input(Input::Unload("test".into()));
        h.ticks(700);
        near(dock_rect(&h).height, 8.);
    }
}

#[test]
fn activity_hold_obeys_global_policy_immediate_hide_and_window_modes() {
    let mut h = Host::new(true);
    let mut a = snapshot("live", 1);
    a.prevent_auto_hide = true;
    h.upsert(a);
    h.input(Input::AutoHideDelay(AutoHideDelay::from_secs(0).unwrap()));
    h.input(Input::AutoHideDock(true));
    let mut policy = HidePolicy {
        maximized: true,
        ..Default::default()
    };
    let shown = |h: &Host| h.stage.presentation(&id("live")).is_some();
    for allowed in [false, true] {
        policy.keep_visible_during_activity = allowed;
        h.input(Input::HidePolicy(policy.clone(), None));
        h.ticks(180);
        assert_eq!(shown(&h), allowed);
    }
    for mode in [Foreground::Maximized, Foreground::Fullscreen] {
        h.input(Input::Foreground(mode));
        h.ticks(180);
        assert!(!shown(&h));
        h.input(Input::Foreground(Foreground::Normal));
        h.ticks(180);
        assert!(shown(&h));
    }
    h.input(Input::Hidden(true));
    assert!(h.stage.concealed());
    h.input(Input::Hidden(false));
    h.ticks(180);
    assert!(shown(&h));
    h.upsert(snapshot("live", 1));
    h.ticks(180);
    assert!(!shown(&h));
}

#[test]
fn activity_hold_follows_a_parked_member_back_to_dock() {
    let mut h = Host::new(false);
    h.input(restore(
        id("parked"),
        Placement {
            edge: Some(island_core::DockEdge::Left),
            ..Placement::clamped(0., 0.45)
        },
    ));
    h.upsert(snapshot("dock", 1));
    let mut a = snapshot("parked", 1);
    h.upsert(a.clone());
    h.input(Input::AutoHideDock(true));
    h.ticks(800);
    assert!(h.stage.presentation(&id("parked")).is_none());
    h.input(Input::HidePolicy(
        HidePolicy {
            keep_visible_during_activity: false,
            maximized: true,
            ..Default::default()
        },
        Some(Foreground::Maximized),
    ));
    a.prevent_auto_hide = true;
    h.upsert(a);
    h.ticks(180);
    assert!(h.stage.presentation(&id("parked")).is_none());
    // 同次热更新还原最大化隐藏策略和活动开关，分组没有后续快照。
    h.input(Input::HidePolicy(
        HidePolicy::default(),
        Some(Foreground::Maximized),
    ));
    h.ticks(800);
    assert!(h.stage.presentation(&id("parked")).is_some());
    assert!(h.stage.presentation(&id("dock")).is_none());
    h.input(Input::ReturnMembers(vec![id("parked")]));
    h.ticks(800);
    assert!(h.stage.presentation(&id("dock")).is_some());
    assert_eq!(h.stage.next_deadline(), None);
}

#[test]
fn auto_hide_waits_for_continuous_leave_and_hover_and_keeps_detached_content() {
    let delay = |seconds| Input::AutoHideDelay(AutoHideDelay::from_secs(seconds).unwrap());
    for reduced in [false, true] {
        let mut h = Host::new(reduced);
        h.input(restore(id("parked"), Placement::clamped(0.25, 0.5)));
        h.upsert(snapshot("parked", 1));
        h.upsert(snapshot("live", 2));
        h.ticks(900);
        let dock = dock_rect(&h);
        let parked = h.center(h.anchor("parked"));
        assert_eq!(h.stage.next_deadline(), None);
        h.input(Input::AutoHideDock(true));
        h.input(Input::Move(dock.midpoint()));
        h.ticks(900);
        assert!(h.stage.presentation(&id("live")).is_some());
        h.input(Input::Leave);
        let due = h.now + Duration::from_secs(3);
        h.ticks(180);
        h.upsert(snapshot("live", 3));
        assert_eq!(h.stage.next_deadline(), Some(due));
        h.input(delay(10));
        let due = h.now + Duration::from_secs(10);
        assert_eq!(h.stage.next_deadline(), Some(due));
        h.now = due - Duration::from_millis(1);
        h.stage.expire(h.now);
        assert!(h.stage.presentation(&id("live")).is_some());
        advance_by(&mut h, Duration::from_millis(1));
        assert_eq!(h.stage.presentation(&id("live")), None);
        h.ticks(180);
        let bar = dock_rect(&h);
        near(bar.width, 64.);
        near(bar.height, 8.);
        near(bar.y, viewport().work.y);
        assert!(h.stage.hit_test(dock.midpoint()).is_none());
        assert_eq!(h.center(h.anchor("parked")), parked);
        assert!(h.stage.presentation(&id("parked")).is_some());
        h.upsert(snapshot("new", 4));
        assert_eq!(h.ticks(144), 0);
        assert_eq!(h.stage.next_deadline(), None);

        h.input(delay(0));
        h.input(Input::ExpandOnHover(true));
        let p = bar.midpoint();
        h.input(Input::Move(p));
        advance_by(&mut h, Duration::from_millis(199));
        assert!(owners(&h, Anchor::Dock).is_empty());
        // 帧时钟已过 200 ms，但队列中还有移出消息。
        h.stage.set_input_through(h.now);
        advance_by(&mut h, Duration::from_millis(10));
        h.input(Input::Leave);
        h.stage.set_input_through(Duration::MAX);
        assert_eq!(h.ticks(36), 0);
        h.input(Input::Move(p));
        advance_by(&mut h, Duration::from_millis(150));
        h.input(Input::Move(Point::new(p.x + 6., p.y)));
        advance_by(&mut h, Duration::from_millis(150));
        assert!(owners(&h, Anchor::Dock).is_empty());
        let edge = Point::new(p.x + 8., p.y);
        h.input(Input::Move(edge));
        advance_by(&mut h, Duration::from_millis(50));
        assert_eq!(
            owners(&h, Anchor::Dock),
            ["new", "live"].map(|n| Owner::Activity(id(n)))
        );
        h.ticks(180);
        assert!(!h.stage.arbiter().decision().any_expanded());
        // 恢复边距后系统补发同坐标移动，仍能移入胶囊；真正移出才立即隐藏。
        near(dock_rect(&h).y, dock.y);
        assert!(h.stage.hit_test(p).is_none());
        let deadline = h.stage.next_deadline().unwrap();
        h.input(Input::Leave);
        h.input(Input::Move(edge));
        assert_eq!(h.stage.next_deadline(), Some(deadline));
        h.input(Input::Move(dock.midpoint()));
        h.input(Input::Leave);
        h.stage.expire(h.now);
        assert!(owners(&h, Anchor::Dock).is_empty());
        h.ticks(900);
        assert_eq!(dock_rect(&h), bar);
        assert_eq!(h.stage.next_deadline(), None);
        h.input(Input::AutoHideDock(false));
        h.ticks(900);
        near(dock_rect(&h).height, 34.);
        assert_eq!(h.stage.next_deadline(), None);
    }
}

#[test]
fn alerts_reveal_the_dock_and_restart_auto_hide_only_after_timeout() {
    for level in [
        InterruptionLevel::Peek,
        InterruptionLevel::Banner,
        InterruptionLevel::Prominent,
    ] {
        let mut h = Host::new(false);
        let mut policy = PluginPolicy::default();
        policy.channels.insert(
            "notice".into(),
            ChannelPolicy::Alert {
                level,
                enabled: true,
            },
        );
        h.input(Input::Configure("test".into(), policy));
        h.upsert(snapshot("live", 1));
        h.input(Input::AutoHideDock(true));
        h.ticks(900);
        let bar = dock_rect(&h);
        near(bar.height, 8.);
        h.input(Input::Move(bar.midpoint()));
        let mut notice = AlertSnapshot::new(id("notice"), snapshot("notice", 1).views);
        notice.channel = "notice".into();
        notice.duration = Some(Duration::from_secs(8));
        h.input(Input::Command(HostCommand::Alert(Box::new(notice))));
        h.input(Input::Leave);
        let until = h.now
            + if level == InterruptionLevel::Peek {
                Duration::from_millis(1500)
            } else {
                Duration::from_secs(8)
            };
        h.ticks(180);
        let owner = Owner::Alert(id("notice"));
        if level == InterruptionLevel::Peek {
            assert_eq!(owners(&h, Anchor::Dock)[0], owner);
        } else {
            assert_eq!(
                h.blob(&BlobId::Expanded(Anchor::Dock)).owner.as_ref(),
                Some(&owner)
            );
        }
        assert_eq!(h.stage.next_deadline(), Some(until));
        h.now = until;
        h.stage.expire(until);
        assert!(
            h.stage
                .drain_events()
                .any(|e| e == StageEvent::AlertEnded(id("notice"), 0, AlertEndReason::Timeout))
        );
        h.ticks(180);
        near(dock_rect(&h).height, 34.);
        assert_eq!(
            h.stage.next_deadline(),
            Some(until + Duration::from_secs(3))
        );
        h.ticks(720);
        assert_eq!(dock_rect(&h), bar);
        assert_eq!(h.stage.next_deadline(), None);
    }
}

#[test]
fn hover_expansion_waits_for_one_segment_and_never_toggles_it_closed() {
    for reduced in [false, true] {
        let mut h = Host::new(reduced);
        h.upsert(snapshot("first", 2));
        h.upsert(snapshot("second", 1));
        h.ticks(180);
        let first = h.segment_center("first");
        let second = h.segment_center("second");
        h.input(Input::Move(first));
        h.ticks(180);
        assert!(!h.stage.arbiter().decision().any_expanded());

        h.input(Input::ExpandOnHover(true));
        h.input(Input::Move(second));
        advance_by(&mut h, Duration::from_millis(60));
        h.input(Input::Move(first));
        advance_by(&mut h, Duration::from_millis(299));
        assert!(!h.stage.arbiter().decision().any_expanded());
        advance_by(&mut h, Duration::from_millis(1));
        assert_eq!(
            h.stage.arbiter().decision().expanded(Anchor::Dock),
            Some(&Owner::Activity(id("first")))
        );
        h.ticks(180);
        h.input(Input::Move(h.segment_center("second")));
        advance_by(&mut h, Duration::from_millis(149));
        assert_eq!(
            h.stage.arbiter().decision().expanded(Anchor::Dock),
            Some(&Owner::Activity(id("first")))
        );
        advance_by(&mut h, Duration::from_millis(1));
        let expanded = Owner::Activity(id("second"));
        assert_eq!(
            h.stage.arbiter().decision().expanded(Anchor::Dock),
            Some(&expanded)
        );
        h.ticks(180);
        h.input(Input::Move(
            h.blob(&BlobId::Expanded(Anchor::Dock)).contour.center,
        ));
        let point = h.segment_center("second");
        h.input(Input::Move(point));
        h.ticks(180);
        assert_eq!(
            h.stage.arbiter().decision().expanded(Anchor::Dock),
            Some(&expanded)
        );
        h.click(point);
        h.ticks(180);
        assert!(!h.stage.arbiter().decision().any_expanded());
        assert_eq!(h.stage.next_deadline(), None);
    }
}

#[test]
fn snapping_the_dock_away_before_the_next_frame_cancels_dwell() {
    let mut h = Host::new(true);
    h.upsert(snapshot("live", 1));
    h.input(Input::ExpandOnHover(true));
    h.ticks(180);
    let p = h.center(Anchor::Dock);
    h.input(Input::Move(p));
    advance_by(&mut h, Duration::from_millis(299));
    h.input(Input::DockPosition(island_core::DockPosition::BottomCenter));
    assert!(h.stage.hit_test(p).is_none());
    h.stage.expire(h.now + Duration::from_millis(1));
    assert!(!h.stage.arbiter().decision().any_expanded());
}

#[test]
fn slow_motion_across_one_segment_resets_dwell_but_small_jitter_does_not() {
    let mut h = Host::new(false);
    h.upsert(snapshot("live", 1));
    h.input(Input::ExpandOnHover(true));
    h.ticks(180);
    let p = h.center(Anchor::Dock);
    // 每次只移动 2 DIP，但总路程超过停稳半径，横穿半秒也不能展开。
    for dx in [-12., -10., -8., -6., -4., -2.] {
        h.input(Input::Move(Point::new(p.x + dx, p.y)));
        advance_by(&mut h, Duration::from_millis(90));
        assert!(!h.stage.arbiter().decision().any_expanded());
    }
    h.input(Input::Move(p));
    advance_by(&mut h, Duration::from_millis(200));
    h.input(Input::Move(Point::new(p.x, p.y + 4.)));
    advance_by(&mut h, Duration::from_millis(99));
    assert!(!h.stage.arbiter().decision().any_expanded());
    advance_by(&mut h, Duration::from_millis(1));
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Activity(id("live")))
    );
}

#[test]
fn five_pixels_of_jitter_at_125_percent_still_count_as_four_dip() {
    let mut h = Host::new(true);
    let bounds = Rect::new(0., 0., 2048., 1080.);
    h.input(Input::Viewport(Viewport {
        monitor: bounds,
        work: bounds,
    }));
    h.upsert(snapshot("live", 1));
    h.input(Input::ExpandOnHover(true));
    h.ticks(180);
    let y = h.center(Anchor::Dock).y;
    // 按 Win32 像素中心换算，跨过 1024 DIP 后两端舍入相减略大于 4。
    h.input(Input::Move(Point::new(1278.5 / 1.25, y)));
    advance_by(&mut h, Duration::from_millis(299));
    h.input(Input::Move(Point::new(1283.5 / 1.25, y)));
    advance_by(&mut h, Duration::from_millis(1));
    assert!(h.stage.reading_owners().eq([&Owner::Activity(id("live"))]));
}

#[test]
fn wheel_cancels_dwell_and_click_opens_immediately_without_a_second_activation() {
    let mut h = Host::new(false);
    h.upsert(snapshot("live", 1));
    h.input(Input::ExpandOnHover(true));
    h.ticks(180);
    let p = h.center(Anchor::Dock);
    h.input(Input::Move(p));
    advance_by(&mut h, Duration::from_millis(299));
    h.input(Input::Wheel { point: p, delta: 1 });
    h.ticks(90);
    assert!(!h.stage.arbiter().decision().any_expanded());
    h.input(Input::Leave);
    h.input(Input::Move(p));
    h.click(p);
    let live = Owner::Activity(id("live"));
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&live)
    );
    h.ticks(180);
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&live)
    );
    assert_eq!(h.stage.next_deadline(), None);
}

#[test]
fn a_queued_leave_cancels_hover_expansion_even_if_the_frame_clock_is_ahead() {
    let mut h = Host::new(false);
    h.upsert(snapshot("live", 1));
    h.ticks(180);
    h.input(Input::ExpandOnHover(true));
    h.input(Input::Move(h.center(Anchor::Dock)));
    let left_at = h.now + Duration::from_millis(290);
    h.stage.set_input_through(Duration::ZERO);
    advance_by(&mut h, Duration::from_millis(310));
    h.stage.handle(Input::Leave, left_at);
    h.stage.set_input_through(h.now);
    h.stage.expire(h.now);
    assert!(!h.stage.arbiter().decision().any_expanded());
}

#[test]
fn hover_expansion_cancels_on_leave_disable_and_drag_then_works_when_parked() {
    let mut h = Host::new(false);
    h.upsert(snapshot("live", 1));
    h.ticks(180);
    let p = h.center(Anchor::Dock);
    h.input(Input::ExpandOnHover(true));
    h.input(Input::Move(p));
    h.input(Input::Leave);
    assert_eq!(h.stage.next_deadline(), None);
    h.input(Input::Move(p));
    h.input(Input::ExpandOnHover(false));
    h.ticks(180);
    assert!(!h.stage.arbiter().decision().any_expanded());

    h.input(Input::Leave);
    h.input(Input::ExpandOnHover(true));
    h.input(Input::Move(p));
    h.input(left_down(p));
    h.ticks(60);
    let drop = Point::new(700., 400.);
    h.input(Input::Move(drop));
    assert!(h.stage.capturing());
    h.ticks(180);
    h.input(Input::Up(drop));
    h.ticks(180);
    assert!(!h.stage.arbiter().decision().any_expanded());
    h.input(Input::Leave);
    h.input(Input::Move(h.center(h.anchor("live"))));
    h.ticks(180);
    assert_eq!(
        h.stage.arbiter().decision().expanded(h.anchor("live")),
        Some(&Owner::Activity(id("live")))
    );
    h.input(Input::Leave);
    advance_by(&mut h, Duration::from_millis(450));
    assert!(!h.stage.arbiter().decision().any_expanded());
}

#[test]
fn leave_cancels_pending_hover_clears_active_hover_and_starts_dock_return() {
    let mut h = Host::new(false);
    let p = h.center(Anchor::Dock);
    h.input(Input::Move(p));
    assert_eq!(
        h.stage.next_deadline(),
        Some(h.now + Duration::from_millis(80))
    );
    h.input(Input::Leave);
    assert_eq!(h.stage.next_deadline(), None);
    h.ticks(180);
    let stroke = |h: &Host| h.blob(&BlobId::Anchor(Anchor::Dock)).stroke_alpha;
    assert_eq!(stroke(&h), (0.18, 0.08));
    h.input(Input::Move(p));
    h.ticks(180);
    let (top, bottom) = stroke(&h);
    near(top, 0.24);
    near(bottom, 0.12);
    h.input(Input::Leave);
    h.ticks(180);
    assert_eq!(stroke(&h), (0.18, 0.08));
    h.input(Input::Configure("test".into(), manual_policy()));
    let mut a = snapshot("manual", 1);
    a.channel = "manual".into();
    h.upsert(a);
    h.click(h.center(Anchor::Dock));
    h.ticks(180);
    h.input(Input::Leave);
    let due = h.now + Duration::from_secs(3);
    assert_eq!(h.stage.next_deadline(), Some(due));
    h.stage.expire(due);
    assert!(h.stage.arbiter().decision().dock.is_empty());
}

#[test]
fn leave_resumes_banner_stay_and_starts_exact_user_collapse_only_once() {
    let mut h = Host::new(true);
    h.upsert(snapshot("live", 1));
    h.ticks(180);
    h.input(Input::AutoHideDock(true));
    // 即将收起时收到横幅，阅读保护和提醒余时仍由原有仲裁处理。
    h.now += Duration::from_millis(2999);
    let start = h.now;
    h.input(alert("banner", "alert"));
    h.ticks(150);
    let expanded = h.blob(&BlobId::Expanded(Anchor::Dock)).contour.center;
    let remaining = start + Duration::from_secs(3) - h.now;
    h.input(Input::Move(expanded));
    h.ticks(900);
    assert_eq!(h.stage.next_deadline(), None);
    h.input(Input::Leave);
    assert_eq!(h.stage.next_deadline(), Some(h.now + remaining));
    h.input(Input::Command(HostCommand::Dismiss(id("banner"))));
    let hide_at = h.now + Duration::from_secs(3);
    h.ticks(180);
    assert_eq!(h.stage.next_deadline(), Some(hide_at));
    h.click(h.center(Anchor::Dock));
    h.ticks(180);
    let expanded = h.blob(&BlobId::Expanded(Anchor::Dock)).contour.center;
    h.input(Input::Move(expanded));
    h.input(Input::Leave);
    let until = h.now + Duration::from_millis(450);
    assert_eq!(h.stage.next_deadline(), Some(until));
    h.ticks(10);
    h.input(Input::Leave);
    assert_eq!(h.stage.next_deadline(), Some(until));
    h.input(Input::Move(expanded));
    assert_eq!(h.stage.next_deadline(), None);
    h.input(Input::Leave);
    advance_by(&mut h, Duration::from_millis(449));
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Activity(id("live")))
    );
    advance_by(&mut h, Duration::from_millis(1));
    assert!(!h.stage.arbiter().decision().any_expanded());
}

#[test]
fn a_shrinking_capsule_keeps_the_press_without_extending_public_hit_testing() {
    let mut h = Host::new(false);
    h.input(Input::Theme(Some(
        island_core::theme::Theme {
            press_scale: Some(0.5),
            ..Default::default()
        }
        .into(),
    )));
    h.upsert(snapshot("a", 1));
    h.ticks(180);
    let dock = h.blob(&DOCK).contour;
    near(dock.blob.width, 168.);
    let p = Point::new(dock.center.x + 60., dock.center.y);
    h.input(left_down(p));
    h.ticks(180);
    near(h.blob(&DOCK).contour.blob.width, 84.);
    assert!(h.stage.hit_test(p).is_none());
    assert!(h.stage.theme_motion(DOCK).pressed);
    h.input(Input::Up(p));
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Activity(id("a")))
    );
}

#[test]
fn a_button_crossing_a_stationary_capsule_press_does_not_steal_it() {
    for release_over_button in [true, false] {
        let mut h = Host::new(false);
        h.input(Input::Theme(Some(
            island_core::theme::Theme {
                press_scale: Some(0.5),
                ..Default::default()
            }
            .into(),
        )));
        let mut a = snapshot("a", 1);
        a.views.compact_trailing = Some(
            View::button(View::symbol("Play"))
                .key("play")
                .frame(Some(24.), Some(24.)),
        );
        h.upsert(a);
        h.ticks(180);
        let center = h.center(Anchor::Dock);
        let p = Point::new(center.x + 45., center.y);
        assert!(h.stage.hit_test(p).unwrap().button.is_none());
        h.input(left_down(p));
        for _ in 0..60 {
            h.tick();
            if h.stage.hit_test(p).is_some_and(|hit| hit.button.is_some()) {
                break;
            }
        }
        assert!(h.stage.hit_test(p).unwrap().button.is_some());
        if !release_over_button {
            h.ticks(180);
        }
        h.input(Input::Up(p));
        assert_eq!(
            h.stage.arbiter().decision().expanded(Anchor::Dock),
            Some(&Owner::Activity(id("a")))
        );
    }
}

#[test]
fn leaving_the_pressed_polygon_or_cutting_it_away_cancels_the_click() {
    use island_core::{geometry::Polygon, theme::Theme};

    let theme = |right| {
        Input::Theme(Some(
            Theme {
                press_scale: Some(0.5),
                shape: Polygon::new(vec![
                    Point::new(0., 0.),
                    Point::new(right, 0.),
                    Point::new(right, 1.),
                    Point::new(0., 1.),
                ]),
                ..Default::default()
            }
            .into(),
        ))
    };
    for switch in [false, true] {
        let mut h = Host::new(false);
        h.input(theme(0.875));
        h.upsert(snapshot("a", 1));
        h.ticks(180);
        let c = h.center(Anchor::Dock);
        let p = Point::new(c.x + 62., c.y);
        h.input(left_down(p));
        h.ticks(180);
        assert!(h.stage.theme_motion(DOCK).pressed);
        if switch {
            h.input(theme(0.5));
            h.input(theme(0.875));
        } else {
            // 初始多边形右边界在中心右侧 63 DIP，移出 1 DIP 仍未达到起拖阈值。
            h.input(Input::Move(Point::new(c.x + 64., c.y)));
        }
        h.input(Input::Up(p));
        assert!(!h.stage.arbiter().decision().any_expanded());
    }
}

#[test]
fn a_shrinking_anchor_preserves_the_click_until_two_dip_of_pointer_motion() {
    for switch in [false, true] {
        let mut h = Host::new(false);
        let mut first = snapshot("first", 2);
        let tile = View::canvas(128., 18., vec![]).key("tile");
        first.views.compact_leading = Some(tile.clone());
        first.views.expanded.center = Some(tile);
        if switch {
            first.channel = "manual".into();
            h.input(Input::Configure("test".into(), manual_policy()));
        }
        let mut second = snapshot("second", 1);
        second.views.compact_leading = Some(View::progress(0.5, None));
        h.upsert(first);
        h.upsert(second);
        h.ticks(180);
        if switch {
            wheel(&mut h);
            h.ticks(180);
            h.click(h.segment_center("second"));
            h.ticks(180);
        }
        let slot = h.segment("first").rect;
        let click = Point::new(slot.x + 8., slot.midpoint().y);
        h.click(click);
        h.ticks(180);
        near(h.segment("first").rect.width, 0.);
        for blob in &h.stage.frame().blobs {
            assert!(!blob.contour.rect().outset(12.).contains(click.x, click.y));
        }
        let near_click = Point::new(click.x - 1.99, click.y);
        let moved = Point::new(click.x - 2., click.y);
        assert!(h.stage.keeps_user_expansion(near_click));
        assert!(!h.stage.keeps_user_expansion(moved));
        // If the leave sample was unavailable, the final sample can still confirm the click.
        h.input(Input::Leave);
        h.now = h.stage.collapse_deadline().unwrap();
        h.stage.sample_pointer(Some(near_click), h.now);
        assert_eq!(h.stage.collapse_deadline(), None);
        // A stationary reader also keeps the Dock's on-demand Segment past its 3 s return.
        assert_eq!(h.ticks(450), 0);
        assert_eq!(
            h.stage.arbiter().decision().expanded(Anchor::Dock),
            Some(&Owner::Activity(id("first")))
        );
        h.input(Input::Move(moved));
        assert!(!h.stage.keeps_user_expansion(click));
        let due = h.now + Duration::from_millis(450);
        assert_eq!(h.stage.collapse_deadline(), Some(due));
        h.stage.expire(due - Duration::from_millis(1));
        assert!(
            h.stage
                .arbiter()
                .decision()
                .expanded(Anchor::Dock)
                .is_some()
        );
        h.stage.expire(due);
        assert!(!h.stage.arbiter().decision().any_expanded());
    }
}

#[test]
fn reentering_a_closed_dock_at_the_click_position_restores_segment_hover() {
    let mut h = Host::new(false);
    h.upsert(snapshot("first", 2));
    h.upsert(snapshot("second", 1));
    h.ticks(180);
    h.click(h.segment_center("first"));
    h.ticks(180);
    let click = h.segment_center("first");
    h.click(click);
    h.ticks(180);
    assert!(!h.stage.arbiter().decision().any_expanded());
    near(h.segment("first").surface_alpha, 0.);
    h.input(Input::Leave);
    h.input(Input::Move(click));
    h.ticks(180);
    near(h.segment("first").surface_alpha, 41. / 255.);
}

#[test]
fn returning_to_the_leave_margin_in_the_last_cursor_sample_cancels_collapse() {
    let mut h = Host::new(true);
    h.upsert(snapshot("first", 1));
    h.ticks(180);
    h.click(h.center(Anchor::Dock));
    h.ticks(180);
    let rect = h.blob(&BlobId::Expanded(Anchor::Dock)).contour.rect();
    let x = rect.midpoint().x;
    h.input(Input::Move(Point::new(x, rect.bottom() + 13.)));
    let due = h.stage.collapse_deadline().unwrap();
    h.stage
        .sample_pointer(Some(Point::new(x, rect.bottom() + 12.)), due);
    h.stage.expire(due);
    assert!(
        h.stage
            .arbiter()
            .decision()
            .expanded(Anchor::Dock)
            .is_some()
    );
    assert_eq!(h.stage.collapse_deadline(), None);
    h.stage.handle(Input::OutsideDown, due);
    assert!(!h.stage.arbiter().decision().any_expanded());
}

#[test]
fn restoring_a_high_priority_activity_directly_to_its_placement_preserves_the_dock_selection() {
    for enable_existing in [false, true] {
        let mut h = Host::new(true);
        h.upsert(snapshot("higher", 10));
        h.upsert(snapshot("lower", 5));
        let mut parked = snapshot("parked", 100);
        parked.id = ActivityId::new("other", "parked");
        h.input(restore(parked.id.clone(), Placement::clamped(0.3, 0.7)));
        if enable_existing {
            h.input(Input::Configure(
                "other".into(),
                PluginPolicy {
                    enabled: false,
                    ..PluginPolicy::default()
                },
            ));
            h.upsert(parked.clone());
        }
        h.ticks(180);
        wheel(&mut h);
        let selected = [Owner::Activity(id("higher")), Owner::Activity(id("lower"))];
        assert_eq!(h.stage.arbiter().decision().dock, selected);
        if enable_existing {
            h.input(Input::Configure("other".into(), PluginPolicy::default()));
        } else {
            h.upsert(parked);
        }
        assert_eq!(h.stage.arbiter().decision().dock, selected);
        h.ticks(200);
        assert_eq!(h.stage.arbiter().decision().dock, selected);
        assert_eq!(h.detached().count(), 1);
    }
}

#[test]
fn multi_segment_hover_and_press_are_local_and_only_entry_is_debounced() {
    let mut h = Host::new(false);
    let mut wide = snapshot("wide", 2);
    wide.views.compact_leading = Some(View::progress(0.4, None));
    wide.views.compact_trailing = Some(View::progress(0.6, None));
    h.upsert(wide);
    h.upsert(snapshot("second", 1));
    h.ticks(180);
    let dock = dock_rect(&h);
    let wide = h.segment("wide").rect;
    let second = h.segment("second").rect;
    near(wide.x - dock.x, 4.);
    near(wide.y - dock.y, 4.);
    near(second.x - wide.right(), 4.);
    near(dock.right() - second.right(), 4.);
    near(wide.width, 8. + 132. + 6. + 132. + 8.);
    near(second.height, 26.);
    h.input(Input::Move(wide.midpoint()));
    assert_eq!(
        h.stage.next_deadline(),
        Some(h.now + Duration::from_millis(80))
    );
    h.ticks(10);
    near(h.segment("wide").surface_alpha, 0.);
    h.ticks(180);
    near(h.segment("wide").surface_alpha, 41. / 255.);
    h.input(Input::Move(second.midpoint()));
    assert_eq!(h.stage.next_deadline(), None);
    h.tick();
    assert!(h.segment("second").surface_alpha > 0.);
    assert!(h.segment("wide").surface_alpha < 41. / 255.);
    h.input(left_down(second.midpoint()));
    h.ticks(180);
    near(h.segment("second").surface_alpha, 56. / 255.);
    near(h.segment("second").scale, 0.96);
    near(h.segment("wide").scale, 1.);
    assert_eq!(dock_rect(&h), dock);
    assert_eq!(h.stage.frame().blobs.len(), 1);
}

#[test]
fn moving_between_expanded_buttons_keeps_only_the_initial_hover_delay() {
    let mut h = Host::new(false);
    let mut item = snapshot("actions", 1);
    item.views.expanded.bottom = Some(View::hstack(
        10.,
        vec![
            View::button(View::text("Left", TextStyle::Label)).key("left"),
            View::button(View::text("Right", TextStyle::Label)).key("right"),
        ],
    ));
    h.upsert(item);
    h.ticks(180);
    h.click(h.center(Anchor::Dock));
    h.ticks(180);
    h.input(Input::Leave);
    let buttons = |h: &Host| {
        let mut buttons = Vec::new();
        h.stage.draw_commands(|cmd| {
            if cmd.interactive && matches!(cmd.paint, Paint::Button(_)) {
                buttons.push((cmd.rect.midpoint(), cmd.button_feedback));
            }
        });
        buttons
    };
    let first = buttons(&h);
    assert_eq!(first.len(), 2);
    h.input(Input::Move(first[0].0));
    let entered = h.now;
    assert_eq!(
        h.stage.next_deadline(),
        Some(entered + Duration::from_millis(80))
    );
    advance_by(&mut h, Duration::from_millis(35));
    h.input(Input::Move(first[1].0));
    assert_eq!(
        h.stage.next_deadline(),
        Some(entered + Duration::from_millis(80))
    );
    near(buttons(&h)[1].1, 0.);
    h.ticks(180);
    near(buttons(&h)[1].1, 1.);
    h.input(Input::Move(first[0].0));
    assert!(h.stage.next_deadline().is_none());
    h.tick();
    let feedback = buttons(&h);
    assert!(feedback[0].1 > 0. && feedback[1].1 < 1.);
}

#[test]
fn deep_overlap_joins_only_the_attached_or_dragged_pair_until_reduced_motion() {
    let mut h = Host::new(false);
    h.upsert(snapshot("first", 2));
    h.upsert(snapshot("second", 1));
    h.ticks(180);
    let primary = BlobId::Anchor(Anchor::Dock);
    let expanded = BlobId::Expanded(Anchor::Dock);
    let link = |h: &Host, partner: &BlobId| {
        h.stage.frame().clusters.iter().find_map(|c| {
            c.couplings().iter().find_map(|edge| {
                let ids =
                    [edge.a, edge.b].map(|i| &h.stage.frame().blobs[c.blobs()[usize::from(i)]].id);
                (ids.contains(&&primary) && ids.contains(&partner)).then_some(edge.k)
            })
        })
    };
    h.click(h.segment_center("first"));
    h.tick();
    assert!(contour_gap(h.blob(&primary).contour, h.blob(&expanded).contour) <= -24.);
    assert_eq!(link(&h, &expanded), Some(0.));
    h.input(Input::ReducedMotion(true));
    h.tick();
    assert_eq!(link(&h, &expanded), None);
    h.input(Input::OutsideDown);
    h.input(Input::ReducedMotion(false));
    h.ticks(180);
    let start = h.segment_center("first");
    h.input(left_down(start));
    h.input(Input::Move(Point::new(start.x, start.y + 4.)));
    h.tick();
    let lifted = BlobId::Anchor(h.anchor("first"));
    assert!(contour_gap(h.blob(&primary).contour, h.blob(&lifted).contour) <= -24.);
    assert_eq!(link(&h, &lifted), Some(0.));
    h.input(Input::ReducedMotion(true));
    h.tick();
    assert_eq!(link(&h, &lifted), None);
}

fn group(names: &[&str], point: Point) -> DetachedGroup {
    DetachedGroup {
        members: names.iter().map(|name| id(name)).collect(),
        placement: viewport().placement(point),
    }
}

#[test]
fn preferences_return_complete_placements_once_and_keep_each_live_merge_flight() {
    let mut h = Host::new(false);
    let a = group(&["a", "asleep"], Point::new(200., 400.));
    let b = group(&["b"], Point::new(900., 500.));
    let offline = group(&["offline"], Point::new(700., 600.));
    for g in [&a, &b, &offline] {
        h.input(Input::Restore(g.clone()));
    }
    for name in ["a", "b"] {
        h.upsert(snapshot(name, 1));
    }
    h.ticks(240);
    // 过期请求不应把后来合入同组的成员一起带回。
    h.input(Input::ReturnMembers(vec![id("a")]));
    assert!(h.stage.drain_events().next().is_none());
    h.input(Input::ReturnMembers(offline.members));
    assert_eq!(
        h.stage.drain_events().collect::<Vec<_>>(),
        [StageEvent::Placements(vec![a, b])]
    );
    h.upsert(snapshot("offline", 1));
    assert_eq!(h.anchor("offline"), Anchor::Dock);
    h.click(h.segment_center("a"));
    h.ticks(180);
    assert_eq!(
        h.stage.arbiter().decision().expanded(h.anchor("a")),
        Some(&Owner::Activity(id("a")))
    );
    let from = ["a", "b"].map(|name| (h.anchor(name), h.center(h.anchor(name))));
    let all = Input::ReturnMembers(["b", "a", "asleep", "a"].map(id).into());
    h.input(all.clone());
    h.input(all);
    assert_eq!(
        h.stage.drain_events().collect::<Vec<_>>(),
        [StageEvent::Placements(vec![])]
    );
    assert!(!h.stage.arbiter().decision().any_expanded());
    h.tick();
    for (anchor, start) in from {
        let flying = h.blob(&BlobId::Anchor(anchor));
        assert!(!flying.interactive);
        assert!(
            flying.contour.center.distance(viewport().dock()) < start.distance(viewport().dock())
        );
    }
    h.ticks(300);
    assert_eq!(h.detached().count(), 0);
    h.upsert(snapshot("asleep", 1));
    for name in ["a", "b", "asleep"] {
        assert_eq!(h.anchor(name), Anchor::Dock);
    }
}

#[test]
fn pruning_during_a_whole_blob_drag_preserves_live_and_remembered_neighbors() {
    let mut h = Host::new(false);
    let removed = ActivityId::new("removed", "live");
    let empty = ActivityId::new("removed", "only");
    let kept = group(&["live", "asleep"], Point::new(200., 400.));
    let mut mixed = kept.clone();
    mixed.members.insert(1, removed.clone());
    h.input(Input::Restore(mixed));
    h.input(restore(empty.clone(), Placement::clamped(0.75, 0.75)));
    h.upsert(snapshot("live", 1));
    h.ticks(240);
    let to = Point::new(500., 600.);
    h.begin_drag(h.anchor("live"), to);
    let prune = Input::PruneMembers(vec![removed, empty, id("live")]);
    h.input(prune.clone());
    h.input(prune);
    assert_eq!(
        h.stage.drain_events().collect::<Vec<_>>(),
        [StageEvent::Placements(vec![kept.clone()])]
    );
    assert!(h.stage.capturing());
    h.ticks(240);
    h.input(Input::Up(to));
    assert_eq!(
        h.stage.drain_events().collect::<Vec<_>>(),
        [StageEvent::Placements(vec![DetachedGroup {
            placement: viewport().placement(to),
            ..kept
        }])]
    );
    h.upsert(snapshot("asleep", 1));
    assert_eq!(h.anchor("asleep"), h.anchor("live"));
    assert_ne!(h.anchor("live"), Anchor::Dock);
}

fn owners(h: &Host, anchor: Anchor) -> Vec<Owner> {
    h.stage
        .segments(&BlobId::Anchor(anchor))
        // 三点是宿主入口，不属于参与轮换和归位的 Activity。
        .filter(|s| s.kind != SegmentKind::Selector)
        .map(|s| s.owner.clone())
        .collect()
}

#[test]
fn desktop_groups_accept_an_ordered_sequence_between_segments_and_tear_it_apart_again() {
    for gesture in [Gesture::Right, Gesture::AltLeft] {
        let mut h = Host::new(false);
        let destination = Point::new(980., 700.);
        let source = Point::new(440., 350.);
        h.input(Input::Restore(group(&["a", "b"], destination)));
        h.input(Input::Restore(group(&["x", "y"], source)));
        for name in ["y", "b", "a", "x"] {
            h.upsert(keyed_snapshot(name, 1));
        }
        h.ticks(240);
        let target = h.anchor("a");
        let moving = h.anchor("x");
        assert_eq!(h.anchor("y"), moving);
        assert_eq!(h.anchor("b"), target);
        let origin = h.segment_center("y");
        let grab_offset = origin.x - h.center(moving).x;
        // At rest a vertical gap of 5 DIP is inside the 6.5 DIP coupling threshold.
        let at = Point::new(destination.x, destination.y - 17. - 17. * 1.04 - 5.);
        h.input(Input::Down(origin, gesture));
        h.input(Input::Move(at));
        h.ticks(240);
        assert!(h.stage.capturing());
        assert_eq!(h.detached().count(), 2);
        near(h.center(moving).x, at.x - grab_offset);
        let moving_blob = BlobId::Anchor(moving);
        let target_blob = BlobId::Anchor(target);
        let k = coupling(&h, &moving_blob, &target_blob).expect("desktop liquid bridge");
        near(k, 24.);
        assert_eq!(
            coupling(&h, &moving_blob, &BlobId::Anchor(Anchor::Dock)),
            None
        );
        let p = element(&h, &id("x")).1.midpoint();
        h.input(Input::Up(at));
        near(element(&h, &id("x")).1.midpoint().distance(p), 0.);
        for _ in 0..180 {
            h.tick();
            for name in ["a", "b", "x", "y"] {
                element(&h, &id(name));
            }
        }
        let saved_group = h.take_placement();
        let expected = ["a", "x", "y", "b"].map(id);
        assert_eq!(saved_group.members, expected);
        assert_eq!(saved_group.placement, viewport().placement(destination));
        assert_eq!(owners(&h, target), expected.map(Owner::Activity));
        assert_eq!(h.detached().count(), 1);
        assert_eq!(h.blob(&target_blob).contour.center, destination);
        assert!(
            h.stage
                .frame()
                .clusters
                .iter()
                .all(|c| c.couplings().is_empty())
        );

        let mut restarted = Host::new(false);
        restarted.input(Input::Restore(saved_group));
        for name in ["y", "a", "b", "x"] {
            restarted.upsert(keyed_snapshot(name, 1));
        }
        let restored = restarted.anchor("a");
        assert_eq!(restarted.detached().count(), 1);
        near(restarted.center(restored).distance(viewport().dock()), 0.);
        restarted.ticks(240);
        assert_eq!(
            owners(&restarted, restored),
            ["a", "x", "y", "b"].map(|n| Owner::Activity(id(n)))
        );
        assert_eq!(restarted.center(restored), destination);

        // Right click without motion cannot switch expansion or write Placement.
        restarted.input(Input::Down(restarted.segment_center("x"), Gesture::Right));
        restarted.input(Input::Up(restarted.segment_center("x")));
        assert!(restarted.stage.menu_open());
        assert!(!restarted.stage.arbiter().decision().any_expanded());
        assert!(restarted.stage.drain_events().next().is_none());
        restarted.input(Input::Key(island_core::stage::NavigationKey::Escape));

        let from = restarted.segment_center("a");
        let new_place = Point::new(520., 450.);
        let ink = element(&restarted, &id("a")).1;
        restarted.input(left_down(from));
        restarted.input(Input::Move(Point::new(from.x, from.y + 4.)));
        assert!(restarted.stage.capturing());
        let torn = restarted.anchor("a");
        assert_ne!(torn, restored);
        assert_eq!(element(&restarted, &id("a")).1, ink);
        near(restarted.center(torn).distance(from), 0.);
        assert_eq!(
            owners(&restarted, restored),
            ["x", "y", "b"].map(|n| Owner::Activity(id(n)))
        );
        restarted.input(Input::Move(new_place));
        restarted.ticks(240);
        restarted.input(Input::CaptureLost);
        restarted.ticks(240);
        assert_eq!(restarted.detached().count(), 2);
        assert!(
            restarted
                .stage
                .drain_events()
                .eq([StageEvent::Placements(vec![
                    group(&["x", "y", "b"], destination),
                    group(&["a"], new_place),
                ])])
        );
    }
}

#[test]
fn ending_one_member_mid_drag_keeps_the_group_and_restores_that_member_on_republication() {
    let mut h = Host::new(true);
    h.input(Input::Restore(group(
        &["first", "second"],
        Point::new(800., 500.),
    )));
    for name in ["first", "second"] {
        h.upsert(snapshot(name, 2));
    }
    h.ticks(200);
    let anchor = h.anchor("first");
    let origin = h.segment_center("first");
    let target = Point::new(origin.x, origin.y + 120.);
    h.input(Input::Down(origin, Gesture::Right));
    h.input(Input::Move(target));
    h.input(Input::Command(HostCommand::End(id("first"))));
    assert!(h.stage.capturing());
    assert_eq!(owners(&h, anchor), [Owner::Activity(id("second"))]);
    h.ticks(180);
    h.input(Input::CaptureLost);
    h.ticks(180);
    let parked = h.center(anchor);
    assert!(parked.y > origin.y + 100.);
    assert!(
        h.stage.drain_events().any(
            |e| matches!(e,StageEvent::Placements(g) if g==[group(&["first","second"],parked)])
        )
    );
    h.upsert(snapshot("first", 5));
    h.ticks(180);
    assert_eq!(h.anchor("first"), anchor);
    assert_eq!(
        owners(&h, anchor),
        ["first", "second"].map(|n| Owner::Activity(id(n)))
    );
}

#[test]
fn each_wheel_detent_rotates_the_full_overflow_seat_in_both_capsules() {
    let work = Rect::new(0., 0., 400., 700.);
    let viewport = Viewport {
        work,
        monitor: work,
    };
    let names: Vec<_> = (0..12).map(|i| format!("member-{i}")).collect();
    for detached in [false, true] {
        let mut h = Host::new(true);
        h.input(Input::Viewport(viewport));
        if detached {
            h.input(Input::Restore(DetachedGroup {
                members: names.iter().map(|n| id(n)).collect(),
                placement: Placement::clamped(0.5, 0.8),
            }));
        }
        for (i, name) in names.iter().enumerate() {
            let mut a = snapshot(name, 100 - i as u8);
            a.views.compact_leading = Some(View::progress(0.5, None));
            h.upsert(a);
        }
        h.ticks(240);
        let anchor = h.anchor(&names[0]);
        let blob = BlobId::Anchor(anchor);
        let point = h.center(anchor);
        let budget = if detached {
            viewport.detached_limit()
        } else {
            viewport.dock_limit()
        };
        let mut visited = std::collections::HashSet::new();
        for _ in &names {
            let slots: Vec<_> = h.stage.segments(&blob).collect();
            let Some(SegmentKind::Overflow(k)) = slots.last().map(|s| s.kind) else {
                panic!("应有折叠三点");
            };
            assert_eq!(slots.len() - 1 + k, names.len());
            let full: Vec<_> = slots
                .iter()
                .filter(|s| s.kind == SegmentKind::Compact)
                .collect();
            assert_eq!(full.len(), 1);
            assert!(
                visited.insert(full[0].owner.clone()),
                "each wheel detent must rotate the full seat"
            );
            assert!(h.blob(&blob).contour.rect().width <= budget);
            // Wheel on the air between Segments avoids pinning a hovered Minimal.
            h.input(Input::Wheel {
                point: Point::new(point.x, point.y - 16.),
                delta: 120,
            });
            h.ticks(26);
        }
        assert_eq!(visited.len(), names.len());
    }
}

#[test]
fn compact_button_click_and_group_drag_share_the_displacement_threshold() {
    for gesture in [Gesture::Right, Gesture::AltLeft, Gesture::Left] {
        let mut h = Host::new(true);
        h.input(Input::Restore(group(&["a", "b"], Point::new(900., 700.))));
        let mut a = snapshot("a", 2);
        a.views.compact_leading = Some(View::button(View::symbol("Play")).key("play"));
        h.upsert(a);
        h.upsert(snapshot("b", 1));
        h.ticks(180);
        let group = h.anchor("a");
        let p = h.segment_center("a");
        assert!(h.stage.hit_test(p).unwrap().button.is_some());
        h.input(Input::ExpandOnHover(true));
        h.input(Input::Move(p));
        h.ticks(180);
        assert!(!h.stage.arbiter().decision().any_expanded());
        assert!(h.stage.drain_events().next().is_none());
        h.click(p);
        assert!(
            matches!(h.stage.drain_events().next(),Some(StageEvent::Click{owner:Owner::Activity(i),..}) if i==id("a"))
        );
        h.input(Input::Down(p, gesture));
        h.input(Input::Move(Point::new(p.x + 4., p.y)));
        assert!(
            h.stage.capturing(),
            "gesture {gesture:?} over Compact content must drag"
        );
        if gesture == Gesture::Left {
            assert_ne!(h.anchor("a"), group);
        } else {
            assert_eq!(h.anchor("a"), group);
        }
        assert_eq!(h.anchor("b"), group);
        assert!(h.stage.drain_events().next().is_none());
    }
}

#[test]
fn two_on_demand_segments_redock_together_and_leave_after_three_seconds() {
    let mut h = Host::new(true);
    h.input(Input::Configure("test".into(), manual_policy()));
    h.input(Input::Restore(group(
        &["manual-a", "manual-b"],
        Point::new(900., 650.),
    )));
    for name in ["manual-a", "manual-b"] {
        let mut a = snapshot(name, 1);
        a.channel = "manual".into();
        h.upsert(a);
    }
    h.upsert(snapshot("first", 3));
    h.upsert(snapshot("second", 2));
    h.ticks(240);
    let from = h.center(h.anchor("manual-b"));
    let at = h.center(Anchor::Dock);
    h.input(Input::Down(from, Gesture::Right));
    h.input(Input::Move(at));
    h.ticks(180);
    h.input(Input::Up(at));
    h.ticks(180);
    assert_eq!(
        owners(&h, Anchor::Dock),
        ["first", "manual-a", "manual-b", "second"].map(|n| Owner::Activity(id(n)))
    );
    assert_eq!(h.detached().count(), 0);
    h.input(Input::Leave);
    let due = h.now + Duration::from_secs(3);
    assert_eq!(h.stage.next_deadline(), Some(due));
    h.stage.expire(due);
    assert_eq!(
        owners(&h, Anchor::Dock),
        ["first", "second"].map(|n| Owner::Activity(id(n)))
    );
}

#[test]
fn a_wider_fused_group_saves_its_clamped_resting_center() {
    let mut h = Host::new(true);
    let edge = Point::new(viewport().work.right() - 162., 600.);
    let source = Point::new(720., 350.);
    for (name, center) in [("parked", edge), ("moving", source)] {
        h.input(Input::Restore(group(&[name], center)));
        let mut a = snapshot(name, 1);
        a.views.compact_leading = Some(View::progress(0.5, None));
        a.views.compact_trailing = Some(View::progress(0.5, None));
        h.upsert(a);
    }
    h.ticks(240);
    let anchor = h.anchor("parked");
    near(h.center(anchor).x, edge.x);
    let drop = Point::new(edge.x, edge.y - 40.);
    h.input(left_down(h.center(h.anchor("moving"))));
    h.input(Input::Move(drop));
    h.ticks(180);
    h.input(Input::Up(drop));
    h.ticks(180);
    let actual = h.center(anchor);
    assert!(actual.x < edge.x);
    near(
        h.blob(&BlobId::Anchor(anchor)).contour.rect().right(),
        viewport().work.right() - 8.,
    );
    let event = h.stage.drain_events().next().unwrap();
    let StageEvent::Placements(groups) = event else {
        panic!("missing Placement")
    };
    assert_eq!(groups.len(), 1);
    near(viewport().restore(groups[0].placement).distance(actual), 0.);
}

#[test]
fn a_drop_preserves_manual_order_while_new_and_reprioritized_activities_take_ranked_seats() {
    let mut h = Host::new(true);
    h.input(Input::Restore(group(&["low"], Point::new(800., 400.))));
    for (name, priority) in [("high", 80), ("middle", 50), ("low", 10)] {
        h.upsert(snapshot(name, priority));
    }
    h.ticks(180);
    let first = h.segment_center("high");
    let drop = Point::new(first.x - 4., first.y);
    h.input(left_down(h.segment_center("low")));
    h.input(Input::Move(drop));
    h.ticks(180);
    h.input(Input::Up(drop));
    let order = |h: &Host| h.stage.arbiter().decision().dock.clone();
    let expected = |names: &[&str]| {
        names
            .iter()
            .map(|name| Owner::Activity(id(name)))
            .collect::<Vec<_>>()
    };
    assert_eq!(order(&h), expected(&["low", "high", "middle"]));
    h.upsert(snapshot("new", 90));
    assert_eq!(order(&h), expected(&["new", "low", "high", "middle"]));
    h.upsert(snapshot("middle", 100));
    assert_eq!(order(&h), expected(&["middle", "new", "low", "high"]));
}
