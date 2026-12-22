use super::*;
use island_core::{stage::NavigationKey, view::Color};

fn reminder(action: View) -> ActivitySnapshot {
    let mut a = snapshot("focus", 1);
    a.views.expanded.leading = Some(View::button(View::symbol("Clock")).key("clock"));
    a.views.expanded.trailing = Some(action.key("remind"));
    a
}

fn sample(h: &Host) -> (Rect, f32) {
    let mut result = None;
    h.stage.draw_commands(|c| {
        if c.interactive && c.path.slot == Slot::Trailing && matches!(c.paint, Paint::Toggle(_)) {
            assert!(result.is_none());
            result = Some((c.rect, c.progress.unwrap()));
        }
    });
    result.expect("展开体内的开关")
}

fn open(reduced: bool, action: View) -> Host {
    let mut h = Host::new(reduced);
    h.upsert(reminder(action));
    h.ticks(180);
    h.click(h.center(Anchor::Dock));
    h.ticks(180);
    h
}

fn request(h: &mut Host, next: bool) {
    assert!(matches!(
        h.stage.drain_events().collect::<Vec<_>>().as_slice(),
        [StageEvent::Click { node: NodeId::Stable(Identity::Key(k)), toggle: Some(value), .. }]
            if k.0.as_ref() == "remind" && *value == next
    ));
}

#[test]
fn toggle_waits_for_the_snapshot_and_keeps_keyboard_focus_across_changes() {
    for reduced in [false, true] {
        let mut h = open(reduced, View::toggle(false, None));
        let (r, value) = sample(&h);
        assert_eq!((r.width, r.height, value), (44., 26., 0.));
        let p = r.midpoint();
        h.input(left_down(p));
        h.ticks(90);
        near(
            sample(&h).0.width,
            r.width * if reduced { 1. } else { 0.94 },
        );
        h.input(Input::Up(p));
        request(&mut h, true);
        h.ticks(90);
        assert_eq!(sample(&h), (r, 0.));
        h.input(Input::BeginNavigation);
        h.input(Input::Key(NavigationKey::Tab));
        for (enabled, key) in [(true, NavigationKey::Space), (false, NavigationKey::Enter)] {
            h.upsert(reminder(View::toggle(enabled, None)));
            if reduced {
                assert_eq!(h.stage.focus_ring().unwrap().contour.center, p);
                h.input(Input::Key(key));
                assert!(h.stage.drain_events().next().is_none());
            }
            let frames = h.ticks(144);
            assert_eq!(sample(&h), (r, f32::from(enabled)));
            assert_eq!(h.stage.focus_ring().unwrap().contour.center, p);
            h.input(Input::Key(key));
            request(&mut h, !enabled);
            let idle = h.ticks(144);
            println!(
                "toggle reduced={reduced} enabled={enabled}: {frames} frames at 144 Hz; idle={idle}"
            );
            assert_eq!(idle, 0);
            assert_eq!(h.stage.next_deadline(), None);
        }
    }
}

#[test]
fn keyboard_waits_for_the_new_toggle_to_be_visible_and_interactive() {
    for (reduced, delay) in [(false, 5), (true, 0)] {
        let mut a = snapshot("focus", 1);
        a.views.expanded.trailing = Some(View::toggle(false, None).key("old"));
        let mut h = Host::new(reduced);
        h.upsert(a.clone());
        h.ticks(144);
        h.click(h.center(Anchor::Dock));
        h.ticks(144);
        h.input(Input::BeginNavigation);
        h.ticks(90);
        let p = h.stage.focus_ring().unwrap().contour.center;
        a.views.expanded.trailing = Some(View::toggle(false, None).key("remind"));
        h.upsert(a);
        h.ticks(delay);
        assert_eq!(h.stage.hit_test(p).unwrap().toggle, None);
        h.input(Input::Key(NavigationKey::Space));
        assert!(h.stage.drain_events().next().is_none());
        assert!(h.stage.focus_ring().is_none());
        h.ticks(90);
        assert_eq!(h.stage.focus_ring().unwrap().contour.center, p);
        h.input(Input::Key(NavigationKey::Enter));
        request(&mut h, true);
    }
}

#[test]
fn toggle_press_keeps_its_edge_until_the_pointer_moves_outside() {
    let mut h = open(false, View::toggle(false, None));
    let c = sample(&h).0.midpoint();
    let edge = Point::new(c.x + 21.5, c.y + 0.5);
    h.input(left_down(edge));
    h.ticks(60);
    assert_eq!(h.stage.hit_test(edge).unwrap().toggle, Some(true));
    h.input(Input::Up(edge));
    request(&mut h, true);
    h.input(left_down(edge));
    h.ticks(30);
    // 只移动 1 DIP，未到起拖阈值，仍须因离开原胶囊而取消。
    h.input(Input::Move(Point::new(edge.x + 1., edge.y)));
    h.input(Input::Up(edge));
    assert!(h.stage.drain_events().next().is_none());
}

#[test]
fn toggle_press_keeps_exact_pixel_centers_on_the_capsule_boundary() {
    for (scale, x, y) in [(1.25, 1172., 117.), (1.5, 1182., 121.)] {
        let screen = Rect::new(0., 0., 1920. / scale, 1080. / scale);
        let mut h = Host::new(false);
        h.input(Input::Viewport(Viewport {
            monitor: screen,
            work: screen,
        }));
        h.upsert(reminder(View::toggle(false, None)));
        h.ticks(180);
        h.click(h.center(Anchor::Dock));
        h.ticks(180);
        // Win32 按像素中心换算 DIP，这两点分别恰好落在右端盖和上边界。
        let p = Point::new((x + 0.5) / scale, (y + 0.5) / scale);
        assert_eq!(h.stage.hit_test(p).unwrap().toggle, Some(true));
        h.input(left_down(p));
        for frame in 1..=60 {
            h.tick();
            assert_eq!(
                h.stage.hit_test(p).unwrap().toggle,
                Some(true),
                "{scale}×, frame {frame}"
            );
        }
        h.input(Input::Up(p));
        request(&mut h, true);
    }
}

#[test]
fn reduced_motion_recolor_keeps_the_same_toggle_press() {
    for value in [false, true] {
        let mut h = open(true, View::toggle(value, None));
        let p = sample(&h).0.midpoint();
        h.input(left_down(p));
        h.ticks(10);
        h.upsert(reminder(View::toggle(
            value,
            Some(Color::SEMANTIC_POSITIVE),
        )));
        assert_eq!(h.stage.hit_test(p).unwrap().toggle, Some(!value));
        h.ticks(30);
        h.input(Input::Up(p));
        request(&mut h, !value);
    }
}

#[test]
fn toggle_reversal_keeps_one_thumb_and_continues_at_its_current_velocity() {
    let mut h = open(false, View::toggle(false, None));
    h.upsert(reminder(View::toggle(true, None)));
    h.ticks(6);
    let before = sample(&h);
    assert!((0.2..0.5).contains(&before.1));
    // 拨钮尚在左边，但最新快照已经开启，再点应请求关闭。
    h.click(before.0.midpoint());
    request(&mut h, false);
    h.upsert(reminder(View::toggle(false, None)));
    assert_eq!(sample(&h), before);
    h.tick();
    assert!(sample(&h).1 > before.1);
    h.ticks(144);
    assert_eq!(sample(&h).1, 0.);
    assert!(h.stage.is_settled());
    h.upsert(reminder(View::toggle(true, None)));
    h.ticks(6);
    h.input(Input::ReducedMotion(true));
    assert_eq!(sample(&h).1, 1.);
}

#[test]
fn toggle_press_cannot_transfer_across_state_or_kind_changes_with_the_same_key() {
    let off = View::toggle(false, None);
    let button = View::button(View::symbol("Clock")).frame(Some(44.), Some(26.));
    let slider = View::slider(0.5, None).frame(Some(44.), None);
    for (from, to) in [
        (off.clone(), View::toggle(true, None)),
        (off.clone(), button.clone()),
        (button, off.clone()),
        (off.clone(), slider.clone()),
        (slider, off),
    ] {
        let mut h = open(false, from);
        let mut point = None;
        h.stage.draw_commands(|c| {
            if c.path.slot == Slot::Trailing && c.path.children.is_empty() {
                point = Some(c.rect.midpoint());
            }
        });
        let p = point.unwrap();
        h.input(left_down(p));
        h.upsert(reminder(to));
        h.ticks(90);
        h.input(Input::Up(p));
        assert!(!h.stage.pointer_captured());
        assert!(h.stage.drain_events().next().is_none());
    }
}

#[test]
fn compact_toggle_opens_the_activity_and_nested_toggle_only_activates_its_parent() {
    let mut a = reminder(View::button(View::hstack(
        0.,
        vec![View::toggle(true, None)],
    )));
    a.views.compact_leading = Some(View::toggle(true, None));
    a.views.minimal = a.views.compact_leading.clone();
    let minimal = island_core::layout::minimal(&a.views, None, &Monospace);
    let t = &minimal.primitives[0];
    assert!(matches!(t.paint, Paint::Toggle(t) if !t.interactive && t.value));
    assert_eq!((t.rect.width, t.rect.height), (22., 13.));
    let mut h = Host::new(false);
    h.upsert(a);
    h.ticks(144);
    let mut point = None;
    h.stage.draw_commands(|c| {
        assert!(matches!(c.paint, Paint::Toggle(t) if !t.interactive));
        assert_eq!((c.rect.width, c.rect.height), (34., 20.));
        point = Some(c.rect.midpoint());
    });
    h.click(point.unwrap());
    h.ticks(144);
    h.click(sample(&h).0.midpoint());
    assert!(
        matches!(h.stage.drain_events().collect::<Vec<_>>().as_slice(),
        [StageEvent::Click { toggle: None, node: NodeId::Stable(Identity::Key(k)), .. }] if k.0.as_ref() == "remind")
    );
}

#[test]
fn toggle_discards_a_cancelled_press_and_does_not_dismiss_the_alert() {
    let mut h = Host::new(false);
    let alert = AlertSnapshot::new(id("banner"), reminder(View::toggle(true, None)).views);
    h.input(Input::Command(HostCommand::Alert(Box::new(alert))));
    h.ticks(144);
    let p = sample(&h).0.midpoint();
    h.input(left_down(p));
    h.input(Input::CaptureLost);
    h.input(Input::Up(p));
    assert!(h.stage.drain_events().next().is_none());
    h.click(p);
    request(&mut h, false);
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("banner")))
    );
}
