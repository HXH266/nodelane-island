use super::*;
use island_core::{
    activity::ExpandedSize,
    stage::NavigationKey,
    theme::{ExpandedMetrics, Theme},
    view::{
        ContentTransition::{Instant, Numeric},
        Grid, MAX_GRID_ITEMS, ViewKind,
    },
};

fn pages(order: &[&str]) -> ActivitySnapshot {
    let mut a = snapshot("music", 1);
    a.views.expanded.bottom = Some(
        View::pager(
            order
                .iter()
                .map(|key| match *key {
                    "seek" => View::slider(0.5, None).key("seek"),
                    "info" => View::text("info", TextStyle::Title).key("info"),
                    key => View::button(View::text(key, TextStyle::Label)).key(key),
                })
                .collect(),
        )
        .key("pages"),
    );
    a
}

fn open(reduced: bool, order: &[&str]) -> (Host, Point) {
    let mut h = Host::new(reduced);
    h.upsert(pages(order));
    h.ticks(180);
    h.click(h.center(Anchor::Dock));
    h.ticks(180);
    let center = h.blob(&BlobId::Expanded(Anchor::Dock)).contour.center;
    (h, center)
}

fn observing(mut a: ActivitySnapshot) -> ActivitySnapshot {
    let ViewKind::Pager { notify, .. } = &mut a.views.expanded.bottom.as_mut().unwrap().kind else {
        unreachable!()
    };
    *notify = true;
    a
}

fn assert_turn(h: &mut Host, index: u8, key: &str) {
    let mut events = h.stage.drain_events();
    let Some(StageEvent::PageChanged(page)) = events.next() else {
        panic!("缺少翻页通知")
    };
    assert_eq!(page.id, id("music"));
    assert_eq!(page.index, index);
    assert_eq!(page.key, Some(key.into()));
    assert!(events.next().is_none());
}

fn indicator(h: &Host) -> Option<f32> {
    let mut result = None;
    h.stage.draw_commands(|c| {
        if matches!(c.paint, Paint::PageIndicator { .. }) {
            assert!(result.is_none());
            result = c.progress;
        }
    });
    result
}

fn print_queue(count: usize) -> ActivitySnapshot {
    let mut a = snapshot("queue", 1);
    let jobs = (1..=count)
        .map(|i| {
            let label = i.to_string();
            View::button(View::text(&label, TextStyle::Label)).key(label.as_str())
        })
        .collect();
    let mut pager = View::pager(jobs).key("jobs");
    let ViewKind::Pager { grid, .. } = &mut pager.kind else {
        unreachable!()
    };
    *grid = Some(Grid {
        min_w: 100.,
        min_h: 56.,
        spacing: 8.,
    });
    let v = &mut a.views.expanded;
    v.size = ExpandedSize::Xl;
    v.header_height = Some(0.);
    v.bottom = Some(pager);
    a
}

fn queue_theme(width: f32, height: f32) -> Input {
    let mut t = Theme::default();
    t.layout.xl = ExpandedMetrics {
        width: Some(width),
        height: Some(height),
        padding_x: Some(24.),
        padding_y: Some(20.),
        ..Default::default()
    };
    Input::Theme(Some(t.into()))
}

fn jobs(h: &Host) -> Vec<usize> {
    let mut visible = Vec::new();
    h.stage.draw_commands(|c| {
        if c.interactive && matches!(c.paint, Paint::Button(_)) {
            let hit = h.stage.hit_test(c.rect.midpoint()).unwrap();
            assert_eq!(hit.button.unwrap(), (c.node.clone(), c.path.clone()));
            visible.push(c.path.children[0]);
        }
    });
    visible
}

fn assert_job(h: &mut Host, key: &str, children: &[usize]) {
    let mut events = h.stage.drain_events();
    let Some(StageEvent::Click {
        owner, node, path, ..
    }) = events.next()
    else {
        panic!("应激活指定任务")
    };
    assert_eq!(owner, Owner::Activity(id("queue")));
    assert_eq!(node, NodeId::Stable(Identity::Key(key.into())));
    assert_eq!(path.slot, Slot::Bottom);
    assert_eq!(path.children.as_ref(), children);
    assert!(events.next().is_none());
}

#[test]
fn grid_reflows_one_snapshot_and_keeps_the_fifth_job_focused() {
    for reduced in [false, true] {
        for theme_first in [false, true] {
            let mut h = Host::new(reduced);
            if theme_first {
                h.input(queue_theme(368., 160.));
            }
            h.upsert(print_queue(9));
            if !theme_first {
                h.input(queue_theme(368., 160.));
            }
            h.input(Input::OpenActivity(id("queue"), false));
            h.ticks(180);
            h.input(Input::BeginNavigation);
            for _ in 0..4 {
                h.input(Input::Key(NavigationKey::Tab));
            }
            assert_eq!(jobs(&h), [0, 1, 2, 3, 4, 5]);
            for (width, page, visible) in [(268., 0.5, 4..8), (368., 0., 0..6)] {
                h.input(queue_theme(width, 160.));
                // 同一份快照在重排时就应确定焦点与目标页，无需等到动效结束再换页。
                let focused = h.stage.focused_button().unwrap();
                assert_eq!(focused.accessible_name.as_deref(), Some("5"));
                assert_eq!(indicator(&h), Some(page));
                h.input(Input::Key(NavigationKey::Enter));
                assert_job(&mut h, "5", &[4]);
                h.ticks(180);
                near(h.blob(&CARD).contour.rect().width, width);
                assert_eq!(jobs(&h), visible.collect::<Vec<_>>());
                let point = h.stage.focus_ring().unwrap().contour.center;
                h.input(Input::Key(NavigationKey::Enter));
                assert_job(&mut h, "5", &[4]);
                h.click(point);
                assert_job(&mut h, "5", &[4]);
            }
            h.input(Input::Key(NavigationKey::PageDown));
            h.ticks(180);
            assert_eq!(jobs(&h), [6, 7, 8]);
            assert_eq!(h.ticks(144), 0);
            assert_eq!(h.stage.next_deadline(), None);
        }
    }
}

#[test]
fn grid_focus_follows_a_nested_key_when_its_original_path_changes() {
    let mut h = Host::new(true);
    h.input(queue_theme(268., 160.));
    let queue = |reorder| {
        let mut a = print_queue(9);
        let ViewKind::Pager { pages, .. } = &mut a.views.expanded.bottom.as_mut().unwrap().kind
        else {
            unreachable!()
        };
        for item in pages.iter_mut() {
            *item = View::hstack(0., vec![item.clone()]);
        }
        if reorder {
            pages.swap(0, 8);
        }
        a
    };
    h.upsert(queue(false));
    h.input(Input::OpenActivity(id("queue"), false));
    h.ticks(180);
    h.input(Input::BeginNavigation);
    h.upsert(queue(true));
    h.ticks(180);
    assert_eq!(jobs(&h), [8]);
    assert_eq!(indicator(&h), Some(1.));
    h.input(Input::Key(NavigationKey::Enter));
    assert_job(&mut h, "1", &[8, 0]);

    // 新代即使复用全部 Key，也不能把上一代的焦点页当作首显页。
    let mut fresh = queue(true);
    let pager = fresh.views.expanded.bottom.as_mut().unwrap();
    let ViewKind::Pager { generation, .. } = &mut pager.kind else {
        unreachable!()
    };
    *generation += 1;
    h.upsert(fresh);
    h.ticks(180);
    assert_eq!(jobs(&h), [0, 1, 2, 3]);
    h.input(Input::Key(NavigationKey::Enter));
    assert_job(&mut h, "9", &[0, 0]);
}

#[test]
fn grid_reflow_drops_stale_presses_drags_and_half_wheel_steps() {
    let mut h = Host::new(false);
    h.input(queue_theme(368., 160.));
    h.upsert(print_queue(9));
    h.input(Input::OpenActivity(id("queue"), false));
    h.ticks(180);
    let p = control_at(&h, 0);
    h.input(left_down(p));
    h.input(queue_theme(268., 160.));
    assert!(!h.stage.pointer_captured());
    h.input(Input::Up(p));
    h.ticks(180);
    let p = control_at(&h, 0);
    let up = Point::new(p.x, p.y - 38.);
    h.input(left_down(p));
    h.input(Input::Move(up));
    assert!(h.stage.capturing());
    h.input(queue_theme(368., 160.));
    assert!(!h.stage.pointer_captured());
    h.input(Input::Up(up));
    h.ticks(180);
    let point = h.blob(&CARD).contour.center;
    let half = Input::Wheel { point, delta: -60 };
    h.input(half.clone());
    h.input(queue_theme(268., 160.));
    h.input(half.clone());
    h.ticks(180);
    assert_eq!(jobs(&h), [0, 1, 2, 3]);
    h.input(half);
    h.ticks(180);
    assert_eq!(jobs(&h), [4, 5, 6, 7]);
    // 没有键盘焦点时，原页首个仍在的任务 5 回到宽版第一页。
    h.input(queue_theme(368., 160.));
    h.ticks(180);
    assert_eq!(jobs(&h), [0, 1, 2, 3, 4, 5]);
    assert!(h.stage.drain_events().next().is_none());
}

fn control_at(h: &Host, index: usize) -> Point {
    let mut center = None;
    h.stage.draw_commands(|c| {
        if c.interactive && matches!(c.paint, Paint::Button(_)) && c.path.children[0] == index {
            center = Some(c.rect.midpoint());
        }
    });
    center.unwrap()
}

#[test]
fn grid_only_reserves_missing_page_margin_after_exceeding_one_page() {
    let mut h = Host::new(true);
    let mut theme = Theme::default();
    theme.layout.xl = ExpandedMetrics {
        width: Some(223.),
        height: Some(160.),
        padding_x: Some(6.),
        padding_y: Some(20.),
        ..Default::default()
    };
    h.input(Input::Theme(Some(theme.into())));
    // 右侧已有 6 + 3，单页 208 恰好两列；第五项出现后补足到 18，只剩 199。
    for (count, visible, right) in [(4, 4, 9.), (5, 2, 18.)] {
        let mut a = print_queue(count);
        let pager = a.views.expanded.bottom.as_mut().unwrap();
        pager.common.padding.right = 3.;
        let ViewKind::Pager { pages, .. } = &mut pager.kind else {
            unreachable!()
        };
        pages.fill(View::slider(0.5, None));
        h.upsert(a);
        h.input(Input::OpenActivity(id("queue"), false));
        h.ticks(180);
        let card = h.blob(&CARD).contour.rect();
        let mut tracks = Vec::new();
        h.stage.draw_commands(|c| {
            if matches!(c.paint, Paint::Slider(_)) && c.interactive {
                let hit = h.stage.hit_test(c.rect.midpoint()).unwrap();
                assert_eq!(hit.slider.unwrap(), (c.node.clone(), c.path.clone()));
                tracks.push(c.rect);
            }
        });
        assert_eq!(tracks.len(), visible);
        near(tracks[0].x - card.x, 6.);
        near(card.right() - tracks[1].right(), right);
        assert_eq!(indicator(&h).is_some(), count > 4);
    }
}

#[test]
fn grid_all_32_jobs_remain_reachable_in_a_viewport_smaller_than_one_cell() {
    let mut h = Host::new(true);
    h.input(queue_theme(128., 90.));
    h.upsert(print_queue(MAX_GRID_ITEMS));
    h.input(Input::OpenActivity(id("queue"), false));
    h.ticks(180);
    h.input(Input::BeginNavigation);
    for i in 0..MAX_GRID_ITEMS {
        assert_eq!(jobs(&h), [i]);
        near(indicator(&h).unwrap(), i as f32 / 31.);
        h.input(Input::Key(NavigationKey::Enter));
        assert_job(&mut h, &(i + 1).to_string(), &[i]);
        h.input(Input::Key(NavigationKey::PageDown));
        h.ticks(180);
    }
    assert_eq!(jobs(&h), [31]);
    h.stage.draw_commands(|c| {
        if let Paint::PageIndicator { count, .. } = c.paint {
            assert_eq!(*count, 32);
            near(c.rect.height, 58.);
        }
    });
}

fn control(h: &Host, key: &str) -> Point {
    let mut result = None;
    h.stage.draw_commands(|c| {
        if c.interactive && matches!(c.paint, Paint::Button(_) | Paint::Slider(_)) {
            assert_eq!(c.node, &NodeId::Stable(Identity::Key(key.into())));
            assert!(result.is_none());
            result = Some(c.rect.midpoint());
        }
    });
    result.expect("current page's control")
}

fn mapped_pages(order: &[&str]) -> ActivitySnapshot {
    let mut a = pages(order);
    let mut dial = View::ring(0.5, None).key("dial");
    let ViewKind::Ring(ring) = &mut dial.kind else {
        unreachable!()
    };
    ring.center = Some(Box::new(View::text("A", TextStyle::Caption).key("label")));
    a.views.compact_leading = Some(dial);
    a.views.compact_trailing = Some(
        View::text_with("7", TextStyle::Metric, None, Some(Numeric))
            .frame(Some(56.), None)
            .key("value"),
    );
    let ViewKind::Pager { open_from, .. } = &mut a.views.expanded.bottom.as_mut().unwrap().kind
    else {
        unreachable!()
    };
    std::sync::Arc::make_mut(open_from).extend([
        ("dial".into(), "second".into()),
        ("value".into(), "third".into()),
    ]);
    a
}

fn compact_center(h: &Host, slot: Slot) -> Point {
    let mut point = None;
    h.stage.draw_commands(|c| {
        if c.path.slot == slot {
            point = Some(c.rect.midpoint());
        }
    });
    point.unwrap()
}

#[test]
fn a_stack_surface_does_not_turn_its_key_into_a_page_route() {
    let mut a = mapped_pages(&["first", "second", "third"]);
    let mut group = View::hstack(0., vec![View::symbol("Clock")]).key("dial");
    group.common.surface = island_core::theme::palette::SurfaceId::Neutral;
    a.views.compact_leading = Some(group);
    let mut h = Host::new(true);
    h.upsert(a);
    h.ticks(180);
    h.click(compact_center(&h, Slot::CompactLeading));
    h.ticks(180);
    control(&h, "first");
}

#[test]
fn initial_page_is_stable_during_expansion_and_yields_to_icon_routes() {
    let publish = |index| {
        let mut a = observing(mapped_pages(&["first", "second", "third"]));
        a.views.compact_leading = Some(View::symbol("Download").key("dial"));
        a.views.compact_trailing = Some(View::symbol("Upload").key("value"));
        let ViewKind::Pager { initial_page, .. } =
            &mut a.views.expanded.bottom.as_mut().unwrap().kind
        else {
            unreachable!()
        };
        *initial_page = index;
        a
    };
    for reduced in [false, true] {
        let mut h = Host::new(reduced);
        h.upsert(publish(2));
        h.ticks(180);
        h.click(h.center(Anchor::Dock));
        h.ticks(16);
        assert_eq!(indicator(&h), Some(1.));
        // 展开中换标题并修改首显页，强制重新排版也不能跳页。
        let mut update = publish(0);
        update.views.expanded.center = Some(View::text("updated", TextStyle::Title));
        h.upsert(update);
        h.ticks(180);
        let point = control(&h, "third");
        h.input(Input::Wheel { point, delta: 120 });
        assert_turn(&mut h, 1, "second");
        h.ticks(180);
        h.upsert(publish(1));
        h.ticks(180);
        h.upsert(publish(2));
        assert_eq!(h.ticks(12), 0);
        control(&h, "second");
        for (slot, key) in [
            (Slot::CompactLeading, "second"),
            (Slot::CompactTrailing, "third"),
        ] {
            h.input(Input::OutsideDown);
            h.ticks(180);
            h.click(compact_center(&h, slot));
            h.ticks(180);
            control(&h, key);
            assert!(h.stage.drain_events().next().is_none());
        }
    }
}

#[test]
fn compact_dial_opens_directly_and_refresh_follows_the_turned_page() {
    use island_core::DockPosition::*;
    for (position, reduced) in [(TopCenter, false), (TopCenter, true), (RightCenter, false)] {
        let mut h = Host::new(reduced);
        h.input(Input::DockPosition(position));
        let mut next = observing(mapped_pages(&["first", "second", "third"]));
        h.upsert(next.clone());
        h.ticks(180);
        if position == RightCenter {
            // 侧边拨盘在悬停读数上，分页映射应命中读数而非原锚点。
            h.input(Input::Move(h.center(Anchor::Dock)));
            h.ticks(180);
        }
        h.click(compact_center(&h, Slot::CompactLeading));
        h.ticks(16);
        assert_eq!(indicator(&h), Some(0.5));
        h.ticks(180);
        let point = control(&h, "second");
        // 首显映射只影响下次展开，单独移除它不应重绘已打开的分页器。
        if let ViewKind::Pager { open_from, .. } =
            &mut next.views.expanded.bottom.as_mut().unwrap().kind
        {
            *open_from = Default::default();
        }
        h.upsert(next);
        assert_eq!(h.ticks(12), 0);
        assert!(h.stage.drain_events().next().is_none());
        h.input(Input::Wheel { point, delta: -120 });
        assert_turn(&mut h, 2, "third");
        h.ticks(180);
        assert_eq!(indicator(&h), Some(1.));
        // 触边和重排都不产生新的目标页通知。
        h.input(Input::Wheel { point, delta: -120 });
        let reordered = mapped_pages(&["first", "third", "second"]);
        h.upsert(observing(reordered.clone()));
        h.ticks(180);
        assert_eq!(indicator(&h), Some(0.5));
        control(&h, "third");
        assert!(h.stage.drain_events().next().is_none());
        h.input(Input::BeginNavigation);
        h.input(Input::Key(NavigationKey::PageUp));
        assert_turn(&mut h, 0, "first");
        h.ticks(180);
        // 仅移除回调不重绘，旧写法仍可翻页。
        h.upsert(reordered);
        assert_eq!(h.ticks(12), 0);
        h.input(Input::Key(NavigationKey::PageDown));
        h.ticks(180);
        assert_eq!(indicator(&h), Some(0.5));
        assert!(h.stage.drain_events().next().is_none());
    }
}

#[test]
fn a_wider_instant_reading_is_clickable_before_its_frame_finishes_resizing() {
    let mut h = Host::new(false);
    let reading = |value: &str| {
        let mut a = mapped_pages(&["first", "second", "third"]);
        a.views.compact_trailing =
            Some(View::text_with(value, TextStyle::Metric, None, Some(Instant)).key("value"));
        a
    };
    h.upsert(reading("1"));
    h.ticks(180);
    h.upsert(reading("123"));
    let mut point = compact_center(&h, Slot::CompactTrailing);
    h.stage.draw_commands(|c| {
        if c.path.slot == Slot::CompactTrailing {
            point.x += c.layout_size.width * c.scale / 3.;
            assert!(point.x > c.rect.right());
        }
    });
    h.click(point);
    h.ticks(180);
    control(&h, "third");
}

#[test]
fn detached_numeric_whitespace_uses_the_scaled_run_not_the_glyph() {
    let mut h = Host::new(false);
    h.upsert(mapped_pages(&["first", "second", "third"]));
    h.input(restore(id("music"), Placement::clamped(0.75, 0.5)));
    h.ticks(180);
    let anchor = h.anchor("music");
    assert!(matches!(anchor, Anchor::Detached(_)));
    let center = compact_center(&h, Slot::CompactTrailing);
    h.input(Input::Move(center));
    h.ticks(180);
    // 取悬停放大后才进入行框的留白，既不在原布局内，也不在单字的绘制矩形内。
    let point = Point::new(center.x + 29., center.y);
    let mut scaled = false;
    h.stage.draw_commands(|c| {
        if c.glyph == Some('7') {
            assert!(!c.rect.contains(point.x, point.y));
            scaled = c.rect.midpoint().x + c.layout_size.width * c.scale * 0.5 > point.x;
        }
    });
    assert!(scaled);
    h.click(point);
    h.ticks(180);
    assert_eq!(indicator(&h), Some(1.));
    control(&h, "third");
    h.input(Input::OutsideDown);
    h.ticks(180);
    h.click(h.center(anchor));
    h.ticks(180);
    assert_eq!(indicator(&h), Some(0.));
}

#[test]
fn compact_routes_yield_to_buttons_and_never_leak_to_other_activations() {
    let mut h = Host::new(false);
    let mut a = mapped_pages(&["first", "second"]);
    a.views.compact_leading = Some(View::button(View::symbol("Play")).key("dial"));
    h.upsert(a);
    h.ticks(180);
    h.click(compact_center(&h, Slot::CompactLeading));
    assert!(matches!(
        h.stage.drain_events().next(),
        Some(StageEvent::Click { .. })
    ));
    assert!(!h.stage.arbiter().decision().any_expanded());
    h.upsert(mapped_pages(&["first", "second"]));
    h.ticks(180);
    let dial = compact_center(&h, Slot::CompactLeading);
    h.input(left_down(dial));
    h.input(Input::Move(Point::new(dial.x + 5., dial.y)));
    assert!(h.stage.capturing());
    h.input(Input::CaptureLost);
    h.input(Input::Up(dial));
    h.ticks(180);
    assert!(!h.stage.arbiter().decision().any_expanded());
    h.input(Input::BeginNavigation);
    h.input(Input::Key(NavigationKey::Enter));
    h.ticks(180);
    assert_eq!(indicator(&h), Some(0.));
    h.input(Input::EndNavigation);
    h.ticks(180);
    // 数字仍声明了映射，但目标页已不在本次快照。
    h.click(compact_center(&h, Slot::CompactTrailing));
    h.ticks(180);
    assert_eq!(indicator(&h), Some(0.));
    h.input(Input::OutsideDown);
    let mut a = mapped_pages(&["first", "second"]);
    // 只有容器有 Key，子图元的相对路径不能代替显式 Key。
    a.views.compact_leading = Some(View::hstack(0., vec![View::symbol("Play")]).key("dial"));
    h.upsert(a);
    h.ticks(180);
    h.click(compact_center(&h, Slot::CompactLeading));
    h.ticks(180);
    assert_eq!(indicator(&h), Some(0.));
}

#[test]
fn changing_pager_key_replaces_visible_text_without_overprinting_the_first_page() {
    for reduced in [false, true] {
        let (mut h, point) = open(reduced, &["home", "city"]);
        h.input(Input::Wheel { point, delta: -120 });
        h.ticks(180);
        h.click(control(&h, "city"));
        let mut next = pages(&["home", "city"]);
        let pager = next.views.expanded.bottom.take().unwrap();
        next.views.expanded.bottom = Some(pager.key("new"));
        h.upsert(next);
        for _ in 0..40 {
            h.tick();
            let mut labels = 0;
            h.stage.draw_commands(|c| {
                if c.path.slot == Slot::Bottom
                    && let Paint::Text(run) = c.paint
                {
                    assert_eq!(&*run.text.content, "home");
                    labels += 1;
                }
            });
            assert_eq!(labels, 1);
        }
    }
}

#[test]
fn wheel_accumulates_inside_expanded_and_retargets_without_wrapping() {
    for reduced in [false, true] {
        let (mut h, point) = open(reduced, &["first", "second", "third"]);
        let wheel = |delta| Input::Wheel { point, delta };
        let original = control(&h, "first");
        h.input(wheel(-60));
        h.ticks(30);
        assert_eq!(indicator(&h), Some(0.));
        h.input(wheel(-60));
        h.input(wheel(-120));
        h.ticks(if reduced { 4 } else { 10 });
        let mut moving = 0;
        let mut labels = 0;
        h.stage.draw_commands(|c| {
            if c.path.slot == Slot::Bottom && matches!(c.paint, Paint::Text(_)) {
                assert_eq!(c.blur, 0.);
                labels += 1;
            }
            if matches!(c.paint, Paint::Button(_)) {
                assert!(!c.interactive);
                assert_eq!(c.page_clip.is_none(), reduced);
                assert_eq!(c.rect.midpoint().y == original.y, reduced);
                moving += 1;
            }
        });
        assert_eq!(moving, 2);
        assert_eq!(labels, if reduced { 1 } else { 2 });
        assert!((0. ..0.5).contains(&indicator(&h).unwrap()));
        h.ticks(180);
        assert_eq!(control(&h, "second").y, original.y);
        assert_eq!(indicator(&h), Some(0.5));
        h.input(wheel(-120));
        h.ticks(22);
        h.input(wheel(120));
        h.ticks(180);
        assert_eq!(indicator(&h), Some(0.5));
        h.input(wheel(120));
        h.ticks(180);
        h.input(wheel(120));
        h.ticks(180);
        assert_eq!(control(&h, "first"), original);
        assert_eq!(h.stage.next_deadline(), None);
        assert_eq!(h.ticks(144), 0);
        assert!(h.stage.drain_events().next().is_none());
    }
}

#[test]
fn resizing_the_header_mid_turn_keeps_pages_apart_and_returns_to_idle() {
    let mut a = snapshot("music", 1);
    let page = |key| {
        View::button(View::text(key, TextStyle::Label))
            .frame(None, Some(120.))
            .key(key)
    };
    a.views.expanded.bottom = Some(View::pager(vec![page("summary"), page("full")]));
    a.views.expanded.header_height = Some(32.);
    let mut h = Host::new(false);
    h.upsert(a.clone());
    h.ticks(180);
    h.click(h.center(Anchor::Dock));
    h.ticks(180);
    let point = h.blob(&CARD).contour.center;
    let mut times = Vec::new();
    for (height, key) in [(0., "full"), (32., "summary")] {
        if height == 0. {
            // 翻页通知早于第一帧，新页此时仍隐藏。
            h.input(Input::Wheel { point, delta: -120 });
        } else {
            // M 档无顶行时视口高 108，拖到半页松手，恢复顶行后视口缩至 64。
            let down = Point::new(point.x, point.y + 62.);
            h.input(left_down(point));
            h.input(Input::Move(down));
            h.ticks(90);
            assert!((indicator(&h).unwrap() - 0.5).abs() < 0.01);
            h.input(Input::Up(down));
        }
        a.views.expanded.header_height = Some(height);
        h.upsert(a.clone());
        let mut both_visible = false;
        for _ in 0..180 {
            measure_frame(&mut h, &mut times, |_| {});
            let mut bottom = None;
            h.stage.draw_commands(|c| {
                if matches!(c.paint, Paint::Button(_))
                    && let Some(clip) = c.page_clip
                {
                    assert!((clip.height - c.rect.height - 16.).abs() < 0.1);
                    if let Some(edge) = bottom.replace(c.rect.bottom()) {
                        assert!(edge <= c.rect.y);
                        both_visible = true;
                    }
                }
            });
        }
        assert!(both_visible);
        control(&h, key);
    }
    report("pager header", &mut times);
    assert_eq!(h.stage.next_deadline(), None);
    assert_eq!(h.ticks(144), 0);
}

#[test]
fn drag_captures_from_a_button_cancels_cleanly_and_never_steals_a_slider() {
    let order = ["first", "play", "seek"];
    let (mut h, point) = open(false, &order);
    h.upsert(observing(pages(&order)));
    let up = Point::new(point.x, point.y - 38.);
    h.input(left_down(point));
    h.input(Input::Move(up));
    assert!(h.stage.drain_events().next().is_none());
    h.input(Input::Up(up));
    assert_turn(&mut h, 1, "play");
    h.ticks(180);
    let start = control(&h, "play");
    let up = Point::new(start.x, start.y - 38.);
    // 打断翻页后失去捕获，应吸附到抓住的第二页，不回首页或补发通知。
    h.input(Input::Wheel { point, delta: -120 });
    assert_turn(&mut h, 2, "seek");
    h.ticks(2);
    for cancel in [
        Input::CaptureLost,
        Input::Key(NavigationKey::Escape),
        Input::Up(Point::new(start.x, start.y - 9.)),
    ] {
        h.input(left_down(start));
        h.input(Input::Move(up));
        h.input(Input::Leave);
        h.ticks(180);
        assert!(h.stage.needs_escape() && h.stage.pointer_captured());
        assert!(h.stage.collapse_deadline().is_none());
        assert!(indicator(&h).unwrap() > 0.75);
        assert!(h.stage.drain_events().next().is_none());
        h.input(cancel);
        h.input(Input::Up(start));
        h.ticks(180);
        assert!(!h.stage.pointer_captured());
        assert_eq!(indicator(&h), Some(0.5));
        assert!(h.stage.drain_events().next().is_none());
    }
    h.input(left_down(start));
    h.input(Input::Up(up));
    assert_turn(&mut h, 2, "seek");
    h.ticks(180);
    assert!(!h.stage.pointer_captured());
    let seek = control(&h, "seek");
    h.input(left_down(seek));
    h.input(Input::Move(Point::new(seek.x + 85., seek.y + 72.)));
    h.input(Input::Wheel {
        point: seek,
        delta: 120,
    });
    h.ticks(90);
    assert!(h.stage.pointer_captured());
    h.input(Input::Up(Point::new(seek.x + 85., seek.y + 72.)));
    // 松手后回到展开体，避免正常的离岛收起遮掉断言目标。
    h.input(Input::Move(seek));
    h.ticks(180);
    assert_eq!(indicator(&h), Some(1.));
    assert!(
        matches!(h.stage.drain_events().collect::<Vec<_>>().as_slice(),
        [StageEvent::SliderCommit { value, .. }] if *value == 0.75)
    );
}

#[test]
fn focus_and_hits_follow_keyed_pages_through_reorder_and_removal() {
    let (mut h, point) = open(false, &["first", "second", "info"]);
    h.input(Input::BeginNavigation);
    h.input(Input::Key(NavigationKey::Down));
    h.input(Input::Key(NavigationKey::Enter));
    assert!(h.stage.drain_events().next().is_none());
    h.ticks(180);
    let next = control(&h, "second");
    assert_eq!(h.stage.focus_ring().unwrap().contour.center, next);
    h.input(Input::Key(NavigationKey::PageDown));
    h.ticks(180);
    assert_eq!(indicator(&h), Some(1.));
    assert!(h.stage.hit_test(next).unwrap().button.is_none());
    h.input(Input::Key(NavigationKey::Up));
    h.ticks(180);
    h.input(left_down(point));
    h.input(Input::Move(Point::new(point.x, point.y - 24.)));
    assert!(h.stage.capturing());
    h.upsert(pages(&["info", "first", "second"]));
    assert!(!h.stage.pointer_captured());
    h.input(Input::Up(next));
    h.ticks(180);
    assert_eq!(indicator(&h), Some(1.));
    h.input(Input::Key(NavigationKey::Enter));
    assert!(
        matches!(h.stage.drain_events().collect::<Vec<_>>().as_slice(),
        [StageEvent::Click { path, .. }] if path.children.as_ref() == [2])
    );
    h.upsert(pages(&["first"]));
    h.ticks(180);
    assert_eq!(indicator(&h), None);
    assert_eq!(
        h.stage.focus_ring().unwrap().contour.center,
        control(&h, "first")
    );
    h.input(Input::Move(point));
    h.ticks(180);
    h.input(Input::Wheel { point, delta: -120 });
    assert_eq!(h.ticks(144), 0);
}

#[test]
fn interruption_releases_the_page_and_a_late_up_cannot_flip_or_click() {
    for cancel in [
        Input::Reload("test".into()),
        Input::Hidden(true),
        Input::CancelInteraction,
        alert("alarm", "prominent"),
        Input::Unload("test".into()),
    ] {
        let (mut h, start) = open(false, &["play", "seek"]);
        let mut policy = PluginPolicy::default();
        policy.channels.insert(
            "prominent".into(),
            ChannelPolicy::Alert {
                level: InterruptionLevel::Prominent,
                enabled: true,
            },
        );
        h.input(Input::Configure("test".into(), policy));
        let up = Point::new(start.x, start.y - 25.);
        h.input(left_down(start));
        h.input(Input::Move(up));
        h.ticks(20);
        assert!(h.stage.capturing());
        h.input(cancel);
        assert!(!h.stage.pointer_captured());
        h.input(Input::Up(up));
        h.ticks(180);
        assert!(indicator(&h).is_none_or(|x| x == 0.));
        assert!(!h.stage.drain_events().any(|event| matches!(
            event,
            StageEvent::Click { .. } | StageEvent::SliderCommit { .. }
        )));
    }
}

#[test]
fn page_marks_stay_clear_of_the_slider_when_the_theme_removes_padding() {
    for (padding_x, right, inset) in [
        (Some(0.), 0., 18.),
        (Some(6.), 5., 18.),
        (Some(6.), 16., 22.),
        (None, 0., 20.),
    ] {
        let mut h = Host::new(true);
        let mut theme = Theme::default();
        theme.layout.m.padding_x = padding_x;
        theme.layout.m.header_height = Some(0.);
        h.input(Input::Theme(Some(theme.into())));
        let mut a = pages(&["seek", "info"]);
        let pager = a.views.expanded.bottom.as_mut().unwrap();
        pager.common.padding.right = right;
        h.upsert(a);
        h.input(Input::OpenActivity(id("music"), false));
        h.ticks(180);

        let card = h.blob(&CARD).contour.rect();
        let (mut mark, mut slider) = (None, None);
        h.stage.draw_commands(|c| match c.paint {
            Paint::PageIndicator { .. } => mark = Some(c.rect),
            Paint::Slider(_) if c.interactive => slider = Some(c.rect),
            _ => {}
        });
        let (mark, slider) = (mark.unwrap(), slider.unwrap());
        near(slider.x - card.x, padding_x.unwrap_or(20.));
        near(card.right() - slider.right(), inset);
        near(card.right() - mark.midpoint().x, 9.);
        assert!(slider.right() < mark.x);
        let hit = h.stage.hit_test(slider.midpoint()).unwrap();
        assert!(hit.slider.is_some());
        h.click(mark.midpoint());
        assert!(h.stage.drain_events().next().is_none());
    }
}

#[test]
fn header_page_marks_reserve_the_right_edge_of_both_rows_only_for_multiple_pages() {
    let mut h = Host::new(true);
    let mut theme = Theme::default();
    theme.layout.m.padding_x = Some(0.);
    h.input(Input::Theme(Some(theme.into())));
    for (order, inset) in [(&["info", "second"][..], 18.), (&["info"][..], 0.)] {
        let mut a = pages(order);
        let v = &mut a.views.expanded;
        v.center = v.bottom.take();
        v.trailing = Some(View::slider(0.5, None));
        v.bottom = Some(View::slider(0.5, None));
        h.upsert(a);
        h.input(Input::OpenActivity(id("music"), false));
        h.ticks(180);
        let right = h.blob(&CARD).contour.rect().right();
        let mut tracks = 0;
        h.stage.draw_commands(|c| {
            if matches!(c.paint, Paint::Slider(_)) && c.interactive {
                near(right - c.rect.right(), inset);
                tracks += 1;
            }
        });
        assert_eq!(tracks, 2);
    }
}

#[test]
fn standalone_indicator_follows_publication_without_consuming_page_gestures() {
    let mut h = Host::new(false);
    let publish = |index| {
        let mut a = snapshot("music", 1);
        a.views.expanded.trailing = Some(View::page_indicator(index, 3).key("indicator"));
        a
    };
    h.upsert(publish(0));
    h.ticks(180);
    h.click(h.center(Anchor::Dock));
    h.ticks(180);
    let point = h.blob(&BlobId::Expanded(Anchor::Dock)).contour.center;
    h.input(Input::Wheel { point, delta: -120 });
    h.ticks(180);
    assert_eq!(indicator(&h), Some(0.));
    h.upsert(publish(2));
    h.ticks(10);
    let middle = indicator(&h).unwrap();
    assert!(middle > 0. && middle < 1.);
    h.upsert(publish(1));
    assert_eq!(indicator(&h), Some(middle));
    h.ticks(180);
    assert_eq!(indicator(&h), Some(0.5));
    assert_eq!(h.ticks(144), 0);
}

#[test]
fn hidden_readings_are_ready_without_animating_and_arrows_still_adjust_a_slider() {
    let (mut h, _) = open(false, &["seek", "info"]);
    let mut updated = pages(&["seek", "info"]);
    updated.views.expanded.bottom = Some(
        View::pager(vec![
            View::slider(0.5, None).key("seek"),
            View::text("updated", TextStyle::Title).key("info"),
        ])
        .key("pages"),
    );
    h.upsert(updated);
    assert_eq!(h.ticks(144), 0);
    h.input(Input::BeginNavigation);
    h.input(Input::Key(NavigationKey::Down));
    assert!(
        matches!(h.stage.drain_events().next(),Some(StageEvent::SliderCommit { value, .. }) if value == 0.49)
    );
    h.input(Input::Key(NavigationKey::PageDown));
    h.ticks(180);
    assert_eq!(indicator(&h), Some(1.));
    let mut text = None;
    h.stage.draw_commands(|c| {
        if c.path.slot == Slot::Bottom
            && let Paint::Text(run) = c.paint
        {
            text = Some(run.text.content.as_ref());
        }
    });
    assert_eq!(text, Some("updated"));
}

#[test]
fn hidden_changes_only_present_if_they_move_visible_ink() {
    for reduced in [false, true] {
        let (mut h, _) = open(reduced, &["seek", "info"]);
        let update = |v, opacity| {
            let mut a = pages(&["seek", "info"]);
            a.views.expanded.bottom = Some(
                View::hstack(0., vec![View::progress(v, None)])
                    .frame(Some(120.), Some(20.))
                    .opacity(opacity),
            );
            a
        };
        h.upsert(update(0., 0.));
        h.ticks(180);
        let id = BlobId::Expanded(Anchor::Dock);
        let revision = h.blob(&id).content_revision;
        for i in 1..=12 {
            h.upsert(update(i as f32 / 12., 0.));
            assert_eq!(h.ticks(12), 0);
            assert_eq!(h.blob(&id).content_revision, revision);
        }
        h.upsert(update(1., 1.));
        assert!(h.ticks(180) > 0);
        let mut value = None;
        h.stage.draw_commands(|cmd| {
            if matches!(cmd.paint, Paint::Progress(_)) {
                value = cmd.progress;
            }
        });
        assert_eq!(value, Some(1.));

        // 隐藏项仍参与布局，宽度变化推动可见文字时必须提交新帧。
        let row = |width| {
            let mut a = snapshot("music", 1);
            a.views.expanded.bottom = Some(View::hstack(
                0.,
                vec![
                    View::symbol("Clock").frame(Some(width), None).opacity(0.),
                    View::text("next", TextStyle::Label),
                ],
            ));
            a
        };
        h.upsert(row(10.));
        h.ticks(180);
        h.upsert(row(60.));
        assert!(h.tick());
    }
}

#[test]
fn interrupted_turns_follow_elapsed_time_across_refresh_rates() {
    let run = |hz: u32| {
        let (mut h, _) = open(false, &["first", "second", "third"]);
        h.input(Input::BeginNavigation);
        let dt = Duration::from_secs_f64(1. / f64::from(hz));
        // 每 1/12 秒反向打断，同一时刻比较真实绘制的页码，不按帧号比较。
        let mut positions = Vec::new();
        for key in [
            NavigationKey::PageDown,
            NavigationKey::PageUp,
            NavigationKey::PageDown,
        ] {
            h.input(Input::Key(key));
            for _ in 0..hz / 12 {
                h.now += dt;
                assert!(h.stage.advance(dt.as_secs_f32(), h.now));
            }
            positions.push(indicator(&h).unwrap());
        }
        h.ticks(180);
        assert_eq!(indicator(&h), Some(0.5));
        assert_eq!(h.ticks(144), 0);
        positions
    };
    let baseline = run(60);
    for hz in [120, 144, 240] {
        for (a, b) in run(hz).iter().zip(&baseline) {
            assert!((a - b).abs() < 1e-5, "{hz} Hz: {a} vs {b}");
        }
    }
}

#[test]
fn a_new_page_tree_drops_pending_presses_and_fractional_wheel_input() {
    let (mut h, p) = open(false, &["first", "second"]);
    let up = Point::new(p.x, p.y - 32.);
    h.input(left_down(p));
    h.upsert(pages(&["second", "first", "third"]));
    assert!(!h.stage.pointer_captured());
    h.input(Input::Up(up));
    h.ticks(180);
    assert_eq!(indicator(&h), Some(0.5));
    h.input(left_down(p));
    h.input(Input::Reload("test".into()));
    assert!(!h.stage.pointer_captured());
    // 和 Lua 快照一样，让同名分页器携带新代次。
    let mut next = pages(&["new", "other"]);
    let island_core::view::ViewKind::Pager { generation, .. } =
        &mut next.views.expanded.bottom.as_mut().unwrap().kind
    else {
        unreachable!()
    };
    *generation = 1;
    h.upsert(next.clone());
    h.input(Input::Up(up));
    h.ticks(180);
    assert_eq!(indicator(&h), Some(0.));
    let half = Input::Wheel {
        point: p,
        delta: -60,
    };
    h.input(half.clone());
    h.input(Input::Reload("test".into()));
    h.upsert(next);
    h.input(half.clone());
    h.ticks(180);
    assert_eq!(indicator(&h), Some(0.));
    h.input(half);
    h.ticks(180);
    assert_eq!(indicator(&h), Some(1.));
}

#[test]
fn keyboard_stays_in_the_turning_slot_and_never_activates_invisible_ink() {
    for reduced in [false, true] {
        let (mut h, _) = open(reduced, &["first", "second", "info"]);
        let mut fixed = pages(&["first", "second", "info"]);
        fixed.views.expanded.trailing = Some(View::button(View::symbol("Next")).key("fixed"));
        h.upsert(fixed);
        h.ticks(180);
        h.input(Input::BeginNavigation);
        h.input(Input::Key(NavigationKey::Tab));
        for page in ["second", "info"] {
            h.input(Input::Key(NavigationKey::PageDown));
            h.input(Input::Key(NavigationKey::Enter));
            assert!(h.stage.drain_events().next().is_none());
            h.ticks(180);
            h.input(Input::Key(NavigationKey::Enter));
            let event = h.stage.drain_events().next();
            if page == "second" {
                assert!(
                    matches!(event, Some(StageEvent::Click {path,..}) if path.slot==Slot::Bottom && path.children.as_ref()==[1])
                );
            } else {
                assert!(event.is_none());
            }
        }
        for (page, key) in [
            ("single", NavigationKey::Enter),
            ("seek", NavigationKey::Right),
        ] {
            h.upsert(pages(&[page]));
            h.input(Input::Key(key));
            assert!(h.stage.drain_events().next().is_none());
            h.ticks(180);
            h.input(Input::Key(key));
            assert!(h.stage.drain_events().next().is_some());
        }
    }
}

#[test]
fn a_read_only_last_page_does_not_hand_keys_to_a_fixed_control_or_fading_replacement() {
    for reduced in [false, true] {
        for slider in [false, true] {
            let (mut h, _) = open(reduced, &["first", "second"]);
            let control = |key: &str| {
                if slider {
                    View::slider(0.25, None).key(key)
                } else {
                    View::button(View::symbol("Next")).key(key)
                }
            };
            let with_fixed = |order: &[&str]| {
                let mut a = pages(order);
                a.views.expanded.trailing = Some(control("fixed"));
                a
            };
            h.upsert(with_fixed(&["first", "second"]));
            h.ticks(180);
            h.input(Input::BeginNavigation);
            h.input(Input::Key(NavigationKey::Tab));
            h.upsert(with_fixed(&["info"]));
            h.input(Input::Key(NavigationKey::Enter));
            assert!(h.stage.drain_events().next().is_none());
            let key = if slider {
                NavigationKey::Up
            } else {
                NavigationKey::Space
            };
            h.input(Input::Key(key));
            assert!(h.stage.drain_events().next().is_none());
            for paged in [true, false] {
                let mut a = with_fixed(&[if slider { "seek" } else { "next" }]);
                if !paged {
                    a.views.expanded.bottom = Some(control("plain"));
                }
                h.upsert(a);
                h.input(Input::Key(key));
                h.ticks(if reduced { 1 } else { 8 });
                h.input(Input::Key(key));
                assert!(h.stage.drain_events().next().is_none());
                h.ticks(180);
                h.input(Input::Key(key));
                assert!(matches!(h.stage.drain_events().next(),
                    Some(StageEvent::Click {path,..} | StageEvent::SliderCommit {path,..})
                        if path.slot == Slot::Bottom));
            }
        }
    }
}

#[test]
fn drag_interrupts_a_distant_target_and_redraws_focus_even_at_rest() {
    for reduced in [false, true] {
        let (mut h, p) = open(reduced, &["first", "second", "third", "fourth"]);
        h.input(Input::BeginNavigation);
        for _ in 0..3 {
            h.input(Input::Key(NavigationKey::PageDown));
        }
        h.ticks(2);
        let down = Point::new(p.x, p.y + 32.);
        h.input(left_down(p));
        h.input(Input::Move(down));
        h.ticks(180);
        h.input(Input::Up(down));
        h.ticks(180);
        assert_eq!(indicator(&h), Some(0.));
        h.input(left_down(p));
        h.input(Input::Move(Point::new(p.x, p.y - 25.)));
        h.input(Input::Move(p));
        h.ticks(180);
        assert!(h.stage.focus_ring().is_none());
        h.input(Input::Up(p));
        assert!(h.tick());
        assert_eq!(
            h.stage.focus_ring().unwrap().contour.center,
            control(&h, "first")
        );
        h.ticks(180);
        assert_eq!(h.ticks(144), 0);
    }
}

#[test]
fn both_visible_pages_keep_their_pose_on_append_and_close() {
    let poses = |h: &Host| {
        let mut ink = Vec::new();
        h.stage.draw_commands(|c| {
            if c.path.slot == Slot::Bottom && matches!(c.paint, Paint::Button(_)) {
                ink.push((
                    c.path.children[0],
                    c.rect.midpoint().y,
                    c.opacity,
                    c.page_clip.is_some(),
                ));
            }
        });
        ink.sort_by_key(|p| p.0);
        ink
    };
    for reduced in [false, true] {
        let (mut h, p) = open(reduced, &["first", "second"]);
        h.input(Input::Wheel {
            point: p,
            delta: -120,
        });
        h.ticks(if reduced { 2 } else { 5 });
        let moving = poses(&h);
        assert_eq!(moving.len(), 2);
        h.upsert(pages(&["first", "second", "third"]));
        assert_eq!(poses(&h), moving);
        h.tick();
        assert!(poses(&h)[1].2 > moving[1].2);
        h.ticks(180);
        h.input(left_down(p));
        h.input(Input::Move(Point::new(p.x, p.y - 28.)));
        h.ticks(180);
        let held = poses(&h);
        assert_eq!(held.len(), 2);
        h.input(Input::OutsideDown);
        assert_eq!(poses(&h), held);
        h.ticks(180);
        assert!(poses(&h).is_empty());
    }
}
