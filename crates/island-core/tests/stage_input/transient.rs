use super::*;
use island_core::{
    activity::{
        ExpandedSize, Extent, TransientAnchor, TransientRoot, TransientSnapshot, TransientStart,
    },
    stage::NavigationKey,
    view::{Size, ViewKind},
};

fn transient(name: &str) -> Box<TransientSnapshot> {
    Box::new(TransientSnapshot::new(id(name), snapshot(name, 1).views))
}

fn panel(anchor: TransientAnchor) -> Box<TransientSnapshot> {
    let mut t = TransientSnapshot::new(id("panel"), ActivityViews::default());
    t.initial = TransientStart::Expanded(1);
    t.anchor = anchor;
    t.root = Some(Box::new(TransientRoot {
        view: View::button(View::text("继续", TextStyle::Title)).key("go"),
        width: Extent::Fraction(0.5),
        height: Extent::Dip(400.),
        min: Size::new(500., 100.),
        max: Size::new(840., 600.),
    }));
    Box::new(t)
}

fn settled_card(child: &mut Host) -> Rect {
    child.ticks(180);
    assert!(child.stage.is_settled());
    child.blob(&CARD).contour.rect()
}

#[test]
fn wide_transient_closes_smoothly_from_the_speed_limited_expansion() {
    for frames in [42, 10] {
        let (mut h, mut child) = (Host::new(false), Host::new(false));
        let t = panel(TransientAnchor::work_area(1., 0.));
        h.input(Input::Command(HostCommand::Transient(t)));
        assert!(sync(&mut h, &mut child, Point::default()));
        let step = Duration::from_millis(10);
        for _ in 0..frames {
            advance_by(&mut child, step);
        }
        let mut width = child.blob(&CARD).contour.rect().width;
        let shadow = child.blob(&CARD).shadows.key.sigma;
        child.input(Input::OutsideDown);
        near(child.blob(&CARD).shadows.key.sigma, shadow);
        for _ in 0..100 {
            if child.stage.frame().blobs.is_empty() {
                break;
            }
            let card = child.blob(&CARD);
            let next = card.contour.rect().width;
            assert!((next - width).abs() <= 40.01);
            assert_eq!(card.opacity, 1.);
            width = next;
            advance_by(&mut child, step);
        }
        assert!(width < 100.);
        assert!(child.stage.frame().blobs.is_empty());
    }
}

#[test]
fn direct_root_reflows_in_place_without_a_capsule_or_stealing_focus() {
    for reduced in [false, true] {
        let (mut h, mut child) = (Host::new(reduced), Host::new(reduced));
        let mut t = panel(TransientAnchor::work_area(1., 0.));
        t.notify_layout = true;
        h.input(Input::Command(HostCommand::Transient(t.clone())));
        let p = Point::new(800., 500.);
        assert!(sync(&mut h, &mut child, p));
        assert!(h.stage.drain_events().eq([
            StageEvent::TransientLayout(id("panel"), Size::new(1904., 984.)),
            StageEvent::TransientExpanded(id("panel")),
        ]));
        for _ in 0..180 {
            child.tick();
            assert!(child.stage.frame().blobs.iter().all(|b| b.id == CARD));
        }
        let work = viewport().work;
        let card = child.blob(&CARD).contour.rect();
        near(card.right(), work.right() - 8.);
        near(card.y, work.y + 8.);
        near(card.width, 840.);
        near(card.height, 400.);
        assert!(!child.stage.navigating() && child.stage.focus_ring().is_none());
        let mut small = viewport();
        small.work = Rect::new(80., 60., 392., 216.);
        child.input(Input::Viewport(small));
        assert!(sync(&mut h, &mut child, p));
        assert_eq!(settled_card(&mut child), Rect::new(88., 68., 376., 200.));
        assert!(h.stage.drain_events().eq([StageEvent::TransientLayout(
            id("panel"),
            Size::new(376., 200.)
        )]));
        t.root.as_mut().unwrap().height = Extent::Fit;
        let update = Input::Command(HostCommand::UpdateTransient(t));
        h.input(update.clone());
        assert!(sync(&mut h, &mut child, p));
        let card = settled_card(&mut child);
        near(card.height, 100.);
        child.click(card.midpoint());
        assert!(sync(&mut h, &mut child, p));
        assert!(
            matches!(h.stage.drain_events().collect::<Vec<_>>().as_slice(),
            [StageEvent::Click { path, owner, .. }] if path.slot == Slot::Root && *owner == Owner::Activity(id("panel")))
        );
        child.ticks(180);
        assert_eq!(child.ticks(144), 0);
        assert!(child.stage.next_deadline().is_none());
        h.input(Input::OutsideDown);
        h.input(update);
        assert!(!sync(&mut h, &mut child, p));
        assert!(
            h.stage
                .drain_events()
                .eq([StageEvent::TransientEnded(id("panel"))])
        );
    }
}

#[test]
fn work_area_pivot_pins_both_axes_through_reversal_and_limits_fill() {
    for reduced in [false, true] {
        let (mut h, mut child) = (Host::new(reduced), Host::new(reduced));
        let mut t = panel(TransientAnchor::WorkArea {
            align: Point::new(0.75, 0.25),
            pivot: Point::new(1., 0.),
        });
        t.notify_layout = true;
        let root = t.root.as_mut().unwrap();
        root.max = Size::new(f32::MAX, f32::MAX);
        root.min = Size::default();
        let p = Point::default();
        h.input(Input::Command(HostCommand::Transient(t.clone())));
        assert!(sync(&mut h, &mut child, p));
        assert!(h.stage.drain_events().eq([
            StageEvent::TransientLayout(id("panel"), Size::new(1428., 738.)),
            StageEvent::TransientExpanded(id("panel")),
        ]));
        // 从右上支点向左下长出，途中收窄、再打断铺满，始终保持同一支点。
        for (extent, ticks) in [
            (None, 18),
            (Some(Extent::Dip(80.)), 9),
            (Some(Extent::Fraction(1.)), 210),
        ] {
            if let Some(extent) = extent {
                let root = t.root.as_mut().unwrap();
                root.width = extent;
                root.height = extent;
                h.input(Input::Command(HostCommand::UpdateTransient(t.clone())));
                assert!(sync(&mut h, &mut child, p));
                assert!(h.stage.drain_events().next().is_none());
            }
            for _ in 0..ticks {
                child.tick();
                let card = child.blob(&CARD).contour.rect();
                near(card.right(), 1116.);
                near(card.y, 286.);
            }
        }
        assert_eq!(
            child.blob(&CARD).contour.rect(),
            Rect::new(-312., 286., 1428., 738.)
        );
        assert!(!child.tick());
    }
}

#[test]
fn work_area_pivot_keeps_fixed_slots_visible_near_the_edge() {
    for tier in [
        ExpandedSize::S,
        ExpandedSize::M,
        ExpandedSize::L,
        ExpandedSize::Xl,
    ] {
        let (mut h, mut child) = (Host::new(false), Host::new(false));
        let mut t = transient("panel");
        t.initial = TransientStart::Expanded(1);
        t.anchor = TransientAnchor::WorkArea {
            align: Point::new(0.98, 0.5),
            pivot: Point::new(0., 0.5),
        };
        t.views.expanded.size = tier;
        t.views.expanded.center = Some(View::button(View::symbol("Play")));
        t.views.expanded.bottom = Some(View::progress(0.5, None));
        h.input(Input::Command(HostCommand::Transient(t)));
        assert!(sync(&mut h, &mut child, Point::default()));
        let card = settled_card(&mut child);
        near(card.width, 38.08);
        near(card.right(), viewport().work.right() - 8.);
        let mut button = None;
        let mut bottom = false;
        child.stage.draw_commands(|cmd| {
            if matches!(cmd.paint, Paint::Button(_)) && cmd.interactive {
                button = Some(cmd.rect);
            }
            bottom |= cmd.path.slot == Slot::Bottom && cmd.rect.width > 0.;
        });
        let button = button.expect("极窄分栏仍能显示中央操作");
        assert!(button.width >= 34.);
        assert!(
            child
                .stage
                .hit_test(button.midpoint())
                .unwrap()
                .button
                .is_some()
        );
        assert_eq!(bottom, tier != ExpandedSize::S);
    }
}

#[test]
fn work_area_pivot_fits_both_sides_and_recomputes_on_scale_change() {
    let (mut h, mut child) = (Host::new(false), Host::new(false));
    let mut t = panel(TransientAnchor::WorkArea {
        align: Point::new(0.25, 0.75),
        pivot: Point::new(0.5, 1.),
    });
    t.notify_layout = true;
    let root = t.root.as_mut().unwrap();
    root.max = Size::new(f32::MAX, f32::MAX);
    root.width = Extent::Fraction(1.);
    root.height = Extent::Fraction(0.5);
    h.input(Input::Command(HostCommand::Transient(t)));
    let p = Point::default();
    assert!(sync(&mut h, &mut child, p));
    let card = settled_card(&mut child);
    assert_eq!(card, Rect::new(-312., 409., 952., 369.));
    h.stage.drain_events().for_each(drop);
    // 换算到非整数 DIP 后首帧即按新工作区的支点向上展开。
    let work = Rect::new(-640. / 1.5, 0., 1280. / 1.5, 1024. / 1.5);
    child.stage.move_to_monitor(
        Viewport {
            monitor: work,
            work,
        },
        child.now,
    );
    assert!(sync(&mut h, &mut child, p));
    let card = child.blob(&CARD).contour.rect();
    let available = Size::new((work.width - 16.) * 0.5, (work.height - 16.) * 0.75);
    near(card.x, work.x + 8.);
    near(card.width, available.width);
    near(card.bottom(), 8. + available.height);
    near(card.height, available.height * 0.5);
    assert!(
        h.stage
            .drain_events()
            .eq([StageEvent::TransientLayout(id("panel"), available)])
    );
}

#[test]
fn pointer_and_rect_reserve_a_gap_unless_neither_side_can_fit_a_capsule() {
    let work = Rect::new(0., 0., 952., 512.);
    for (top, bottom, y, height) in [
        (256, 256, 268., 236.),
        (232, 312, 8., 212.),
        (0, 512, 8., 496.),
    ] {
        let (mut h, mut child) = (Host::new(false), Host::new(false));
        child.input(Input::Viewport(Viewport {
            monitor: work,
            work,
        }));
        let anchor = if top == bottom {
            TransientAnchor::Pointer
        } else {
            TransientAnchor::ScreenRect {
                left: 476,
                top,
                right: 516,
                bottom,
            }
        };
        let origin = Rect::new(
            476.,
            top as f32,
            if top == bottom { 0. } else { 40. },
            (bottom - top) as f32,
        );
        let mut t = panel(anchor);
        t.notify_layout = true;
        t.root.as_mut().unwrap().height = Extent::Fraction(1.);
        h.input(Input::Command(HostCommand::Transient(t)));
        assert!(h.stage.sync_transient(&mut child.stage, origin, h.now));
        assert_eq!(
            h.stage.drain_events().next(),
            Some(StageEvent::TransientLayout(
                id("panel"),
                Size::new(936., height)
            ))
        );
        let card = settled_card(&mut child);
        near(card.y, y);
        near(card.height, height);
    }
}

#[test]
fn fill_is_stable_at_fractional_dpi_and_fixed_tiers_clear_the_anchor() {
    for dpi in [1.25, 1.5] {
        let (mut h, mut child) = (Host::new(true), Host::new(true));
        let mut v = viewport();
        v.work = Rect::new(-376. / dpi, 32. / dpi, 1920. / dpi, 1048. / dpi);
        child.input(Input::Viewport(v));
        let mut t = panel(TransientAnchor::work_area(1., 1.));
        let root = t.root.as_mut().unwrap();
        root.max = Size::new(f32::MAX, f32::MAX);
        root.width = Extent::Fraction(1.);
        root.height = Extent::Fraction(1.);
        h.input(Input::Command(HostCommand::Transient(t)));
        assert!(sync(&mut h, &mut child, Point::default()));
        let card = settled_card(&mut child);
        near(card.x, v.work.x + 8.);
        near(card.bottom(), v.work.bottom() - 8.);
    }
    use island_core::DockPosition::{LeftCenter, RightCenter, TopCenter};
    for (position, height) in [
        (TopCenter, 216.),
        (LeftCenter, 216.),
        (RightCenter, 216.),
        (TopCenter, 116.),
    ] {
        let (mut h, mut child) = (Host::new(false), Host::new(false));
        let mut v = viewport();
        v.work = Rect::new(0., 0., 392., height);
        h.input(Input::Viewport(v));
        child.input(Input::Viewport(v));
        h.input(Input::DockPosition(position));
        h.upsert(snapshot("source", 1));
        let mut t = transient("panel");
        t.initial = TransientStart::Expanded(1);
        t.anchor = TransientAnchor::Dock;
        t.views.expanded.size = ExpandedSize::Xl;
        h.input(Input::Command(HostCommand::Transient(t)));
        let r = h.stage.transient_source(&TransientAnchor::Dock).unwrap();
        assert!(h.stage.sync_transient(&mut child.stage, r, h.now));
        let card = settled_card(&mut child);
        assert!(
            card.x >= r.right() + 5.99 || card.y >= r.bottom() + 5.99 || card.right() <= r.x - 5.99
        );
        assert!(
            card.x >= 7.99
                && card.y >= 7.99
                && card.right() <= 384.01
                && card.bottom() <= height - 7.99
        );
    }
}

#[test]
fn padded_slider_fits_the_available_width_instead_of_only_its_padding() {
    let (mut h, mut child) = (Host::new(false), Host::new(false));
    let mut t = panel(TransientAnchor::Pointer);
    let root = t.root.as_mut().unwrap();
    root.view = View::slider(0.5, None).padding(island_core::view::Insets::all(20.));
    root.width = Extent::Fit;
    root.height = Extent::Fit;
    root.min = Size::default();
    h.input(Input::Command(HostCommand::Transient(t)));
    assert!(sync(&mut h, &mut child, Point::new(600., 400.)));
    child.ticks(180);
    let mut width = None;
    child.stage.draw_commands(|c| {
        if matches!(c.paint, Paint::Slider(_)) && c.interactive {
            width = Some(c.rect.width);
        }
    });
    assert_eq!(width, Some(800.));
}

#[test]
fn root_scroll_and_pager_keep_body_and_page_marks_interactive_in_their_own_areas() {
    let (mut h, mut child) = (Host::new(false), Host::new(false));
    let p = Point::new(400., 360.);
    let mut t = panel(TransientAnchor::WorkArea {
        align: Point::new(0.5, 0.25),
        pivot: Point::new(0.5, 0.),
    });
    let root = t.root.as_mut().unwrap();
    root.height = Extent::Fit;
    root.min = Size::default();
    root.view = View::new(ViewKind::ScrollText {
        content: "正文\n".repeat(100).into(),
        style: TextStyle::Label,
        color: None,
        generation: 1,
    })
    .key("doc");
    h.input(Input::Command(HostCommand::Transient(t.clone())));
    assert!(sync(&mut h, &mut child, p));
    let mut fading_in = false;
    for _ in 0..180 {
        child.tick();
        let contour = child.blob(&CARD).contour;
        child.stage.draw_commands(|c| {
            if matches!(c.paint, Paint::ScrollText(_)) && c.opacity > 0. {
                assert!(contour.sdf(Point::new(c.rect.x, c.rect.y)) <= 0.);
                fading_in |= c.opacity < 0.99 && contour.rect().height < 600.;
            }
        });
    }
    assert!(fading_in, "无内边距的正文也应在形变期间淡入");
    let card = child.blob(&CARD).contour.rect();
    near(card.height, 600.);
    child.input(Input::Wheel {
        point: card.midpoint(),
        delta: -120,
    });
    child.ticks(180);
    let mut scrolled = false;
    child.stage.draw_commands(|c| {
        if matches!(c.paint, Paint::ScrollText(_)) {
            near(c.rect.height, 560.);
            scrolled = c.scroll_y > 0.;
        }
    });
    assert!(scrolled);
    let mut pages = View::pager(vec![
        View::text("first", TextStyle::Label).key("first"),
        View::button(View::text("last", TextStyle::Label))
            .frame(Some(1000.), None)
            .key("last"),
    ]);
    let ViewKind::Pager {
        initial_page,
        notify,
        ..
    } = &mut pages.kind
    else {
        unreachable!()
    };
    *initial_page = 1;
    *notify = true;
    t.root.as_mut().unwrap().view = pages;
    h.input(Input::Command(HostCommand::UpdateTransient(t)));
    assert!(sync(&mut h, &mut child, p));
    child.ticks(180);
    let (mut mark, mut button) = (None, None);
    child.stage.draw_commands(|c| match c.paint {
        Paint::PageIndicator { .. } => mark = Some(c.rect),
        Paint::Button(_) if c.interactive => button = Some(c.rect),
        _ => {}
    });
    let mark = mark.unwrap();
    assert!(button.unwrap().right() < mark.x);
    child.click(mark.midpoint());
    assert!(child.stage.drain_events().next().is_none());
    let point = child.blob(&CARD).contour.center;
    child.input(Input::Wheel { point, delta: 120 });
    assert!(sync(&mut h, &mut child, p));
    child.tick();
    let mut clip = None;
    child.stage.draw_commands(|c| {
        if let Some(rect) = c.page_clip {
            clip = Some(rect);
        }
    });
    near(clip.unwrap().midpoint().y, point.y);
    assert!(
        h.stage
            .drain_events()
            .any(|e| matches!(e, StageEvent::PageChanged(page)
        if page.index == 0 && page.path.slot == Slot::Root))
    );
}

fn manual(name: &str, priority: u8) -> ActivitySnapshot {
    ActivitySnapshot {
        channel: "manual".into(),
        ..snapshot(name, priority)
    }
}

#[test]
fn a_folded_source_keeps_its_own_seat_next_to_an_expanded_on_demand_activity() {
    let mut h = Host::new(false);
    let work = Rect::new(0., 0., 400., 700.);
    h.input(Input::Viewport(Viewport {
        work,
        monitor: work,
    }));
    h.input(Input::Configure("test".into(), manual_policy()));
    h.upsert(manual("other", 100));
    for i in 0..12 {
        h.upsert(snapshot(&format!("resident-{i}"), 50));
    }
    h.upsert(snapshot("source", 1));
    h.input(Input::OpenActivity(id("other"), true));
    h.ticks(180);
    let source = TransientAnchor::Activity(id("source"));
    assert_eq!(
        h.stage.transient_source(&source),
        h.stage.transient_source(&TransientAnchor::Dock)
    );
    let mut chip = transient("chip");
    chip.anchor = source.clone();
    h.input(Input::Command(HostCommand::Transient(chip)));
    h.ticks(180);
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Activity(id("other")))
    );
    assert_eq!(h.segment("source").kind, SegmentKind::Compact);
    let r = h.stage.transient_source(&source).unwrap();
    near(r.midpoint().x, h.segment_center("source").x);
    assert!(r.width < h.blob(&DOCK).contour.rect().width);
}

#[test]
fn activity_anchor_hands_off_only_when_ready_and_expires_with_its_source() {
    for detached in [false, true] {
        let (mut h, mut child) = (Host::new(false), Host::new(false));
        h.input(Input::Configure("test".into(), manual_policy()));
        let a = manual("source", 1);
        if detached {
            h.input(restore(a.id.clone(), Placement::clamped(0.7, 0.8)));
        }
        h.upsert(a);
        h.upsert(manual("other", 1));
        h.ticks(240);
        h.input(Input::OpenActivity(id("other"), true));
        let active = Owner::Activity(id("other"));
        for source in [id("gone"), ActivityId::new("foreign", "source")] {
            h.input(Input::Command(HostCommand::Transient(panel(
                TransientAnchor::Activity(source),
            ))));
            assert!(h.stage.transient().is_none());
            assert_eq!(
                h.stage.arbiter().decision().expanded(Anchor::Dock),
                Some(&active)
            );
        }
        let source = TransientAnchor::Activity(id("source"));
        let t = panel(source.clone());
        assert!(h.stage.allows_transient(&t, h.now));
        let origin = h.stage.transient_source(&source).unwrap();
        let mut failed = Host::new(false);
        let before = h.stage.arbiter().decision().dock.clone();
        let result =
            h.stage
                .try_publish_transient(&mut failed.stage, t.clone(), origin, h.now, |stage| {
                    assert!(stage.frame().blobs.iter().any(|b| b.id == CARD));
                    Err("first present failed")
                });
        assert!(result.is_err());
        assert_eq!(h.stage.arbiter().decision().dock, before);
        assert_eq!(
            h.stage.arbiter().decision().expanded(Anchor::Dock),
            Some(&active)
        );
        let mut chip = transient("compact");
        chip.anchor = source.clone();
        h.input(Input::Command(HostCommand::Transient(chip)));
        assert_eq!(h.stage.transient(), Some(&id("compact")));
        assert_eq!(
            h.stage.arbiter().decision().expanded(Anchor::Dock),
            Some(&active)
        );
        assert!(
            h.stage
                .try_publish_transient(&mut child.stage, t, origin, h.now, |_| Ok::<_, ()>(true))
                .unwrap()
        );
        let r = h.stage.transient_source(&source).unwrap();
        assert_eq!(matches!(h.anchor("source"), Anchor::Detached(_)), detached);
        assert!(h.stage.sync_transient(&mut child.stage, r, h.now));
        // 直达临时岛只接管来源所在的展开位。
        let decision = h.stage.arbiter().decision();
        assert_eq!(decision.expanded(h.anchor("source")), None);
        assert_eq!(decision.expanded(Anchor::Dock), detached.then_some(&active));
        let card = settled_card(&mut child);
        assert!(card.bottom() <= r.y - 5.99 || card.y >= r.bottom() + 5.99);
        for active in [true, false] {
            let mut a = manual("source", 1);
            a.active = active;
            h.upsert(a);
        }
        h.stage.expire(Duration::from_secs(10));
        assert!(h.stage.anchor_for(&id("source")).is_some());
        h.input(Input::Command(HostCommand::End(id("source"))));
        assert!(h.stage.transient().is_none());
    }
}

fn publish(h: &mut Host, name: &str) {
    let mut a = transient(name);
    a.views.compact_leading = Some(View::text("译", TextStyle::Label).key("label"));
    a.views.expanded.center = Some(View::text("译", TextStyle::Title).key("label"));
    a.views.expanded.size = ExpandedSize::Xl;
    h.input(Input::Command(HostCommand::Transient(a)));
}

pub(super) fn sync(h: &mut Host, child: &mut Host, point: Point) -> bool {
    h.now = h.now.max(child.now);
    child.now = h.now;
    h.stage
        .sync_transient(&mut child.stage, Rect::new(point.x, point.y, 0., 0.), h.now)
}

#[test]
fn compact_key_migrates_to_a_root_or_selects_the_mapped_page() {
    let point = Point::new(600., 400.);
    for paged in [false, true] {
        let (mut h, mut child) = (Host::new(false), Host::new(false));
        let mut t = panel(TransientAnchor::Pointer);
        t.initial = TransientStart::Compact;
        let icon = View::symbol("Clock").key("clock");
        t.views.compact_leading = Some(icon.clone());
        let button = View::button(View::symbol("Copy")).key("detail");
        t.root.as_mut().unwrap().view = if paged {
            // 分页内容不参与迁移，胶囊 Key 只负责选中目标页。
            let mut pages = View::pager(vec![View::text("first", TextStyle::Label), button]);
            let ViewKind::Pager { open_from, .. } = &mut pages.kind else {
                unreachable!()
            };
            std::sync::Arc::make_mut(open_from).insert("clock".into(), "detail".into());
            pages
        } else {
            View::hstack(12., vec![icon, button])
        };
        h.input(Input::Command(HostCommand::Transient(t)));
        assert!(sync(&mut h, &mut child, point));
        child.ticks(180);
        child.click(child.center(Anchor::Dock));
        assert!(sync(&mut h, &mut child, point));
        let key = NodeId::Stable(Identity::Key("clock".into()));
        for _ in 0..180 {
            child.tick();
            if !paged {
                let mut copies = 0;
                child
                    .stage
                    .draw_commands(|c| copies += usize::from(c.node == &key && c.opacity > 0.));
                assert_eq!(copies, 1);
            }
        }
        child.click(button::center(&child));
        assert!(sync(&mut h, &mut child, point));
        assert!(h.stage.drain_events().any(|e| matches!(e,
            StageEvent::Click { node: NodeId::Stable(Identity::Key(k)), path, .. }
            if k.0.as_ref() == "detail" && path.slot == Slot::Root)));
    }
}

#[test]
fn pins_the_capsule_and_expansion_on_the_same_side_without_moving_the_dock() {
    let work = viewport().work;
    for reduced in [false, true] {
        for point in [
            Point::new(work.x, work.y),
            Point::new(work.right(), work.bottom()),
            Point::new(850., 900.),
            Point::new(600., 400.),
        ] {
            let mut h = Host::new(reduced);
            h.upsert(snapshot("main", 0));
            h.ticks(180);
            let dock = h.center(Anchor::Dock);
            let mut child = Host::new(!reduced);
            publish(&mut h, "a");
            assert!(sync(&mut h, &mut child, point));
            assert!(child.stage.needs_escape() && !h.stage.needs_escape());
            assert_eq!(h.stage.presentation(&id("a")), None);
            child.ticks(180);
            let chip = child.blob(&DOCK).contour.rect();
            assert!((34. ..100.).contains(&chip.width));
            assert!(!chip.contains(point.x, point.y));
            assert_eq!(child.ticks(10), 0);
            child.click(chip.midpoint());
            assert!(sync(&mut h, &mut child, point));
            child.input(Input::Leave);
            let mut layers = 2;
            for _ in 0..180 {
                child.tick();
                let count = child.stage.frame().blobs.len();
                assert!(count <= layers, "淡出的胶囊不能再次成为绘制层");
                layers = count;
            }
            assert!(sync(&mut h, &mut child, point));
            assert!(
                h.stage
                    .drain_events()
                    .eq([StageEvent::TransientExpanded(id("a"))])
            );
            let card = child.blob(&CARD).contour.rect();
            near(card.height, 260.);
            if point.y < chip.y {
                near(chip.y, card.y);
            } else {
                near(chip.bottom(), card.bottom());
            }
            for rect in [chip, card] {
                assert!(rect.x >= work.x + 8. && rect.right() <= work.right() - 8.);
                assert!(rect.y >= work.y + 8. && rect.bottom() <= work.bottom() - 8.);
            }
            assert_eq!(h.center(Anchor::Dock), dock);
            assert_eq!(child.stage.next_deadline(), None);
            assert_eq!(child.ticks(10), 0);
            child.input(Input::Key(NavigationKey::Escape));
            assert!(!sync(&mut h, &mut child, point));
            assert!(
                h.stage
                    .drain_events()
                    .eq([StageEvent::TransientEnded(id("a"))])
            );
            child.ticks(180);
            assert!(child.stage.frame().blobs.is_empty());
            assert_eq!(child.ticks(10), 0);
        }
    }
}

#[test]
fn reduced_expansion_keeps_new_labels_and_actions_inside_the_moving_contour() {
    let work = viewport().work;
    let bottom = Point::new(work.right(), work.bottom());
    for (point, close_at) in [
        (work.midpoint(), 1),
        (Point::new(work.right(), work.y), 2),
        (bottom, 3),
        (Point::new(work.x, work.y), 6),
        (bottom, 32),
    ] {
        let (mut h, mut child) = (Host::new(true), Host::new(false));
        let mut a = transient("a");
        a.views.compact_leading = Some(View::text("译", TextStyle::Label).key("mark"));
        a.views.expanded.size = ExpandedSize::S;
        a.views.expanded.leading = Some(View::text("译", TextStyle::Title).key("mark"));
        a.views.expanded.trailing = Some(View::button(View::symbol("Copy")));
        h.input(Input::Command(HostCommand::Transient(a.clone())));
        assert!(sync(&mut h, &mut child, point));
        child.ticks(140);
        let chip = child.blob(&DOCK).contour.rect();
        child.click(chip.midpoint());
        assert!(sync(&mut h, &mut child, point));
        let mut shown = std::collections::HashMap::new();
        for frame in 1..=close_at {
            if frame == 3 && point == bottom {
                a.views.expanded.size = ExpandedSize::Xl;
                let update = HostCommand::UpdateTransient(a.clone());
                h.input(Input::Command(update));
                assert!(sync(&mut h, &mut child, point));
            }
            child.now += Duration::from_millis(16);
            child.stage.advance(0.016, child.now);
            let contour = child.blob(&CARD).contour;
            let card = contour.rect().outset(0.01);
            assert!(card.contains(chip.x, chip.y) && card.contains(chip.right(), chip.bottom()));
            child.stage.draw_commands(|c| {
                if *c.blob == CARD
                    && (matches!(c.paint, Paint::Text(_) | Paint::Symbol(_))
                        || c.interactive && matches!(c.paint, Paint::Button(_)))
                {
                    for x in [c.rect.x, c.rect.right()] {
                        for y in [c.rect.y, c.rect.bottom()] {
                            assert!(contour.sdf(Point::new(x, y)) <= 0.);
                        }
                    }
                    if frame == close_at {
                        assert!(frame != 32 || c.opacity > 0.99);
                        shown.insert(c.node.clone(), c.rect);
                    }
                }
            });
        }
        if close_at == 32 {
            assert_eq!(shown.len(), 4);
            assert_eq!(child.ticks(10), 0);
        }
        let rest = child.blob(&CARD).contour;
        child.input(if close_at == 1 {
            Input::Key(NavigationKey::Escape)
        } else {
            Input::OutsideDown
        });
        for _ in 0..120 {
            child.tick();
            for card in child.stage.frame().blobs.iter().filter(|b| b.id == CARD) {
                assert_eq!(card.contour, rest);
            }
            child.stage.draw_commands(|c| {
                if *c.blob == CARD && matches!(c.paint, Paint::Text(_) | Paint::Symbol(_)) {
                    assert_eq!(shown.get(c.node), Some(&c.rect));
                }
            });
        }
        assert!(child.stage.frame().blobs.is_empty());
        assert_eq!(child.ticks(10), 0);
    }
}

#[test]
fn a_short_first_view_grows_upwards_in_place_when_the_result_arrives() {
    // 自定义高度即使下方放得下 XL，也从空间更大的一侧展开，恢复档位时不翻面。
    for (below, height) in [(170., None), (320., Some(144.))] {
        let (mut h, mut child) = (Host::new(false), Host::new(false));
        let point = Point::new(720., viewport().work.bottom() - below);
        let mut a = transient("a");
        a.views.expanded.size = ExpandedSize::S;
        a.views.expanded.height = height;
        h.input(Input::Command(HostCommand::Transient(a.clone())));
        assert!(sync(&mut h, &mut child, point));
        child.ticks(180);
        let chip = child.blob(&DOCK).contour.rect();
        near(chip.bottom(), point.y - 12.);
        child.click(chip.midpoint());
        for tier in [ExpandedSize::S, ExpandedSize::Xl] {
            a.views.expanded.size = tier;
            a.views.expanded.height = None;
            h.input(Input::Command(HostCommand::UpdateTransient(a.clone())));
            assert!(sync(&mut h, &mut child, point));
            let card = settled_card(&mut child);
            near(card.bottom(), chip.bottom());
            near(card.height, tier.dimensions(viewport().monitor.width).1);
        }
        a.views.expanded.height = Some(900.);
        h.input(Input::Command(HostCommand::UpdateTransient(a)));
        assert!(sync(&mut h, &mut child, point));
        let card = settled_card(&mut child);
        near(card.bottom(), chip.bottom());
        near(card.y, viewport().work.y + 8.);
    }
}

#[test]
fn only_an_explicit_click_expands_and_latest_actions_are_routed_until_close() {
    let (mut h, mut child) = (Host::new(false), Host::new(false));
    let point = Point::new(300., 300.);
    publish(&mut h, "a");
    assert!(sync(&mut h, &mut child, point));
    child.ticks(180);
    let center = child.center(Anchor::Dock);
    child.input(left_down(center));
    child.input(Input::Move(point));
    child.input(Input::Up(center));
    assert!(!child.stage.capturing());
    assert!(sync(&mut h, &mut child, point));
    assert!(h.stage.drain_events().next().is_none());
    child.click(center);
    child.click(center);
    assert!(sync(&mut h, &mut child, point));
    assert!(
        h.stage
            .drain_events()
            .eq([StageEvent::TransientExpanded(id("a"))])
    );
    let mut a = transient("a");
    a.views.expanded.trailing = Some(View::button(View::symbol("Play")).key("action"));
    a.views.expanded.bottom = Some(
        View::new(island_core::view::ViewKind::Canvas(
            island_core::view::Canvas {
                width: 80.,
                height: 24.,
                ops: [island_core::view::CanvasOp::Rect {
                    rect: Rect::new(0., 0., 80., 24.),
                    corner: 0.,
                    color: island_core::view::Color::TEXT_PRIMARY.into(),
                }]
                .into(),
                scroll: None,
                instant: true,
                hover: true,
                generation: 1,
            },
        ))
        .key("chart"),
    );
    let update = Input::Command(HostCommand::UpdateTransient(a));
    h.input(update.clone());
    assert!(sync(&mut h, &mut child, point));
    child.ticks(180);
    let (mut button, mut chart) = (None, None);
    child.stage.draw_commands(|cmd| {
        if cmd.interactive && matches!(cmd.paint, Paint::Button(_)) {
            button = Some(cmd.rect.midpoint());
        }
        if matches!(cmd.paint, Paint::Canvas(_)) {
            chart = Some(cmd.rect);
        }
    });
    let chart = chart.unwrap();
    child.input(Input::Move(chart.midpoint()));
    child.tick();
    assert!(sync(&mut h, &mut child, point));
    assert!(matches!(
        h.stage.drain_events().collect::<Vec<_>>().as_slice(),
        [StageEvent::CanvasHover(h)]
            if h.owner == Owner::Activity(id("a")) && h.point.is_some()
    ));
    child.input(Input::Leave);
    child.tick();
    assert!(sync(&mut h, &mut child, point));
    assert!(matches!(
        h.stage.drain_events().collect::<Vec<_>>().as_slice(),
        [StageEvent::CanvasHover(h)]
            if h.owner == Owner::Activity(id("a")) && h.point.is_none()
    ));
    child.click(button.unwrap());
    assert!(sync(&mut h, &mut child, point));
    assert!(
        matches!(h.stage.drain_events().next(), Some(StageEvent::Click {owner: Owner::Activity(key), ..}) if key == id("a"))
    );
    h.input(Input::OutsideDown);
    h.input(update);
    assert!(!sync(&mut h, &mut child, point));
    assert!(h.stage.transient().is_none());
    assert!(
        h.stage
            .drain_events()
            .eq([StageEvent::TransientEnded(id("a"))])
    );
}

#[test]
fn replacement_revokes_the_pressed_capsule_and_immediate_dismiss_never_reveals_idle() {
    let mut h = Host::new(false);
    let p = Point::new(840., 500.);
    h.upsert(snapshot("main", 0));
    h.ticks(180);
    h.click(h.center(Anchor::Dock));
    let mut old = Host::new(false);
    publish(&mut h, "a");
    assert!(sync(&mut h, &mut old, p));
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Activity(id("main")))
    );
    old.ticks(90);
    let press = old.center(Anchor::Dock);
    old.input(left_down(press));
    publish(&mut h, "b");
    old.input(Input::Up(press));
    assert!(!sync(&mut h, &mut old, p));
    assert_eq!(h.stage.transient(), Some(&id("b")));
    let mut current = Host::new(false);
    assert!(sync(&mut h, &mut current, p));
    h.input(Input::Command(HostCommand::End(id("b"))));
    assert!(!sync(&mut h, &mut current, p));
    assert!(!current.stage.needs_escape());
    current.ticks(180);
    assert!(current.stage.frame().blobs.is_empty());
    assert_eq!(current.ticks(10), 0);
    assert!(
        h.stage
            .drain_events()
            .eq([StageEvent::TransientReplaced(id("a"))])
    );
}

#[test]
fn transient_queues_dock_banners_and_respects_channel_and_generation_changes() {
    let (mut h, mut child) = (Host::new(false), Host::new(false));
    let point = Point::new(800., 500.);
    publish(&mut h, "a");
    assert!(sync(&mut h, &mut child, point));
    child.ticks(90);
    child.click(child.center(Anchor::Dock));
    assert!(sync(&mut h, &mut child, point));
    h.input(alert("banner", "alert"));
    h.input(Input::OpenActivity(id("missing"), true));
    assert_eq!(h.stage.transient(), Some(&id("a")));
    assert!(!h.stage.arbiter().decision().any_expanded());
    h.input(Input::OutsideDown);
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("banner")))
    );
    publish(&mut h, "b");
    let mut policy = PluginPolicy::default();
    policy.channels.insert(
        "urgent".into(),
        ChannelPolicy::Alert {
            level: InterruptionLevel::Prominent,
            enabled: true,
        },
    );
    h.input(Input::Configure("test".into(), policy.clone()));
    h.input(alert("urgent", "urgent"));
    assert!(h.stage.transient().is_none());
    publish(&mut h, "blocked");
    h.input(Input::Command(HostCommand::Dismiss(id("urgent"))));
    publish(&mut h, "c");
    h.input(Input::Reload("test".into()));
    assert!(h.stage.transient().is_none());
    publish(&mut h, "d");
    h.input(Input::Unload("test".into()));
    assert!(h.stage.transient().is_none());
    publish(&mut h, "e");
    policy.overrides.insert(
        "default".into(),
        ChannelOverride {
            resident: Some(Residency::Off),
            ..Default::default()
        },
    );
    h.input(Input::Configure("test".into(), policy));
    publish(&mut h, "off");
    assert!(h.stage.transient().is_none());
    assert!(
        h.stage
            .drain_events()
            .filter_map(|e| match e {
                StageEvent::TransientEnded(key) => Some(key),
                _ => None,
            })
            .eq(["a", "b", "blocked", "e", "off"].map(id))
    );
}
