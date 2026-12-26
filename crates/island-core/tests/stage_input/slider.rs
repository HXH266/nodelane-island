use super::*;
use island_core::{
    activity::ExpandedSize,
    stage::NavigationKey,
    theme::Theme,
    view::{Grid, ViewKind},
};

fn music(key: &str, value: f32) -> ActivitySnapshot {
    let mut a = snapshot("music", 1);
    a.views.expanded.bottom = Some(View::slider(value, None).key(key));
    a
}

fn slider(h: &Host) -> (Rect, f32) {
    let mut result = None;
    h.stage.draw_commands(|c| {
        if c.interactive && matches!(c.paint, Paint::Slider(_)) {
            if !h.stage.capturing() {
                assert_eq!(c.thumb_radius, 0.);
            }
            result = Some((c.rect, c.progress.unwrap()));
        }
    });
    result.expect("visible slider")
}

fn open(reduced: bool) -> (Host, Rect) {
    let mut h = Host::new(reduced);
    h.upsert(music("track", 0.25));
    h.ticks(180);
    h.click(h.center(Anchor::Dock));
    h.ticks(180);
    let (rect, value) = slider(&h);
    assert_eq!((rect.height, value), (6., 0.25));
    (h, rect)
}

fn commits(h: &mut Host) -> Vec<f32> {
    h.stage
        .drain_events()
        .map(|event| match event {
            StageEvent::SliderCommit {
                owner, node, value, ..
            } => {
                assert_eq!(owner, Owner::Activity(id("music")));
                assert_eq!(node, NodeId::Stable(Identity::Key("track".into())));
                value
            }
            other => panic!("unexpected event: {other:?}"),
        })
        .collect()
}

#[test]
fn drag_previews_locally_across_updates_and_releases_once_at_the_final_pointer() {
    for reduced in [false, true] {
        let (mut h, rect) = open(reduced);
        let mid = rect.midpoint();
        h.input(left_down(Point::new(mid.x, mid.y + 9.)));
        assert!(h.stage.pointer_captured() && h.stage.needs_escape());
        h.tick();
        assert!((0.25..0.5).contains(&slider(&h).1));
        h.input(Input::Move(Point::new(rect.x - 20., mid.y + 300.)));
        h.input(Input::Leave);
        h.upsert(music("track", 0.35));
        h.ticks(180);
        let (down, value) = slider(&h);
        assert_eq!((down.width, down.midpoint(), value), (rect.width, mid, 0.));
        assert_eq!(down.height, if reduced { 6. } else { 8. });
        h.stage.draw_commands(|c| {
            if matches!(c.paint, Paint::Slider(_)) {
                assert_eq!(c.thumb_radius, if reduced { 5. } else { 7. });
            }
        });
        assert_eq!(h.stage.next_deadline(), None);
        assert!(commits(&mut h).is_empty());
        h.input(Input::Up(Point::new(rect.right() + 40., mid.y + 300.)));
        assert!(!h.stage.pointer_captured());
        assert!(h.stage.collapse_deadline().is_some());
        assert_eq!(commits(&mut h), [1.]);
        h.input(Input::Move(mid));
        h.ticks(180);
        assert_eq!(slider(&h).1, 1.);
        // 即便拒绝后发布的内容完全相同，也必须撤回乐观预览。
        h.upsert(music("track", 0.35));
        h.ticks(180);
        assert_eq!(slider(&h).1, 0.35);
        h.click(mid);
        assert_eq!(commits(&mut h), [0.5]);
        h.input(Input::Leave);
        h.input(Input::Move(mid));
        h.ticks(180);
        assert_eq!(h.ticks(144), 0);
        assert_eq!(h.stage.next_deadline(), None);
    }
}

#[test]
fn interruption_drops_capture_and_late_release_never_targets_a_successor() {
    for cancel in [
        Input::CaptureLost,
        Input::Key(NavigationKey::Escape),
        Input::Reload("test".into()),
        Input::Hidden(true),
        alert("alarm", "prominent"),
        Input::Command(HostCommand::Upsert(Box::new(music("new", 0.4)))),
        Input::Unload("test".into()),
    ] {
        let (mut h, rect) = open(false);
        let mut policy = PluginPolicy::default();
        policy.channels.insert(
            "prominent".into(),
            ChannelPolicy::Alert {
                level: InterruptionLevel::Prominent,
                enabled: true,
            },
        );
        h.input(Input::Configure("test".into(), policy));
        h.input(left_down(rect.midpoint()));
        h.input(Input::Move(Point::new(rect.right(), rect.midpoint().y)));
        h.upsert(music("track", 0.4));
        h.ticks(20);
        assert!(h.stage.capturing());
        h.input(cancel);
        assert!(!h.stage.pointer_captured());
        h.stage.draw_commands(|c| assert_eq!(c.thumb_radius, 0.));
        h.input(Input::Up(rect.midpoint()));
        assert!(commits(&mut h).is_empty());
        h.ticks(70);
        if h.stage.arbiter().decision().expanded(Anchor::Dock)
            == Some(&Owner::Activity(id("music")))
        {
            assert_eq!(slider(&h).1, 0.4);
        }
    }
}

#[test]
fn compression_to_zero_cancels_the_drag_before_the_old_track_fades() {
    let (mut h, rect) = open(false);
    let p = rect.midpoint();
    h.input(left_down(p));
    assert!(h.stage.capturing());
    let mut next = music("track", 0.25);
    let bar = next
        .views
        .expanded
        .bottom
        .take()
        .unwrap()
        .frame(Some(80.), None);
    let mut label = View::text("expanded", TextStyle::Label).frame(Some(340.), None);
    label.common.layout_priority = 1.;
    next.views.expanded.bottom = Some(View::hstack(0., vec![bar, label]));
    h.upsert(next);
    assert!(!h.stage.capturing());
    assert!(h.stage.hit_test(p).unwrap().slider.is_none());
    h.input(Input::Up(p));
    assert!(commits(&mut h).is_empty());
}

#[test]
fn a_fractional_gap_cannot_leave_a_keyboard_target_in_an_exhausted_row() {
    let mut h = Host::new(false);
    let mut a = music("track", 0.5);
    let bar = a.views.expanded.bottom.take().unwrap();
    let mut icon = View::symbol("Music").frame(Some(3.1), None);
    icon.common.shrink = false;
    a.views.expanded.bottom = Some(View::hstack(10., vec![icon, bar]).frame(Some(12.), None));
    h.upsert(a);
    h.ticks(180);
    h.click(h.center(Anchor::Dock));
    h.ticks(180);
    h.input(Input::BeginNavigation);
    h.input(Input::Key(NavigationKey::Right));
    assert!(commits(&mut h).is_empty());
    h.stage
        .draw_commands(|c| assert!(!matches!(c.paint, Paint::Slider(_))));
}

#[test]
fn zero_area_during_reflow_blocks_pointer_and_keyboard_until_the_control_returns() {
    for (control, key) in [
        (View::button(View::symbol("Play")), NavigationKey::Enter),
        (View::slider(0.5, None), NavigationKey::Right),
    ] {
        let mut h = Host::new(false);
        let mut control = control.key("track").frame(Some(340.), None);
        control.common.layout_priority = 1.;
        let row = |priority| {
            let mut a = snapshot("music", 1);
            let mut label = View::text("title", TextStyle::Title).frame(Some(339.), None);
            label.common.layout_priority = priority;
            a.views.expanded.bottom = Some(View::hstack(0., vec![control.clone(), label]));
            a
        };
        h.upsert(row(0.));
        h.ticks(180);
        h.click(h.center(Anchor::Dock));
        h.ticks(180);
        h.input(Input::BeginNavigation);
        h.upsert(row(2.));
        // 340 → 1 DIP 的弹簧过冲会短暂触及零宽；按实际采样找这一帧。
        let p = (0..90)
            .find_map(|_| {
                h.tick();
                let mut point = None;
                h.stage.draw_commands(|c| {
                    if matches!(c.paint, Paint::Button(_) | Paint::Slider(_)) && c.rect.width == 0.
                    {
                        point = Some(c.rect.midpoint());
                    }
                });
                point
            })
            .expect("zero-width frame");
        h.input(Input::Key(key));
        assert!(h.stage.drain_events().next().is_none());
        let hit = h.stage.hit_test(p).unwrap();
        assert!(hit.button.is_none() && hit.slider.is_none());
        h.ticks(180);
        h.input(Input::Key(key));
        assert!(matches!(
            h.stage.drain_events().next(),
            Some(StageEvent::Click { .. } | StageEvent::SliderCommit { .. })
        ));
    }
}

#[test]
fn keyed_reflow_keeps_the_preview_under_the_pointer_and_refreshes_the_path() {
    let (mut h, rect) = open(false);
    let p = rect.midpoint();
    h.input(left_down(p));
    let mut next = music("track", 0.26);
    let bar = next.views.expanded.bottom.take().unwrap();
    next.views.expanded.bottom = Some(View::hstack(8., vec![View::symbol("Music"), bar]));
    h.upsert(next);
    h.ticks(180);
    let (moved, preview) = slider(&h);
    assert!(moved.x > rect.x);
    near(moved.x + preview * moved.width, p.x);
    h.input(Input::Up(p));
    let events = h.stage.drain_events().collect::<Vec<_>>();
    let [StageEvent::SliderCommit { path, value, .. }] = events.as_slice() else {
        panic!("one slider commit");
    };
    assert_eq!(path.children.as_ref(), &[1]);
    assert_eq!(*value, preview);
}

fn pager_theme(width: f32, height: f32) -> Input {
    let mut theme = Theme::default();
    theme.layout.xl.width = Some(width);
    theme.layout.xl.height = Some(height);
    theme.layout.xl.padding_x = Some(24.);
    theme.layout.xl.padding_y = Some(20.);
    Input::Theme(Some(theme.into()))
}

fn grid(items: Vec<View>) -> View {
    let mut pager = View::pager(items).key("songs");
    let ViewKind::Pager { grid, .. } = &mut pager.kind else {
        unreachable!()
    };
    *grid = Some(Grid {
        min_w: 100.,
        min_h: 56.,
        spacing: 8.,
    });
    pager
}

fn drag_in_expanded(bottom: View, center: Option<View>, height: f32) -> (Host, Point) {
    let mut a = snapshot("music", 1);
    a.views.expanded = ExpandedViews {
        size: ExpandedSize::Xl,
        header_height: center.is_none().then_some(0.),
        center,
        bottom: Some(bottom),
        ..Default::default()
    };
    let mut h = Host::new(false);
    h.input(pager_theme(364., height));
    h.upsert(a);
    h.input(Input::OpenActivity(id("music"), false));
    h.ticks(180);
    let rect = slider(&h).0;
    let p = rect.midpoint();
    h.input(left_down(Point::new(rect.x + rect.width * 0.25, p.y)));
    h.input(Input::Move(p));
    h.ticks(180);
    assert!(h.stage.pointer_captured());
    near(slider(&h).1, 0.5);
    (h, p)
}

#[test]
fn grid_regrouping_cancels_the_drag_even_when_the_slider_stays_on_the_first_page() {
    for (count, height, new_width, new_height) in [
        (3, 160., 363., 160.), // 净宽 316 → 315，第三项换行，仍只有一页。
        (6, 224., 363., 224.), // 3×2 → 2×3，容量不变。
        (6, 160., 364., 159.), // 3×2 → 3×1，仅容量改变。
    ] {
        let mut items = vec![View::symbol("Music"); count];
        items[2] = View::slider(0.25, None).key("track");
        let (mut h, p) = drag_in_expanded(grid(items), None, height);
        h.input(pager_theme(new_width, new_height));
        assert!(!h.stage.pointer_captured());
        h.ticks(180);
        let (rect, value) = slider(&h);
        assert_eq!(value, 0.25);
        h.input(Input::Up(p));
        assert!(commits(&mut h).is_empty());
        h.click(Point::new(rect.x + rect.width * 0.75, rect.midpoint().y));
        assert_eq!(commits(&mut h), [0.75]);
    }
}

#[test]
fn resizing_grid_cells_manual_pages_or_another_slot_keeps_the_live_slider_track() {
    let track = View::slider(0.25, None).key("track");
    let bar = View::progress(0.25, None);
    let row = vec![bar.clone(), bar, track.clone()];
    for (bottom, center, width) in [
        (grid(row.clone()), None, 388.),
        (View::pager(vec![View::hstack(8., row)]), None, 268.),
        (grid(vec![View::symbol("Music"); 3]), Some(track), 363.),
    ] {
        let (mut h, p) = drag_in_expanded(bottom, center, 160.);
        h.input(pager_theme(width, 160.));
        h.ticks(180);
        assert!(h.stage.pointer_captured());
        let (moved, preview) = slider(&h);
        near(moved.x + preview * moved.width, p.x);
        h.input(Input::Up(p));
        assert_eq!(commits(&mut h), [preview]);
    }
}

#[test]
fn arrow_keys_accumulate_against_the_target_and_stop_at_the_end() {
    let (mut h, rect) = open(false);
    h.input(Input::BeginNavigation);
    assert_eq!(
        h.stage.focus_ring().unwrap().contour.center,
        rect.midpoint()
    );
    h.upsert(music("track", 0.98));
    for key in [
        NavigationKey::Right,
        NavigationKey::Up,
        NavigationKey::Right,
        NavigationKey::Down,
    ] {
        h.input(Input::Key(key));
    }
    assert_eq!(commits(&mut h), [0.99, 1., 0.99]);
    h.ticks(180);
    assert_eq!(slider(&h).1, 0.99);
    for (key, end) in [(NavigationKey::Right, 1.), (NavigationKey::Left, 0.)] {
        h.upsert(music("track", 0.5));
        for _ in 0..51 {
            h.input(Input::Key(key));
        }
        let values = commits(&mut h);
        assert_eq!(values.len(), 50);
        assert_eq!(values[49], end);
    }
}
