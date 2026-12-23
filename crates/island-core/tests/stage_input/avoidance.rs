use super::*;
use island_core::DockPosition;

fn compact(reduced: bool) -> (Host, Rect) {
    let mut h = Host::new(reduced);
    h.input(Input::AvoidCloseButtons(true));
    h.upsert(snapshot("lyrics", 1));
    h.ticks(180);
    let home = h.blob(&DOCK).contour.rect();
    (h, home)
}

fn button(r: Rect) -> Rect {
    Rect::new(r.midpoint().x, r.y, 46., 32.)
}

#[test]
fn disabled_by_default_and_switching_off_cancels_the_delayed_return() {
    let mut h = Host::new(true);
    h.upsert(snapshot("lyrics", 1));
    h.ticks(100);
    let home = h.blob(&DOCK).contour.rect();
    assert!(h.stage.tracked_close_buttons().is_none());
    h.input(Input::CloseButtons(vec![button(home)]));
    h.input(Input::AvoidCloseButtons(true));
    assert_eq!(h.ticks(10), 0);
    assert!(matches!(h.stage.tracked_close_buttons(), Some([])));
    h.input(Input::CloseButtons(vec![button(home)]));
    h.ticks(100);
    assert!(h.center(Anchor::Dock).y > home.midpoint().y);
    h.input(Input::CloseButtons(vec![]));
    assert_eq!(
        h.stage.next_deadline(),
        Some(h.now + Duration::from_secs(1))
    );
    h.input(Input::AvoidCloseButtons(false));
    assert_eq!(h.stage.next_deadline(), None);
    h.ticks(100);
    assert_eq!(h.blob(&DOCK).contour.rect(), home);
}

#[test]
fn skips_unsorted_chain_without_pointer_input_and_moves_hit_targets() {
    let (mut h, home) = compact(false);
    let first = button(home);
    let next = Rect::new(first.x, first.bottom() + 12., 46., 32.);
    let far = Rect::new(first.x, next.bottom() + home.height + 20., 46., 32.);
    let buttons = vec![far, next, first];
    h.input(Input::CloseButtons(buttons.clone()));
    h.tick();
    assert!(h.center(Anchor::Dock).y > home.midpoint().y);
    assert!(h.center(Anchor::Dock).y < next.bottom());
    h.ticks(180);
    let moved = h.blob(&DOCK).contour.rect();
    near(moved.x, home.x);
    near(moved.y, next.bottom() + 6.);
    assert!(h.stage.hit_test(home.midpoint()).is_none());
    assert_eq!(
        h.stage.hit_test(moved.midpoint()).unwrap().owner,
        Some(Owner::Activity(id("lyrics")))
    );
    assert_eq!(h.stage.committed_dock_position(), DockPosition::TopCenter);
    assert!(
        !h.stage
            .drain_events()
            .any(|e| matches!(e, StageEvent::Menu(_) | StageEvent::Placements(_)))
    );
    h.input(Input::CloseButtons(buttons));
    assert_eq!(h.ticks(10), 0);
    assert_eq!(h.stage.next_deadline(), None);
}

#[test]
fn moves_right_only_beyond_five_dock_heights() {
    let (mut h, home) = compact(true);
    let mut obstacle = Rect::new(home.x, home.y, 46., 5. * home.height - 6.);
    h.input(Input::CloseButtons(vec![obstacle]));
    h.ticks(100);
    let moved = h.blob(&DOCK).contour.rect();
    near(moved.x, home.x);
    near(moved.y, home.y + 5. * home.height);

    obstacle.height += 1.;
    h.input(Input::CloseButtons(vec![obstacle]));
    h.ticks(100);
    let moved = h.blob(&DOCK).contour.rect();
    near(moved.x, obstacle.right() + 6.);
    near(moved.y, home.y);
    assert!(moved.right() <= viewport().work.right());
}

#[test]
fn continues_down_at_home_x_when_the_right_is_also_blocked() {
    let (mut h, home) = compact(true);
    let first = Rect::new(home.x, home.y, 46., 6. * home.height);
    let right = Rect::new(
        home.right(),
        home.y,
        viewport().work.right() - home.right(),
        5. * home.height,
    );
    h.input(Input::CloseButtons(vec![first, right]));
    h.ticks(100);
    let moved = h.blob(&DOCK).contour.rect();
    near(moved.x, home.x);
    near(moved.y, first.bottom() + 6.);
}

#[test]
fn restarts_at_home_y_and_scans_down_on_the_first_open_column() {
    let (mut h, home) = compact(true);
    let first = button(home);
    let y = first.bottom() + 12.;
    let lower = Rect::new(home.x, y, 46., 4. * home.height);
    h.input(Input::CloseButtons(vec![lower, first]));
    h.ticks(100);
    let moved = h.blob(&DOCK).contour.rect();
    near(moved.y, first.bottom() + 6.);
    near(moved.x, lower.right() + 6.);
    assert!(moved.bottom() <= viewport().work.bottom());
}

#[test]
fn clearance_is_strict_and_restore_is_one_shot_and_interruptible() {
    let (mut h, home) = compact(true);
    let mut edge = Rect::new(home.right() + 6., home.y, 46., 32.);
    h.input(Input::CloseButtons(vec![
        edge,
        Rect::new(home.x, home.bottom() + 6., 30., 30.),
    ]));
    assert_eq!(h.ticks(10), 0);
    edge.x -= 1.;
    h.input(Input::CloseButtons(vec![edge]));
    h.ticks(100);
    near(h.blob(&DOCK).contour.rect().y, edge.bottom() + 6.);
    h.input(Input::CloseButtons(vec![]));
    let deadline = h.now + Duration::from_secs(1);
    assert_eq!(h.stage.next_deadline(), Some(deadline));
    assert_eq!(h.ticks(100), 0);
    h.input(Input::CloseButtons(vec![edge]));
    assert_eq!(h.ticks(100), 0);
    assert_eq!(h.stage.next_deadline(), None);
    h.input(Input::CloseButtons(vec![]));
    h.ticks(180);
    assert_eq!(h.blob(&DOCK).contour.rect(), home);
    assert_eq!(h.stage.next_deadline(), None);
    assert_eq!(h.ticks(10), 0);
}

#[test]
fn defers_while_hovered_and_drops_stale_monitor_snapshot() {
    let (mut h, home) = compact(true);
    h.input(Input::Move(home.midpoint()));
    h.input(Input::CloseButtons(vec![button(home)]));
    h.ticks(60);
    assert_eq!(h.blob(&DOCK).contour.rect(), home);
    h.input(Input::Leave);
    h.ticks(60);
    assert!(h.center(Anchor::Dock).y > home.midpoint().y);
    h.stage.move_to_monitor(small_monitor(), h.now);
    h.stage.move_to_monitor(viewport(), h.now);
    h.ticks(60);
    assert_eq!(h.blob(&DOCK).contour.rect(), home);
    assert_eq!(h.stage.next_deadline(), None);
}

#[test]
fn ignores_bottom_and_rechecks_cached_geometry_when_compact_grows() {
    let (mut h, home) = compact(true);
    h.input(Input::DockPosition(DockPosition::BottomCenter));
    assert!(h.stage.tracked_close_buttons().is_none());
    h.ticks(100);
    let bottom = h.blob(&DOCK).contour.rect();
    let obstacle = Rect::new(home.right() + 12., home.y, 46., 32.);
    h.input(Input::CloseButtons(vec![button(bottom), obstacle]));
    assert_eq!(h.ticks(10), 0);
    h.input(Input::DockPosition(DockPosition::TopCenter));
    h.input(Input::CloseButtons(vec![obstacle]));
    h.ticks(100);
    assert_eq!(h.blob(&DOCK).contour.rect(), home);
    let mut lyrics = snapshot("lyrics", 1);
    lyrics.views.compact_trailing = Some(View::text("W".repeat(24).as_str(), TextStyle::Label));
    let mut previous_width = home.width;
    for len in [16, 4, 18] {
        lyrics.views.compact_leading = Some(View::text(&"W".repeat(len), TextStyle::Label));
        h.upsert(lyrics.clone());
        h.ticks(100);
        let moved = h.blob(&DOCK).contour.rect();
        assert_ne!(moved.width, previous_width);
        previous_width = moved.width;
        near(moved.midpoint().x, home.midpoint().x);
        near(moved.y, obstacle.bottom() + 6.);
    }
}

#[test]
fn idle_snapshot_waits_for_compact_and_does_not_interrupt_expansion() {
    let mut h = Host::new(false);
    h.input(Input::AvoidCloseButtons(true));
    h.ticks(180);
    let idle = h.blob(&DOCK).contour.rect();
    let first = button(idle);
    h.input(Input::CloseButtons(vec![first]));
    assert_eq!(h.ticks(10), 0);
    h.upsert(snapshot("lyrics", 1));
    h.ticks(180);
    let moved = h.blob(&DOCK).contour.rect();
    near(moved.y, first.bottom() + 6.);
    h.click(moved.midpoint());
    h.ticks(180);
    let card = h.blob(&CARD).contour.rect();
    h.input(Input::CloseButtons(vec![]));
    h.ticks(180);
    assert_eq!(h.blob(&CARD).contour.rect(), card);
    h.input(Input::OutsideDown);
    h.ticks(360);
    near(h.blob(&DOCK).contour.rect().y, idle.y);
    assert!(h.stage.next_deadline().is_none());
}

#[test]
fn manual_drag_supersedes_pending_return_and_commits_only_the_drop() {
    use island_core::stage::MenuAction;
    let (mut h, home) = compact(false);
    h.input(Input::CloseButtons(vec![button(home)]));
    h.ticks(180);
    h.input(Input::CloseButtons(vec![]));
    let moved = h.center(Anchor::Dock);
    let drop = Point::new(home.x - 300., moved.y);
    h.input(Input::Down(moved, Gesture::Right));
    h.input(Input::Move(drop));
    h.ticks(180);
    assert!(h.stage.capturing());
    near(h.center(Anchor::Dock).x, drop.x);
    h.input(Input::Up(drop));
    h.input(Input::Leave);
    h.ticks(360);
    let committed = h.stage.committed_dock_position();
    assert!(matches!(
        committed,
        DockPosition::Custom {
            edge: island_core::DockEdge::Top,
            ..
        }
    ));
    assert!((h.center(Anchor::Dock).x - drop.x).abs() < 0.2);
    let events: Vec<_> = h.stage.drain_events().collect();
    assert_eq!(
        events,
        vec![StageEvent::Menu(MenuAction::DockPosition(committed))]
    );
    assert_eq!(h.stage.next_deadline(), None);
}

#[test]
fn no_available_space_or_invalid_snapshot_keeps_home_and_sleeps() {
    let (mut h, home) = compact(false);
    for obstacle in [
        viewport().work,
        Rect::new(home.x, home.y, f32::INFINITY, 32.),
        Rect::new(home.x, home.y, 0., 2.),
    ] {
        h.input(Input::CloseButtons(vec![obstacle]));
        assert_eq!(h.ticks(10), 0);
        assert_eq!(h.blob(&DOCK).contour.rect(), home);
        assert_eq!(h.stage.next_deadline(), None);
    }
}

#[test]
fn focus_changes_keep_home_blocked_and_new_obstacles_extend_the_route() {
    let (mut h, home) = compact(true);
    let original = button(home);
    let elsewhere = Rect::new(40., home.bottom() + 80., 32., 30.);
    h.input(Input::CloseButtons(vec![original]));
    h.ticks(150);
    let first = h.blob(&DOCK).contour.rect();
    for items in [vec![elsewhere, original], vec![original]] {
        h.input(Input::CloseButtons(items));
        h.ticks(180);
        assert_eq!(h.blob(&DOCK).contour.rect(), first);
        assert_eq!(h.stage.next_deadline(), None);
    }
    let second = button(first);
    h.input(Input::CloseButtons(vec![second, original]));
    h.ticks(180);
    near(h.blob(&DOCK).contour.rect().y, second.bottom() + 6.);
    h.input(Input::CloseButtons(vec![elsewhere]));
    h.ticks(360);
    assert_eq!(h.blob(&DOCK).contour.rect(), home);
}

#[test]
fn auto_hide_reveal_opens_under_cursor_before_avoiding_on_leave() {
    let (mut h, home) = compact(false);
    let obstacle = button(home);
    h.input(Input::AutoHideDock(true));
    h.input(Input::CloseButtons(vec![obstacle]));
    h.ticks(180);
    near(h.blob(&DOCK).contour.rect().y, obstacle.bottom() + 6.);

    // Auto-hide collapses the Dock back to the small black bar at home.
    h.now += Duration::from_secs(3);
    h.stage.expire(h.now);
    h.ticks(180);
    let bar = h.blob(&DOCK).contour.rect();
    near(bar.midpoint().x, home.midpoint().x);
    near(bar.height, 8.);

    // Hovering the small black bar reveals the Dock directly under the cursor at home,
    // even after the capsule descends 8 DIP below the top-edge trigger point.
    h.input(Input::Move(bar.midpoint()));
    h.now += Duration::from_millis(250);
    h.stage.expire(h.now);
    h.ticks(180);
    let revealed = h.blob(&DOCK).contour.rect();
    assert_eq!(revealed, home);

    // Entering and then leaving the revealed Dock allows avoidance to take effect again.
    h.input(Input::Move(revealed.midpoint()));
    h.input(Input::Leave);
    h.ticks(180);
    near(h.blob(&DOCK).contour.rect().y, obstacle.bottom() + 6.);
}

#[test]
fn external_top_bar_pins_custom_dock_and_discards_stale_buttons() {
    let (mut h, _) = compact(true);
    let monitor = Rect::new(0., 0., 1707., 960.);
    let work = Rect::new(0., 24., 1707., 888.);
    h.input(Input::Viewport(Viewport { monitor, work }));
    h.input(Input::DockPosition(DockPosition::Custom {
        edge: island_core::DockEdge::Top,
        offset: 4544,
    }));
    h.ticks(100);
    let home = h.blob(&DOCK).contour.rect();
    let obstacle = Rect::new(home.midpoint().x, work.y, 46., 32.);
    h.input(Input::CloseButtons(vec![obstacle]));
    h.ticks(100);
    near(h.blob(&DOCK).contour.rect().y, obstacle.bottom() + 6.);

    h.stage.set_top_bars(vec![monitor]);
    assert!(h.stage.tracked_close_buttons().is_none());
    h.input(Input::CloseButtons(vec![obstacle]));
    h.ticks(100);
    assert_eq!(h.blob(&DOCK).contour.rect(), Rect { y: 0., ..home });
    assert_eq!(h.stage.next_deadline(), None);
    h.stage.set_top_bars(vec![]);
    assert!(matches!(h.stage.tracked_close_buttons(), Some([])));
    h.ticks(100);
    assert_eq!(h.blob(&DOCK).contour.rect(), home);
    h.input(Input::CloseButtons(vec![obstacle]));
    h.ticks(100);
    near(h.blob(&DOCK).contour.rect().y, obstacle.bottom() + 6.);
}

#[test]
fn top_bar_appearing_during_side_preview_retires_the_original_buttons() {
    let (mut h, home) = compact(true);
    h.input(Input::CloseButtons(vec![button(home)]));
    h.ticks(100);
    let moved = h.center(Anchor::Dock);
    assert!(moved.y > home.midpoint().y);
    h.input(Input::Down(moved, Gesture::Right));
    let work = viewport().work;
    h.input(Input::Move(Point::new(work.x + 1., work.midpoint().y)));
    h.ticks(100);
    assert!(h.center(Anchor::Dock).x < work.x + 50.);
    assert!(h.stage.capturing());
    assert_eq!(h.stage.tracked_close_buttons().unwrap(), &[button(home)]);
    h.stage.set_top_bars(vec![viewport().monitor]);
    h.stage.set_top_bars(vec![]);
    h.input(Input::CancelInteraction);
    h.input(Input::Leave);
    h.ticks(180);
    assert_eq!(h.blob(&DOCK).contour.rect(), home);
    assert_eq!(h.stage.next_deadline(), None);
}

#[test]
fn maximized_reveal_avoids_on_restore_and_auto_hide_outside_moves_do_not_block() {
    use island_core::stage::{Foreground, HidePolicy};

    let (mut h, home) = compact(true);
    let obstacle = button(home);
    let policy = HidePolicy {
        maximized: true,
        ..Default::default()
    };
    h.input(Input::HidePolicy(policy, Some(Foreground::Maximized)));
    h.ticks(100);
    let bar = h.blob(&DOCK).contour.rect();
    near(bar.height, 8.);

    // Dwell on the top-edge black bar to reveal, leaving cursor in the 8 DIP top margin.
    h.input(Input::CloseButtons(vec![obstacle]));
    h.input(Input::Move(bar.midpoint()));
    h.now += Duration::from_millis(250);
    h.stage.expire(h.now);
    h.ticks(100);
    h.input(Input::Leave);
    assert_eq!(h.blob(&DOCK).contour.rect(), home);

    // Restoring to a normal window without ever entering the capsule clears the reveal hold.
    h.input(Input::Foreground(Foreground::Normal));
    h.now += Duration::from_millis(400);
    h.stage.expire(h.now);
    h.ticks(100);
    near(h.blob(&DOCK).contour.rect().y, obstacle.bottom() + 6.);

    // With AutoHideDock enabled, outside pointer motion never blocks avoidance.
    h.input(Input::CloseButtons(vec![]));
    h.ticks(200);
    assert_eq!(h.blob(&DOCK).contour.rect(), home);
    h.input(Input::AutoHideDock(true));
    h.input(Input::Move(Point::new(200., 300.)));
    h.input(Input::CloseButtons(vec![obstacle]));
    h.ticks(100);
    near(h.blob(&DOCK).contour.rect().y, obstacle.bottom() + 6.);
}
