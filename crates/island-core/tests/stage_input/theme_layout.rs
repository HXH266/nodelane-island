use super::*;
use island_core::{
    DockPosition, MinimalThreshold,
    activity::{ExpandedSize, TransientSnapshot},
    layout::{self, CompactKind, TextMeasurer},
    theme::{CapsuleMetrics, ExpandedMetrics, Theme},
    view::{Color, Size, Width},
};
use std::sync::Arc;

fn theme() -> Arc<Theme> {
    let mut theme = Theme::default();
    theme.layout.capsule = CapsuleMetrics {
        idle_width: 123.,
        idle_height: 29.,
        compact_min_width: 190.,
        compact_max_width: 600.,
        compact_height: 46.,
        compact_padding_x: Some(3.),
        compact_padding_y: 7.,
        compact_gap: 9.,
        slot_max_width: 200.,
        segment_inset: 5.,
        segment_gap: 11.,
        segment_padding_x: Some(4.),
        segment_padding_y: 2.,
        segment_slot_gap: 7.,
        minimal_width: 31.,
        minimal_height: 19.,
        minimal_padding_x: 3.,
        minimal_padding_y: 1.,
        vertical_padding_y: 4.,
        vertical_segment_max_height: 155.,
        attachment_gap: 10.,
        transient_gap: 17.,
        ..Default::default()
    };
    theme.layout.m = ExpandedMetrics {
        width: Some(510.),
        height: Some(170.),
        padding_x: Some(15.),
        padding_y: Some(9.),
        header_height: Some(44.),
        column_gap: Some(0.),
        row_gap: Some(3.),
        leading_width: Some(130.),
        trailing_max_width: Some(120.),
        ..Default::default()
    };
    Arc::new(theme)
}

struct Themed(Arc<Theme>);

impl TextMeasurer for Themed {
    fn theme(&self) -> Option<Arc<Theme>> {
        Some(self.0.clone())
    }

    fn measure(&self, text: &str, style: TextStyle, max_width: f32, lines: u8) -> Size {
        Monospace.measure(text, style, max_width, lines)
    }
}

fn transparent_secondary() -> Input {
    Input::Theme(Some(Arc::new(Theme {
        colors: Arc::new([(Color::TEXT_SECONDARY, Color::rgba(0))].into()),
        ..Default::default()
    })))
}

#[test]
fn minimal_requires_visible_glyphs_after_themed_span_overrides() {
    use island_core::{
        clock::ProgressBinding,
        view::{TextSpan, ViewKind},
    };

    let rich = |content, base, color, progress: Option<f32>| {
        let mut v = View::text(content, base);
        let ViewKind::Text(t) = &mut v.kind else {
            unreachable!()
        };
        t.spans = [TextSpan {
            range: 0..2,
            color: Some(color),
            highlight: false,
            progress: progress.map(ProgressBinding::fixed),
        }]
        .into();
        v
    };
    let hidden = Color::TEXT_SECONDARY;
    let symbol = View::symbol_with("Clock", None, Some(hidden));
    let mut badge = symbol.clone();
    let ViewKind::Symbol(s) = &mut badge.kind else {
        unreachable!()
    };
    s.badge = Some(Color::TEXT_PRIMARY);
    let label = TextStyle::Label;
    let subtitle = TextStyle::Subtitle;
    let mut h = Host::new(true);
    h.input(transparent_secondary());
    h.input(Input::MinimalThreshold(MinimalThreshold::fixed(5).unwrap()));
    h.upsert(snapshot("a", 2));
    for (view, visible) in [
        (View::text("B", subtitle), false),
        (View::text("B", label).opacity(0.), false),
        (symbol, false),
        (badge, true),
        (rich("🙂 ", label, hidden, None), false),
        (rich("🙂B", label, hidden, None), true),
        (rich("AB", subtitle, Color::TEXT_PRIMARY, None), true),
        (rich("AB", label, hidden, Some(0.)), false),
        (rich("AB", label, hidden, Some(1.)), true),
    ] {
        let mut b = snapshot("b", 1);
        b.views.minimal = Some(view);
        h.upsert(b);
        h.ticks(180);
        assert_eq!(h.segment("b").kind == SegmentKind::Minimal, visible);
    }
}

#[test]
fn vertical_fallback_maps_solids_but_keeps_gradient_stops() {
    use island_core::view::{CanvasBrush, CanvasGradient, CanvasOp, GradientKind};

    let rect = Rect::new(0., 0., 12., 12.);
    let canvas = |color| {
        let ops = [CanvasOp::Rect {
            rect,
            corner: 0.,
            color,
        }]
        .into();
        View::canvas(12., 12., [CanvasOp::Clip { rect, ops }])
    };
    let gradient = |end| {
        CanvasBrush::Gradient(Arc::new(CanvasGradient {
            kind: GradientKind::Linear {
                from: (0., 0.),
                to: (12., 12.),
            },
            stops: Box::new([(0., Color::rgba(0)), (1., end)]),
        }))
    };
    let mut h = Host::new(true);
    h.input(Input::DockPosition(DockPosition::LeftCenter));
    let mut a = snapshot("a", 1);
    a.views.minimal = Some(View::text("A", TextStyle::Subtitle));
    a.views.compact_vertical = Some(canvas(Color::TEXT_SECONDARY.into()));
    h.upsert(a.clone());
    h.ticks(180);
    assert_eq!(h.segment("a").kind, SegmentKind::Compact);
    h.input(transparent_secondary());
    h.ticks(180);
    let mut icon = false;
    h.stage.draw_commands(|c| {
        icon |= c.path.slot == Slot::Minimal && matches!(c.paint, Paint::Symbol(_));
    });
    assert!(icon);
    a.views.compact_vertical = Some(View::symbol_with(
        "Clock",
        None,
        Some(Color::TEXT_SECONDARY),
    ));
    h.upsert(a.clone());
    h.ticks(180);
    assert_eq!(h.segment("a").kind, SegmentKind::Minimal);
    for (end, kind) in [
        (Color::rgba(0), SegmentKind::Minimal),
        (Color::TEXT_SECONDARY, SegmentKind::Compact),
    ] {
        a.views.compact_vertical = Some(canvas(gradient(end)));
        h.upsert(a.clone());
        h.ticks(180);
        assert_eq!(h.segment("a").kind, kind);
    }
}

#[test]
fn zero_theme_header_keeps_the_only_s_row_and_allows_bottom_only_larger_tiers() {
    let mut t = Theme::default();
    let layout = &mut t.layout;
    for tier in [&mut layout.s, &mut layout.m, &mut layout.l, &mut layout.xl] {
        tier.header_height = Some(0.);
    }
    let text = Themed(t.into());
    let mut views = snapshot("notice", 1).views;
    views.expanded.size = ExpandedSize::S;
    views.expanded.trailing = Some(View::button(View::symbol("Dismiss")).key("dismiss"));
    let default = layout::expanded(&views, ExpandedSize::S, 900., &Monospace);
    assert_eq!(
        layout::expanded(&views, ExpandedSize::S, 900., &text),
        default
    );
    let button = default
        .primitives
        .iter()
        .find(|p| matches!(p.paint, Paint::Button(_)))
        .unwrap();
    for reduced in [false, true] {
        let mut h = Host::new(reduced);
        h.input(Input::Theme(Some(text.0.clone())));
        let alert = AlertSnapshot::new(id("notice"), views.clone());
        h.input(Input::Command(HostCommand::Alert(Box::new(alert))));
        h.ticks(180);
        let r = h.blob(&CARD).contour.rect();
        let p = button.rect.midpoint();
        h.click(Point::new(r.x + p.x, r.y + p.y));
        assert!(h.stage.drain_events().any(|e| matches!(e,
            StageEvent::Click { owner, node, path, .. }
                if owner == Owner::Alert(id("notice")) && node == button.id && path.slot == Slot::Trailing
        )));
    }

    views.expanded.bottom = Some(View::canvas(600., 600., []));
    for tier in [ExpandedSize::M, ExpandedSize::L, ExpandedSize::Xl] {
        views.expanded.size = tier;
        let card = layout::expanded(&views, tier, 900., &text);
        assert_eq!(card.primitives.len(), 1);
        assert_eq!(card.primitives[0].path.slot, Slot::Bottom);
    }
}

#[test]
fn themed_slot_budgets_preserve_explicit_sizes_fit_and_header_removal() {
    let text = Themed(theme());
    let fill = || Some(View::canvas(600., 600., []));
    let mut views = ActivityViews {
        compact_leading: fill(),
        compact_trailing: fill(),
        minimal: fill(),
        expanded: ExpandedViews {
            leading: fill(),
            center: fill(),
            trailing: fill(),
            bottom: fill(),
            ..Default::default()
        },
        ..Default::default()
    };
    let single = |v: &ActivityViews| layout::compact(v, 1000., CompactKind::Single, None, &text);
    let compact = single(&views);
    assert_eq!(compact.size, Size::new(415., 46.));
    assert_eq!(compact.primitives[0].rect, Rect::new(3., 7., 200., 32.));
    assert_eq!(compact.primitives[1].rect.x, 212.);
    let minimal = layout::minimal(&views, None, &text);
    assert_eq!(minimal.size, Size::new(31., 19.));
    assert_eq!(minimal.primitives[0].rect, Rect::new(3., 1., 25., 17.));

    let mut icon = View::symbol("Clock");
    icon.common.frame.width = Width::Fit;
    views.compact_leading = Some(icon);
    views.compact_trailing = None;
    assert_eq!(single(&views).size, Size::new(46., 46.));
    let card = layout::expanded(&views, ExpandedSize::M, 900., &text);
    assert_eq!(card.size, Size::new(510., 170.));
    let rect = |slot| {
        card.primitives
            .iter()
            .find(|p| p.path.slot == slot)
            .unwrap()
            .rect
    };
    assert_eq!(rect(Slot::Leading), Rect::new(15., 9., 130., 44.));
    assert_eq!(rect(Slot::Center), Rect::new(145., 9., 230., 44.));
    assert_eq!(rect(Slot::Trailing), Rect::new(375., 9., 120., 44.));
    assert_eq!(rect(Slot::Bottom), Rect::new(15., 56., 480., 105.));
    views.expanded.width = Some(560.);
    views.expanded.height = Some(210.);
    views.expanded.header_height = Some(0.);
    let explicit = layout::expanded(&views, ExpandedSize::M, 900., &text);
    assert_eq!(explicit.size, Size::new(560., 210.));
    assert_eq!(explicit.primitives.len(), 1);
    assert_eq!(explicit.primitives[0].rect, Rect::new(15., 9., 530., 192.));
    let narrow = layout::expanded(&views, ExpandedSize::M, 200., &text);
    assert_eq!(narrow.size.width, 168.);
}

#[test]
fn themed_preview_reserves_the_anchor_and_uses_the_active_tier() {
    use InterruptionLevel::{Banner, Peek, Prominent};
    use island_core::{
        activity::Presentation::{Compact, Expanded},
        prefs::PreviewResponse,
        stage::preview,
    };

    let mut style = theme();
    let layout = &mut Arc::make_mut(&mut style).layout;
    layout.m.height = Some(360.);
    layout.xl.width = Some(640.);
    layout.capsule.idle_height = 52.;
    layout.capsule.compact_height = 40.8;
    layout.capsule.attachment_gap = 16.;
    let mut sample = PreviewResponse {
        views: snapshot("a", 1).views,
        accent: None,
    };
    let card = |sample: &PreviewResponse, mode, level| {
        preview::settled_with_theme(sample, mode, level, Monospace, Some(style.clone()))
            .unwrap()
            .frame()
            .blobs
            .iter()
            .find(|b| b.id == CARD)
            .map(|b| {
                let rect = b.contour.rect();
                if level.is_none() {
                    // 分数 DIP 的净距不能因工作区差一个浮点末位而翻面、遮住锚点。
                    near(rect.y, 8. + 40.8 + 16.);
                }
                (rect.width, rect.height)
            })
    };
    assert_eq!(card(&sample, Expanded, None), Some((510., 360.)));
    assert_eq!(card(&sample, Expanded, Some(Peek)), None);
    assert_eq!(card(&sample, Compact, Some(Banner)), Some((510., 360.)));
    assert_eq!(card(&sample, Compact, Some(Prominent)), Some((640., 260.)));
    sample.views.expanded.width = Some(500.);
    assert_eq!(card(&sample, Expanded, None), Some((500., 360.)));
    sample.views.expanded.height = Some(311.1);
    assert_eq!(card(&sample, Expanded, None), Some((500., 311.1)));
    sample.views.expanded.width = Some(f32::MAX);
    sample.views.expanded.height = Some(f32::MAX);
    let (width, height) = card(&sample, Expanded, None).unwrap();
    assert_eq!(width, 3840.);
    near(height + 40.8 + 16., 2160. + 34. + 6.);
}

#[test]
fn theme_reflows_idle_segments_hit_gaps_and_vertical_fallback_on_each_axis() {
    let mut h = Host::new(true);
    h.input(Input::Theme(Some(theme())));
    h.ticks(180);
    let dock = |h: &Host| h.blob(&DOCK).contour.rect();
    assert_eq!((dock(&h).width, dock(&h).height), (123., 29.));
    h.input(Input::DockPosition(DockPosition::LeftCenter));
    h.ticks(180);
    assert_eq!((dock(&h).width, dock(&h).height), (29., 123.));
    h.input(Input::DockPosition(DockPosition::TopCenter));
    h.input(Input::MinimalThreshold(MinimalThreshold::fixed(5).unwrap()));
    let mut a = snapshot("a", 2);
    a.views.compact_leading = Some(View::symbol("Clock").frame(Some(80.), None));
    a.views.compact_trailing = Some(View::symbol("Clock").frame(Some(30.), None));
    a.views.compact_vertical = Some(View::symbol("Clock").frame(None, Some(200.)));
    h.upsert(a);
    h.upsert(snapshot("b", 1));
    h.ticks(180);
    let a = h.segment("a").rect;
    let b = h.segment("b").rect;
    assert_eq!((a.width, a.height), (125., 36.));
    assert_eq!((b.width, b.height), (31., 19.));
    near(b.x - a.right(), 11.);
    near(dock(&h).width, 177.);
    let gap = Point::new(a.right() + 5., a.midpoint().y);
    assert_eq!(h.stage.hit_test(gap).unwrap().owner, None);
    assert_eq!(
        h.stage.hit_test(b.midpoint()).unwrap().owner,
        Some(Owner::Activity(id("b")))
    );
    h.input(Input::DockPosition(DockPosition::RightCenter));
    h.ticks(180);
    let a = h.segment("a").rect;
    let b = h.segment("b").rect;
    assert_eq!((a.width, a.height), (36., 155.));
    assert_eq!((b.width, b.height), (31., 19.));
    near(b.y - a.bottom(), 11.);
    near(dock(&h).height, 195.);
    h.click(a.midpoint());
    h.ticks(180);
    let card = h.blob(&CARD).contour.rect();
    near(dock(&h).x - card.right(), 10.);
    assert_eq!((card.width, card.height), (510., 170.));
    h.input(Input::Theme(None));
    h.ticks(180);
    near(dock(&h).width, 34.);
    near(dock(&h).x - h.blob(&CARD).contour.rect().right(), 6.);
}

#[test]
fn parking_and_transient_reuse_themed_limits_when_the_theme_changes() {
    let mut h = Host::new(true);
    h.input(restore(id("park"), Placement::clamped(1., 0.5)));
    h.upsert(snapshot("park", 1));
    h.ticks(180);
    h.input(Input::Theme(Some(theme())));
    h.ticks(180);
    let parked = h.detached().next().unwrap().contour.rect();
    near(parked.width, 190.);
    near(parked.height, 46.);
    near(parked.right(), viewport().work.right() - 8.);

    let mut child = Host::new(true);
    let mut views = snapshot("popup", 1).views;
    views.compact_leading = Some(View::symbol("Clock").frame(Some(50.), None));
    let t = TransientSnapshot::new(id("popup"), views);
    let p = Point::new(600., 400.);
    h.input(Input::Command(HostCommand::Transient(Box::new(t))));
    assert!(transient::sync(&mut h, &mut child, p));
    child.ticks(180);
    let capsule = child.blob(&DOCK).contour.rect();
    assert_eq!((capsule.width, capsule.height), (68., 46.));
    near(capsule.y - p.y, 17.);
    child.click(capsule.midpoint());
    assert!(transient::sync(&mut h, &mut child, p));
    child.ticks(180);
    let card = child.blob(&CARD).contour.rect();
    near(card.y, capsule.y);
    assert_eq!((card.width, card.height), (510., 170.));
    h.input(Input::Theme(None));
    assert!(transient::sync(&mut h, &mut child, p));
    child.ticks(180);
    let card = child.blob(&CARD).contour.rect();
    near(card.y - p.y, 12.);
    assert_eq!((card.width, card.height), (380., 144.));
}

#[test]
fn detached_parking_checks_themed_minima_before_clipping_to_the_target_screen() {
    let a = viewport();
    for (width, height, side) in [(190., 46., false), (46., 65., true)] {
        let mut style = theme();
        Arc::make_mut(&mut style).layout.capsule.vertical_min_height = 65.;
        let mut b = small_monitor();
        b.work.width = width + 16.;
        b.work.height = height + 16.;
        let mut h = Host::new(true);
        h.stage.set_desktop(a, [(1, a), (2, b)], h.now);
        h.input(Input::Theme(Some(style)));
        h.upsert(snapshot("a", 1));
        h.ticks(180);
        let mut p = b.work.midpoint();
        if side {
            p.x = b.work.x;
        }
        h.input(left_down(h.center(Anchor::Dock)));
        h.input(Input::Up(p));
        h.ticks(180);
        let parked = h.detached().next().unwrap().contour.rect();
        assert_eq!(parked, b.work.outset(-8.));
        assert_eq!(h.take_placement().placement.monitor, Some(2));

        // 任一轴少 1 DIP 就应暂时归位，恢复工作区后仍能用原来的停放位置。
        for (dw, dh) in [(0., 1.), (1., 0.), (0., 0.)] {
            let mut next = b;
            next.work.width -= dw;
            next.work.height -= dh;
            h.stage.resize_desktop(a, [(1, a), (2, next)], h.now);
            h.ticks(180);
            assert_eq!(h.anchor("a") == Anchor::Dock, dw + dh > 0.);
        }
    }
}

#[test]
fn a_shorter_theme_can_park_a_fit_slot_on_a_screen_too_small_for_default_compact() {
    let (a, mut b) = (viewport(), small_monitor());
    b.work.width = 120.;
    b.work.height = 40.;
    let mut style = theme();
    Arc::make_mut(&mut style).layout.capsule.compact_height = 24.;
    let mut h = Host::new(true);
    h.stage.set_desktop(a, [(1, a), (2, b)], h.now);
    let mut activity = snapshot("a", 1);
    let mut icon = View::symbol("Clock");
    icon.common.frame.width = Width::Fit;
    activity.views.compact_leading = Some(icon);
    h.upsert(activity);
    h.ticks(180);
    h.input(left_down(h.center(Anchor::Dock)));
    h.input(Input::Up(b.work.midpoint()));
    h.ticks(180);
    assert_eq!(h.anchor("a"), Anchor::Dock);
    assert!(matches!(
        h.stage.drain_events().next(),
        Some(StageEvent::Placements(groups)) if groups.is_empty()
    ));

    h.input(Input::Theme(Some(style.clone())));
    h.ticks(180);
    h.input(left_down(h.center(Anchor::Dock)));
    h.input(Input::Up(b.work.midpoint()));
    h.ticks(180);
    assert_eq!(h.detached().next().unwrap().contour.rect().height, 24.);
    h.input(Input::Theme(None));
    h.ticks(180);
    assert_eq!(h.anchor("a"), Anchor::Dock);
    h.input(Input::Theme(Some(style)));
    h.ticks(180);
    assert_eq!(h.detached().next().unwrap().contour.rect().height, 24.);
}

#[test]
fn small_work_area_reserves_the_actual_anchor_axis_and_keeps_overflow_clickable() {
    let work = Rect::new(0., 0., 246., 170.);
    for position in [DockPosition::TopCenter, DockPosition::LeftCenter] {
        let mut h = Host::new(true);
        h.input(Input::Viewport(Viewport {
            monitor: work,
            work,
        }));
        h.input(Input::DockPosition(position));
        h.input(Input::Theme(Some(theme())));
        h.upsert(snapshot("a", 2));
        h.input(Input::OpenActivity(id("a"), false));
        h.ticks(180);
        let dock = h.blob(&DOCK).contour.rect();
        let card = h.blob(&CARD).contour.rect();
        if position == DockPosition::TopCenter {
            near(card.y - dock.bottom(), 10.);
            near(card.bottom(), work.bottom() - 8.);
            near(card.width, 214.);
        } else {
            near(card.x - dock.right(), 10.);
            near(card.right(), work.right() - 8.);
            near(card.height, 154.);
        }
        h.input(Input::OutsideDown);
        let mut extreme = theme();
        let c = &mut Arc::make_mut(&mut extreme).layout.capsule;
        c.segment_inset = 1000.;
        c.segment_gap = 1000.;
        h.input(Input::Theme(Some(extreme)));
        h.upsert(snapshot("b", 1));
        h.ticks(180);
        let dock = h.blob(&DOCK).contour.rect();
        assert!(dock.width <= work.width - 16. && dock.height <= work.height - 16.);
        let segments: Vec<_> = h.stage.segments(&DOCK).collect();
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[1].kind, SegmentKind::Overflow(1));
        for s in segments {
            assert!(s.rect.width > 0. && s.rect.height > 0.);
            let hit = h.stage.hit_test(s.rect.midpoint()).unwrap();
            assert_eq!(hit.owner.as_ref(), Some(s.owner));
        }
    }
}
