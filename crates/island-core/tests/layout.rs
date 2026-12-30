use island_core::{
    activity::{ActivityViews, ExpandedSize, ExpandedViews},
    layout::{
        CompactKind::{Segment, Single},
        Identity, Layout, Monospace, NodeId, Paint, Primitive, Slot, TextMeasurer, compact,
        expanded, minimal,
    },
    view::{
        Align, CanvasOp, Color, DecodedImage, Insets, Rect, Size, SymbolId, TextStyle, View,
        ViewKind, Width,
    },
};
use std::sync::Arc;

fn canvas(w: f32, h: f32) -> View {
    View::canvas(w, h, Vec::<CanvasOp>::new())
}

fn image(source_hash: u64, side: u32, corner: f32) -> View {
    let pixels = Arc::new(DecodedImage {
        natural: (side, side),
        width: side,
        height: side,
        source_hash,
        opaque: false,
        bgra: vec![0; (side * side * 4) as usize].into_boxed_slice(),
    });
    View::image(
        pixels,
        Some(Size::new(side as f32, side as f32)),
        Some(corner),
    )
}

fn slot(layout: &Layout, slot: Slot) -> &Primitive {
    layout
        .primitives
        .iter()
        .find(|p| p.path.slot == slot)
        .unwrap()
}

#[test]
fn disabled_button_overrides_styled_ink_and_loading_keeps_the_slot() {
    let mut label = View::text("正在同步", TextStyle::Label);
    let ViewKind::Text(t) = &mut label.kind else {
        unreachable!()
    };
    t.spans = Arc::from([island_core::view::TextSpan {
        range: 0..2,
        color: Some(Color::SEMANTIC_POSITIVE),
        highlight: true,
        progress: None,
    }]);
    let row = |disabled, loading| {
        let mut button = View::button(label.clone());
        let ViewKind::Button { options, .. } = &mut button.kind else {
            unreachable!()
        };
        options.disabled = disabled;
        options.loading = loading;
        let mut views = ActivityViews::default();
        views.expanded.bottom = Some(button);
        expanded(&views, ExpandedSize::M, 1920., &Monospace)
    };
    let enabled = row(false, false);
    let disabled = row(true, false);
    let busy = row(false, true);
    assert!(matches!(&enabled.primitives[1].paint, Paint::Text(r) if !r.text.spans.is_empty()));
    assert!(
        matches!(&disabled.primitives[1].paint, Paint::Text(r) if r.text.spans.is_empty() && r.text.color == Some(Color::TEXT_DISABLED))
    );
    assert!(matches!(busy.primitives[1].paint, Paint::Spinner(_)));
    for layout in [&disabled, &busy] {
        assert_eq!(layout.buttons().count(), 0);
        assert_eq!(layout.primitives[0].rect, enabled.primitives[0].rect);
    }
}

#[test]
fn nested_surfaces_include_padding_and_scope_rich_text_canvas_and_template_ink() {
    use island_core::{
        theme::palette::{Role, SurfaceId, Usage},
        view::{CanvasBrush, CanvasGradient, GradientKind, ImageFit, TextSpan},
    };

    let accent = Color::semantic(Role::Accent);
    let seed = Color {
        role: Role::Adaptive,
        usage: Usage::Series,
        ..Color::rgb(0x1267f0)
    };
    let fixed = Color {
        role: Role::Fixed,
        ..Color::rgb(0xf2cb10)
    };
    let mut text = View::text("12", TextStyle::Caption);
    let ViewKind::Text(t) = &mut text.kind else {
        unreachable!()
    };
    t.spans = [TextSpan {
        range: 0..1,
        color: Some(accent),
        highlight: true,
        progress: None,
    }]
    .into();
    t.fill_color = Some(fixed);
    let rect = Rect::new(0., 0., 12., 12.);
    let gradient = Arc::new(CanvasGradient {
        kind: GradientKind::Linear {
            from: (0., 0.),
            to: (12., 0.),
        },
        stops: Box::new([(0., accent), (1., seed)]),
    });
    let fill = CanvasOp::Rect {
        rect,
        corner: 0.,
        color: CanvasBrush::Gradient(gradient.clone()),
    };
    let clip = CanvasOp::Clip {
        rect,
        ops: [fill.clone()].into(),
    };
    let chart = View::canvas(12., 12., [clip, fill]);
    let original = image(8, 16, 3.);
    let mut mask = original.clone();
    mask.common.template = Some(accent);
    let mut badge = View::hstack(2., vec![text, chart, mask])
        .padding(Insets::xy(5., 2.))
        .key("badge");
    badge.common.surface = SurfaceId::Destructive;
    badge.common.tint = Some(fixed);
    let mut outer = View::zstack(Align::Start, vec![badge, original, View::symbol("Clock")]);
    outer.common.surface = SurfaceId::Neutral;
    outer.common.tint = Some(seed);
    let views = ActivityViews {
        compact_leading: Some(outer),
        ..Default::default()
    };
    let layout = compact(&views, 800., Single, None, &Monospace);
    let [base, badge, label, chart, mask, image, symbol] = layout.primitives.as_slice() else {
        panic!("每个局部底面只占一个图元");
    };
    assert_eq!(
        base.paint,
        Paint::Surface(Color::surface(SurfaceId::Neutral))
    );
    let surface = SurfaceId::Destructive;
    assert_eq!(badge.paint, Paint::Surface(Color::surface(surface)));
    assert_eq!(badge.id, NodeId::Stable(Identity::Key("badge".into())));
    assert_eq!(
        label.id,
        NodeId::Stable(Identity::Child("badge".into(), [0].into()))
    );
    assert_eq!((badge.rect.height, badge.radius), (20., 10.));
    assert_eq!(
        (
            label.rect.x - badge.rect.x,
            badge.rect.right() - mask.rect.right()
        ),
        (5., 5.)
    );
    let local = Color { surface, ..fixed };
    let Paint::Text(run) = &label.paint else {
        unreachable!()
    };
    assert_eq!(run.text.color, Some(Color::on_surface(surface)));
    assert_eq!(run.text.fill_color, Some(local));
    assert_eq!(run.text.spans[0].color, Some(local));
    let Paint::Canvas(canvas) = &chart.paint else {
        unreachable!()
    };
    let CanvasOp::Clip { ops, .. } = &canvas.ops[0] else {
        unreachable!()
    };
    let CanvasOp::Rect {
        color: CanvasBrush::Gradient(g),
        ..
    } = &ops[0]
    else {
        unreachable!()
    };
    assert_eq!(&*g.stops, &[(0., local), (1., Color { surface, ..seed })]);
    assert!(
        matches!(&canvas.ops[1], CanvasOp::Rect { color: CanvasBrush::Gradient(other), .. }
        if Arc::ptr_eq(g, other))
    );
    assert_eq!(gradient.stops[0].1, accent, "不能改写共享的原始画布");
    let Paint::Image(source, fit) = &image.paint else {
        unreachable!()
    };
    assert_eq!(mask.paint, Paint::Template(source.clone(), *fit, local));
    assert_ne!(
        mask.paint,
        Paint::Template(source.clone(), ImageFit::Contain, local)
    );
    assert_ne!(mask.paint, Paint::Template(source.clone(), *fit, seed));
    assert_eq!((mask.radius, image.radius), (3., 3.));
    assert_eq!(
        symbol.accent,
        Color {
            surface: SurfaceId::Neutral,
            ..seed
        }
    );
    assert!(
        matches!(&symbol.paint, Paint::Symbol(s) if s.color == Some(Color::on_surface(SurfaceId::Neutral)))
    );
    assert_eq!(layout.buttons().count(), 0);
}

#[test]
fn slider_preserves_progress_layout_and_leaves_parent_gestures_alone() {
    let bar = View::slider(0.5, None);
    let mut views = ActivityViews {
        compact_leading: Some(bar.clone()),
        expanded: ExpandedViews {
            bottom: Some(bar.clone()),
            ..Default::default()
        },
        ..Default::default()
    };
    let anchor = compact(&views, 1920., Single, None, &Monospace);
    assert!(matches!(
        slot(&anchor, Slot::CompactLeading).paint,
        Paint::Progress(_)
    ));
    let layout = |v: &ActivityViews| expanded(v, ExpandedSize::M, 1920., &Monospace);
    let interactive = layout(&views);
    let target = slot(&interactive, Slot::Bottom);
    assert!(matches!(target.paint, Paint::Slider(_)));
    views.expanded.bottom = Some(View::progress(0.5, None));
    assert_eq!(slot(&layout(&views), Slot::Bottom).rect, target.rect);
    views.expanded.bottom = Some(View::button(bar));
    let button = layout(&views);
    assert_eq!(button.buttons().count(), 1);
    assert!(
        button
            .primitives
            .iter()
            .any(|p| matches!(p.paint, Paint::Progress(_)))
    );
}

#[test]
fn compact_caps_slots_and_uses_the_single_or_shared_spacing_budget() {
    let views = ActivityViews {
        compact_leading: Some(canvas(240., 20.)),
        compact_trailing: Some(canvas(156., 20.)),
        ..ActivityViews::default()
    };
    for (budget, kind, expected_width, pad, gap, height) in [
        (1920., Single, 308., 12., 20., 34.),
        (
            1920.,
            Segment {
                first: true,
                last: false,
            },
            286.,
            8.,
            6.,
            26.,
        ),
        (168., Single, 168., 12., 20., 34.),
    ] {
        let l = compact(&views, budget, kind, None, &Monospace);
        assert_eq!(l.size, Size::new(expected_width, height));
        let left = slot(&l, Slot::CompactLeading).rect;
        let right = slot(&l, Slot::CompactTrailing).rect;
        assert!(left.width <= 132. && right.width <= 132.);
        assert_eq!((left.x, l.size.width - right.right()), (pad, pad));
        assert_eq!(right.x - left.right(), gap);
    }
    let empty = compact(&ActivityViews::default(), 320., Single, None, &Monospace);
    assert_eq!(empty.size, Size::new(216., 34.));
    let views = ActivityViews {
        compact_leading: Some(View::symbol("Play")),
        ..ActivityViews::default()
    };
    assert_eq!(
        compact(&views, 800., Single, None, &Monospace).size.width,
        168.
    );
}

#[test]
fn compact_fit_centers_only_the_sole_root_and_respects_both_width_limits() {
    let mut mark = canvas(4., 8.);
    mark.common.frame.width = Width::Fit;
    let mut views = ActivityViews {
        compact_trailing: Some(mark.clone()),
        ..Default::default()
    };
    let single = |v: &ActivityViews, limit| compact(v, limit, Single, None, &Monospace);
    let l = single(&views, 320.);
    assert_eq!(l.size, Size::new(34., 34.));
    assert_eq!(l.primitives[0].rect, Rect::new(15., 13., 4., 8.));

    views.expanded.leading = Some(mark.clone().key("move"));
    let destination = expanded(&views, ExpandedSize::S, 800., &Monospace);
    let anchor = |v: &ActivityViews| compact(v, 320., Single, Some(&destination), &Monospace);
    assert_eq!(anchor(&views).primitives[0].rect, l.primitives[0].rect);

    views.compact_leading = views.expanded.leading.clone();
    let l = single(&views, 320.);
    assert_eq!(l.size.width, 168.);
    assert_eq!(l.primitives[0].rect.x, 12.);
    assert_eq!(l.primitives[1].rect.x, 152.);
    // 双 Slot 迁走左侧后，右侧仍靠端盖，不能变成单 Slot 居中。
    assert_eq!(slot(&anchor(&views), Slot::CompactTrailing).rect.x, 18.);
    views.compact_trailing = None;
    views.compact_leading = Some(View::hstack(0., vec![mark]));
    let l = single(&views, 320.);
    assert_eq!((l.size.width, l.primitives[0].rect.x), (168., 12.));

    let mut wide = canvas(200., 16.);
    wide.common.frame.width = Width::Fit;
    views.compact_leading = Some(wide);
    for (limit, width) in [(320., 156.), (50., 50.)] {
        let l = single(&views, limit);
        assert_eq!(l.size.width, width);
        assert_eq!(l.primitives[0].rect, Rect::new(12., 9., width - 24., 16.));
    }
}

#[test]
fn minimal_and_compact_use_concentric_insets_for_edge_circles() {
    let views = ActivityViews {
        compact_leading: Some(View::hstack(
            6.,
            vec![View::ring(0.5, None), View::symbol("Play")],
        )),
        compact_trailing: Some(image(1, 22, 11.)),
        minimal: Some(View::ring(0.5, None)),
        ..ActivityViews::default()
    };
    let c = compact(&views, 800., Single, None, &Monospace);
    assert_eq!(c.primitives[0].rect, Rect::new(6., 6., 22., 22.));
    assert_eq!((c.primitives[0].radius, c.primitives[2].radius), (11., 11.));
    assert_eq!(c.size.width - c.primitives[2].rect.right(), 6.);
    let m = minimal(&views, None, &Monospace);
    for (first, last, left, right) in [
        (true, false, 2., 8.),
        (false, false, 8., 8.),
        (false, true, 8., 2.),
    ] {
        let segment = compact(&views, 320., Segment { first, last }, None, &Monospace);
        assert_eq!(segment.radius, 13.);
        assert_eq!(segment.primitives[0].rect, Rect::new(left, 2., 22., 22.));
        assert_eq!(
            segment.size.width - segment.primitives[2].rect.right(),
            right
        );
    }
    assert_eq!((m.size, m.radius), (Size::new(26., 26.), 13.));
    assert_eq!(m.primitives[0].rect, Rect::new(2., 2., 22., 22.));
    let views = ActivityViews {
        minimal: Some(View::symbol("Play")),
        ..ActivityViews::default()
    };
    let m = minimal(&views, None, &Monospace);
    assert_eq!(m.primitives[0].rect, Rect::new(5., 5., 16., 16.));
}

#[test]
fn compact_twenty_dip_cover_uses_the_specified_optical_inset() {
    let mut badge = View::symbol("Music");
    let ViewKind::Symbol(symbol) = &mut badge.kind else {
        unreachable!()
    };
    symbol.badge = Some(Color::ACCENT_DEFAULT);
    let views = ActivityViews {
        compact_leading: Some(badge),
        compact_trailing: Some(image(2, 20, 6.)),
        ..ActivityViews::default()
    };
    let l = compact(&views, 800., Single, None, &Monospace);
    for p in &l.primitives {
        assert_eq!((p.radius, p.rect.y), (6., 7.));
    }
    assert_eq!(slot(&l, Slot::CompactLeading).rect.x, 10.);
    assert_eq!(
        l.size.width - slot(&l, Slot::CompactTrailing).rect.right(),
        10.
    );
}

fn filled_slots() -> ActivityViews {
    ActivityViews {
        expanded: ExpandedViews {
            leading: Some(canvas(600., 600.)),
            center: Some(canvas(600., 600.)),
            trailing: Some(canvas(600., 600.)),
            bottom: Some(canvas(600., 600.)),
            ..ExpandedViews::default()
        },
        ..ActivityViews::default()
    }
}

#[test]
fn every_expanded_tier_reserves_the_four_slot_budgets() {
    for (tier, w, h, r, x, y, row, gap, bottom_h) in [
        (ExpandedSize::S, 380., 84., 36., 18., 16., 52., 0., 0.),
        (ExpandedSize::M, 380., 144., 38., 20., 18., 56., 12., 40.),
        (ExpandedSize::L, 380., 204., 38., 20., 18., 56., 14., 98.),
        (ExpandedSize::Xl, 480., 260., 40., 24., 20., 64., 16., 140.),
    ] {
        let mut views = filled_slots();
        let l = expanded(&views, tier, 1920., &Monospace);
        assert_eq!((l.size, l.radius), (Size::new(w, h), r));
        let lead = slot(&l, Slot::Leading).rect;
        let mid = slot(&l, Slot::Center).rect;
        let end = slot(&l, Slot::Trailing).rect;
        assert_eq!(lead, Rect::new(x, y, row, row));
        assert_eq!(end, Rect::new(w - x - 88., y, 88., row));
        assert_eq!((mid.x - lead.right(), end.x - mid.right()), (12., 12.));
        assert!(mid.width >= 120.);
        if bottom_h > 0. {
            assert_eq!(
                slot(&l, Slot::Bottom).rect,
                Rect::new(x, y + row + gap, w - 2. * x, bottom_h)
            );
        } else {
            assert!(!l.primitives.iter().any(|p| p.path.slot == Slot::Bottom));
        }
        for monitor in [0., 32., 128., 260., 360.] {
            let l = expanded(&views, tier, monitor, &Monospace);
            assert_eq!(l.size.width, (monitor - 32.).max(0.));
            assert!(l.primitives.iter().all(|p| p.rect.x >= 0.
                && p.rect.y >= 0.
                && p.rect.right() <= l.size.width
                && p.rect.bottom() <= h));
        }
        views.expanded.width = Some(560.);
        views.expanded.height = Some(320.);
        let l = expanded(&views, tier, 1920., &Monospace);
        assert_eq!((l.size, l.radius), (Size::new(560., 320.), r));
        if tier == ExpandedSize::S {
            assert_eq!(slot(&l, Slot::Leading).rect.midpoint().y, 160.);
            assert!(!l.primitives.iter().any(|p| p.path.slot == Slot::Bottom));
        } else {
            assert_eq!(slot(&l, Slot::Leading).rect, lead);
            assert_eq!(
                slot(&l, Slot::Bottom).rect,
                Rect::new(x, y + row + gap, 560. - 2. * x, bottom_h + 320. - h)
            );
        }

        views.expanded.width = Some(1.);
        views.expanded.height = Some(1.);
        let tiny = expanded(&views, tier, 1920., &Monospace);
        let height = if tier == ExpandedSize::S { 84. } else { 100. };
        assert_eq!((tiny.size, tiny.radius), (Size::new(36., height), 18.));
        assert!(tiny.primitives.iter().all(|p| p.rect.bottom() <= height));
    }
}

#[test]
fn expanded_header_borrows_height_without_changing_columns_or_outer_size() {
    for (tier, requested, row, y, height) in [
        (ExpandedSize::M, 30.5, 30.5, 60.5, 65.5),
        (ExpandedSize::L, 90., 90., 122., 64.),
        (ExpandedSize::Xl, f32::MAX, 184., 220., 20.),
    ] {
        let mut views = filled_slots();
        let default = expanded(&views, tier, 800., &Monospace);
        views.expanded.header_height = Some(requested);
        let custom = expanded(&views, tier, 800., &Monospace);
        assert_eq!(default.size, custom.size);
        for s in [Slot::Leading, Slot::Center, Slot::Trailing] {
            let mut expected = slot(&default, s).rect;
            expected.height = row;
            assert_eq!(slot(&custom, s).rect, expected);
        }
        let bottom = slot(&custom, Slot::Bottom).rect;
        assert_eq!((bottom.y, bottom.height), (y, height));

        views.expanded.header_height = Some(0.);
        let full = expanded(&views, tier, 800., &Monospace);
        assert_eq!(full.primitives.len(), 1);
        let inset = slot(&default, Slot::Center).rect.y;
        let body = slot(&full, Slot::Bottom).rect;
        assert_eq!(
            body,
            Rect::new(bottom.x, inset, bottom.width, full.size.height - 2. * inset)
        );
    }
}

#[test]
fn grid_groups_whole_items_in_the_bottom_slot_without_changing_paths() {
    use island_core::view::{Grid, MAX_GRID_ITEMS, MAX_PAGES};
    let queue = |count, adaptive| {
        let mut pager = View::pager(vec![canvas(600., 600.); count]);
        if adaptive {
            let ViewKind::Pager { grid, .. } = &mut pager.kind else {
                unreachable!()
            };
            *grid = Some(Grid {
                min_w: 100.,
                min_h: 56.,
                spacing: 8.,
            });
        }
        pager
    };
    let mut views = ActivityViews::default();
    views.expanded.header_height = Some(0.);
    views.expanded.height = Some(144.);
    views.expanded.bottom = Some(queue(9, true));
    let layout = |v: &ActivityViews, monitor| expanded(v, ExpandedSize::Xl, monitor, &Monospace);
    // 屏宽限制与档位留白合计 80 DIP，实际可用内框为 320/220 × 120。
    for (width, columns, groups) in [(320., 3, &[6, 3][..]), (220., 2, &[4, 4, 1][..])] {
        let l = layout(&views, width + 80.);
        assert_eq!(l.primitives.len(), 10);
        let cell = (width + 8.) / columns as f32 - 8.;
        for (i, p) in l.primitives[..9].iter().enumerate() {
            assert_eq!(p.path.children.as_ref(), [i]);
            assert_eq!(p.id, NodeId::Path(p.path.clone()));
            assert_eq!(p.page, Some((i / (2 * columns)) as u8));
            assert!((p.rect.width - cell).abs() < 0.001);
            assert!((p.rect.x - 24. - (i % columns) as f32 * (cell + 8.)).abs() < 0.001);
            assert_eq!(p.rect.height, 56.);
            assert_eq!(p.rect.y, 12. + (i / columns % 2) as f32 * 64.);
        }
        for (i, &n) in groups.iter().enumerate() {
            let items = l.primitives.iter().filter(|p| p.page == Some(i as u8));
            assert_eq!(items.count(), n);
        }
        assert!(matches!(l.primitives[9].paint,
            Paint::PageIndicator { count, .. } if usize::from(count) == groups.len()));
    }
    // 仅剩 14 DIP 时优先保留内容和翻页，不能让指示点挤掉全部项目。
    let tiny = layout(&views, 46.);
    assert_eq!(tiny.primitives.len(), 9);
    assert!(tiny.primitives.iter().all(|p| p.rect.width == 14.));
    assert_eq!(tiny.primitives[8].page, Some(4));
    views.expanded.bottom = Some(queue(1, true));
    let single = layout(&views, 400.);
    assert_eq!(single.primitives.len(), 1);
    assert_eq!(single.primitives[0].rect, Rect::new(24., 12., 320., 120.));
    views.expanded.bottom = Some(queue(9, false));
    let manual = layout(&views, 300.);
    assert_eq!(manual.primitives.len(), usize::from(MAX_PAGES) + 1);
    assert_eq!(manual.primitives[7].page, Some(7));
    for count in [0, MAX_GRID_ITEMS + 1] {
        views.expanded.bottom = Some(queue(count, true));
        assert!(!layout(&views, 400.).has_elements());
    }
    views.expanded.header_height = None;
    views.expanded.bottom = Some(queue(2, true));
    assert!(!expanded(&views, ExpandedSize::S, 400., &Monospace).has_elements());
    views.expanded.center = views.expanded.bottom.take();
    views.expanded.bottom = Some(View::hstack(0., vec![queue(2, true)]));
    assert!(!layout(&views, 400.).has_elements());
}

#[test]
fn multiline_text_wraps_at_its_final_center_slot_width() {
    let mut text = View::text("abcdefghijklmnopqrst", TextStyle::Subtitle);
    if let ViewKind::Text(t) = &mut text.kind {
        t.lines = 3;
    }
    let views = ActivityViews {
        compact_leading: Some(text.clone()),
        expanded: ExpandedViews {
            center: Some(text),
            trailing: Some(canvas(88., 20.)),
            ..ExpandedViews::default()
        },
        ..ActivityViews::default()
    };
    let l = expanded(&views, ExpandedSize::M, 1920., &Monospace);
    let mid = slot(&l, Slot::Center);
    // Twenty 13 DIP cells need two lines inside 340 - 56 - 24 - 88 = 172 DIP.
    assert_eq!(
        mid.rect.height,
        2. * TextStyle::Subtitle.metrics().line_height
    );
    let l = compact(&views, 800., Single, None, &Monospace);
    let Paint::Text(run) = &l.primitives[0].paint else {
        panic!("expected text")
    };
    assert_eq!(run.text.lines, 1);
}

#[test]
fn text_scroll_measures_the_whole_line_without_changing_the_viewport_or_splitting_digits() {
    use island_core::{
        clock::ProgressBinding,
        view::{ContentTransition, TextScroll},
    };

    let mut views = ActivityViews {
        compact_leading: Some(
            View::text_with(
                "12345678",
                TextStyle::Metric,
                None,
                Some(ContentTransition::Numeric),
            )
            .frame(Some(52.), None),
        ),
        ..Default::default()
    };
    let plain = compact(&views, 800., Single, None, &Monospace);
    let view = views.compact_leading.as_mut().unwrap();
    let ViewKind::Text(text) = &mut view.kind else {
        unreachable!()
    };
    text.scroll = Some(TextScroll::Progress(ProgressBinding::fixed(0.5)));
    let narrow = compact(&views, 800., Single, None, &Monospace);
    assert_eq!(narrow.size, plain.size);
    assert_eq!(narrow.primitives[0].rect, plain.primitives[0].rect);
    views.compact_leading.as_mut().unwrap().common.frame.width = Width::Fixed(120.);
    let wide = compact(&views, 800., Single, None, &Monospace);
    for (layout, viewport) in [(&narrow, 52.), (&wide, 120.)] {
        let p = slot(layout, Slot::CompactLeading);
        let Paint::Text(run) = &p.paint else {
            unreachable!()
        };
        assert_eq!(p.rect.width, viewport);
        assert_eq!(run.natural_width, 8. * TextStyle::Metric.metrics().size);
        assert!(run.cells.is_empty());
    }
}

#[test]
fn compressed_text_only_exposes_whole_lines_to_the_renderer() {
    use island_core::view::Truncate;
    // 200 个等宽字需要 8 行，L 的 bottom 只有 98 DIP，放得下 5 行副标题。
    let mut text = View::text(&"文件".repeat(100), TextStyle::Subtitle);
    let ViewKind::Text(t) = &mut text.kind else {
        unreachable!()
    };
    t.lines = 255;
    t.truncate = Truncate::Head;
    let views = ActivityViews {
        expanded: ExpandedViews {
            center: Some(text.clone().frame(None, Some(35.))),
            bottom: Some(text),
            ..Default::default()
        },
        ..Default::default()
    };
    let l = expanded(&views, ExpandedSize::L, 1920., &Monospace);
    for (s, lines) in [(Slot::Center, 1), (Slot::Bottom, 5)] {
        let Paint::Text(run) = &slot(&l, s).paint else {
            unreachable!()
        };
        assert_eq!(run.text.lines, lines);
        assert_eq!(run.text.truncate, Truncate::Tail);
    }
}

#[test]
fn stack_alignment_spacer_frame_padding_opacity_and_button_paths_compose() {
    let left = View::symbol("Play").key("first");
    let right = View::button(View::symbol("Next"))
        .key("action")
        .opacity(0.5);
    let views = ActivityViews {
        compact_leading: Some(
            View::hstack(6., vec![left, View::spacer(10.), right])
                .frame(Some(120.), Some(24.))
                .padding(Insets::all(2.))
                .opacity(0.8),
        ),
        expanded: ExpandedViews {
            bottom: Some(View::zstack(
                Align::End,
                vec![
                    canvas(100., 32.),
                    View::vstack(2., vec![canvas(10., 6.), canvas(10., 6.)]),
                ],
            )),
            ..ExpandedViews::default()
        },
        ..ActivityViews::default()
    };
    let l = compact(&views, 800., Single, None, &Monospace);
    let left = &l.primitives[0];
    let btn = l.buttons().next().unwrap();
    assert_eq!(left.rect, Rect::new(14., 9., 16., 16.));
    assert_eq!(btn.rect.right(), 130.);
    assert_eq!(btn.opacity, 0.4);
    assert_eq!(&*btn.path.children, &[2]);
    let child = &l.primitives[2];
    assert_eq!(child.parent_button.as_ref(), Some(&btn.id));
    assert_eq!(&*child.path.children, &[2, 0]);
    assert_eq!(child.opacity, 0.4);
    let l = expanded(&views, ExpandedSize::M, 800., &Monospace);
    let background = l.primitives[0].rect;
    let first = l.primitives[1].rect;
    let second = l.primitives[2].rect;
    assert_eq!(second.bottom(), background.bottom());
    assert_eq!(second.right(), background.right());
    assert_eq!(second.y - first.bottom(), 2.);
}

#[test]
fn compression_reserves_minima_then_shares_each_priority_band_without_reordering() {
    let label = |width, min| {
        let mut v = canvas(width, 12.);
        v.common.layout_priority = -1.;
        v.common.frame.min.width = min;
        v
    };
    let mut fixed = canvas(10., 12.);
    fixed.common.shrink = false;
    let row = View::hstack(
        4.,
        vec![label(90., 20.), label(40., 10.), canvas(30., 12.), fixed],
    );
    let views = ActivityViews {
        compact_leading: Some(row.clone()),
        minimal: Some(row),
        ..Default::default()
    };
    let row = compact(&views, 320., Single, None, &Monospace);
    let widths = |l: &Layout| {
        l.primitives
            .iter()
            .map(|p| p.rect.width)
            .collect::<Vec<_>>()
    };
    // 132 扣去间距和保留量后，两个低优先级项各拿回可压缩部分的一半。
    assert_eq!(widths(&row), [55., 25., 30., 10.]);
    let tiny = minimal(&views, None, &Monospace);
    assert_eq!(widths(&tiny), [11., 5.5, 5.5]);
    assert_eq!(tiny.primitives[2].rect.right(), 24.);
    assert_eq!(&*tiny.primitives[2].path.children, &[3]);
}

#[test]
fn nested_spacing_yields_before_protected_items_shrink() {
    let mut item = canvas(40., 10.);
    item.common.shrink = false;
    let inner = View::hstack(40., vec![item.clone(), item.clone()]);
    let views = ActivityViews {
        compact_leading: Some(View::hstack(0., vec![inner, item]).frame(Some(120.), None)),
        ..Default::default()
    };
    let l = compact(&views, 320., Single, None, &Monospace);
    assert_eq!(l.primitives.len(), 3);
    for (i, p) in l.primitives.iter().enumerate() {
        assert_eq!(p.rect, Rect::new(12. + i as f32 * 40., 12., 40., 10.));
    }
}

#[test]
fn a_collapsed_multiline_label_does_not_squeeze_the_next_row() {
    let mut title = View::text("abcdefghij", TextStyle::Subtitle);
    if let ViewKind::Text(t) = &mut title.kind {
        t.lines = 3;
    }
    let mut pinned = canvas(340., 10.);
    pinned.common.layout_priority = 1.;
    let views = ActivityViews {
        expanded: ExpandedViews {
            bottom: Some(View::vstack(
                0.,
                vec![View::hstack(0., vec![title, pinned]), canvas(340., 30.)],
            )),
            ..Default::default()
        },
        ..Default::default()
    };
    let l = expanded(&views, ExpandedSize::M, 1280., &Monospace);
    assert_eq!(l.primitives.len(), 2);
    assert_eq!(l.primitives[0].rect, Rect::new(20., 86., 340., 10.));
    assert_eq!(l.primitives[1].rect, Rect::new(20., 96., 340., 30.));
}

#[test]
fn nested_flexible_limits_return_space_to_siblings_and_respect_slot_budgets() {
    let mut bar = View::progress(0.5, None);
    bar.common.frame.min.width = 20.;
    bar.common.frame.max.width = 60.;
    let column = View::vstack(0., vec![bar]).padding(Insets::xy(5., 0.));
    let mut capped = View::slider(0.5, None);
    capped.common.frame.max.width = 90.;
    let mut fill = canvas(200., 12.);
    fill.common.frame.width = Width::Fill;
    let views = ActivityViews {
        compact_trailing: Some(column.clone()),
        expanded: ExpandedViews {
            center: Some(canvas(500., 12.)),
            trailing: Some(column.clone()),
            bottom: Some(View::hstack(8., vec![column, capped, fill])),
            ..Default::default()
        },
        ..Default::default()
    };
    let row = expanded(&views, ExpandedSize::M, 1280., &Monospace);
    assert_eq!(slot(&row, Slot::Center).rect.width, 190.);
    assert_eq!(slot(&row, Slot::Trailing).rect.width, 60.);
    assert_eq!(row.primitives[2].rect, Rect::new(25., 103., 60., 6.));
    assert_eq!(row.primitives[3].rect.width, 90.);
    assert_eq!(row.primitives[4].rect, Rect::new(196., 100., 164., 12.));
    let narrow = expanded(&views, ExpandedSize::M, 108., &Monospace);
    let only = slot(&narrow, Slot::Bottom);
    assert_eq!(only.rect.width, 20.);
    let c = compact(
        &views,
        320.,
        Segment {
            first: false,
            last: false,
        },
        None,
        &Monospace,
    );
    assert_eq!(c.size.width, 86.);
}

#[test]
fn wrapping_uses_the_bounded_column_then_vertical_compression_uses_its_new_height() {
    let mut label = View::text("abcdefghij", TextStyle::Subtitle);
    if let ViewKind::Text(t) = &mut label.kind {
        t.lines = 3;
    }
    label.common.frame.max.height = 36.;
    let mut side = canvas(80., 6.);
    side.common.shrink = false;
    let mut row = View::hstack(8., vec![label, side]);
    row.common.frame.width = Width::Fill;
    row.common.frame.max.width = 140.;
    row.common.frame.min.height = 12.;
    let mut footer = canvas(12., 5.).frame(Some(80.), Some(30.));
    footer.common.layout_priority = 1.;
    footer.common.frame.max = Size::new(54., 18.);
    let views = ActivityViews {
        expanded: ExpandedViews {
            bottom: Some(View::vstack(2., vec![row, footer])),
            ..Default::default()
        },
        ..Default::default()
    };
    let l = expanded(&views, ExpandedSize::L, 1280., &Monospace);
    assert_eq!(l.primitives[0].rect.width, 52.);
    assert_eq!(l.primitives[0].rect.height, 36.);
    let m = expanded(&views, ExpandedSize::M, 1280., &Monospace);
    assert_eq!(m.primitives[0].rect, Rect::new(20., 86., 52., 20.));
    assert_eq!(m.primitives[2].rect, Rect::new(63., 108., 54., 18.));
}

#[test]
fn migration_prunes_only_the_first_source_identity_and_reflows_the_anchor() {
    let views = ActivityViews {
        compact_leading: Some(View::hstack(
            6.,
            vec![
                image(11, 20, 6.).key("cover"),
                image(11, 12, 6.).key("cover"),
                View::text("x", TextStyle::Label),
            ],
        )),
        compact_trailing: Some(View::hstack(
            6.,
            vec![
                View::text("a", TextStyle::Label).key("label"),
                View::symbol_with("Bell", None, Some(Color::TEXT_PRIMARY)),
            ],
        )),
        expanded: ExpandedViews {
            leading: Some(image(12, 56, 16.).key("cover")),
            center: Some(View::vstack(
                2.,
                vec![
                    View::text("a", TextStyle::Title).key("label"),
                    View::text("x", TextStyle::Label),
                ],
            )),
            trailing: Some(View::symbol_with("Bell", None, Some(Color::TEXT_SECONDARY))),
            ..ExpandedViews::default()
        },
        ..ActivityViews::default()
    };
    let destination = expanded(&views, ExpandedSize::M, 800., &Monospace);
    let anchor = compact(&views, 800., Single, Some(&destination), &Monospace);
    assert!(anchor.has_elements());
    assert!(anchor.size.width < 168.);
    assert_eq!(anchor.primitives.len(), 3);
    assert!(matches!(&anchor.primitives[0].id, NodeId::Path(_)));
    assert_eq!(&*anchor.primitives[0].path.children, &[1]);
    assert!(matches!(&anchor.primitives[1].paint, Paint::Text(t) if &*t.text.content == "x"));
    assert!(
        matches!(&anchor.primitives[2].paint, Paint::Symbol(s) if s.color == Some(Color::TEXT_PRIMARY))
    );
    assert_eq!(
        anchor.primitives[2].rect.x - anchor.primitives[1].rect.right(),
        20.
    );
    let only = ActivityViews {
        compact_leading: Some(image(11, 22, 11.).key("cover")),
        ..ActivityViews::default()
    };
    let empty = compact(&only, 800., Single, Some(&destination), &Monospace);
    let closed = compact(
        &only,
        320.,
        Segment {
            first: true,
            last: false,
        },
        Some(&destination),
        &Monospace,
    );
    assert_eq!(closed.size, Size::new(0., 26.));
    assert!(!closed.has_elements());
    assert_eq!(empty.size, Size::new(34., 34.));
    assert!(!empty.has_elements());
}

#[test]
fn missing_alert_slots_do_not_borrow_content_or_buttons_from_another_presentation() {
    let views = ActivityViews {
        expanded: ExpandedViews {
            leading: Some(View::button(View::symbol("Bell"))),
            center: Some(View::text("center", TextStyle::Title)),
            trailing: Some(View::text("trailing", TextStyle::Label)),
            ..ExpandedViews::default()
        },
        ..ActivityViews::default()
    };
    let peek = compact(&views, 800., Single, None, &Monospace);
    assert!(!peek.has_elements());
    let views = ActivityViews {
        compact_leading: Some(View::progress(0.5, None)),
        compact_trailing: Some(View::button(View::symbol("Next"))),
        ..ActivityViews::default()
    };
    for tier in [
        ExpandedSize::S,
        ExpandedSize::M,
        ExpandedSize::L,
        ExpandedSize::Xl,
    ] {
        assert!(!expanded(&views, tier, 800., &Monospace).has_elements());
    }
}

#[test]
fn a_spacer_left_after_migration_has_no_content_to_hold_an_anchor_open() {
    let views = ActivityViews {
        compact_leading: Some(View::spacer(0.)),
        compact_trailing: Some(View::symbol("Clock").key("clock")),
        expanded: ExpandedViews {
            leading: Some(View::symbol("Clock").key("clock")),
            ..ExpandedViews::default()
        },
        ..ActivityViews::default()
    };
    let destination = expanded(&views, ExpandedSize::S, 800., &Monospace);
    let anchor = compact(&views, 800., Single, Some(&destination), &Monospace);
    assert!(!anchor.has_elements());
    assert_eq!(anchor.size, Size::new(34., 34.));
}

#[test]
fn a_destination_clipped_to_zero_width_keeps_its_element_on_the_anchor() {
    let views = ActivityViews {
        compact_leading: Some(View::symbol("Timer").key("timer")),
        expanded: ExpandedViews {
            // 窄屏已为右栏保留操作空间，直接约束目标宽度以验证裁切后的迁移。
            trailing: Some(View::symbol("Timer").key("timer").frame(Some(0.), None)),
            ..ExpandedViews::default()
        },
        ..ActivityViews::default()
    };
    let destination = expanded(&views, ExpandedSize::M, 210., &Monospace);
    assert!(!destination.has_elements());
    let anchor = compact(&views, 210., Single, Some(&destination), &Monospace);
    assert!(
        matches!(&slot(&anchor, Slot::CompactLeading).paint, Paint::Symbol(s) if Some(s.id) == SymbolId::parse("Timer"))
    );
}

#[test]
fn only_matching_keys_migrate_and_duplicates_keep_original_paths() {
    let views = ActivityViews {
        compact_leading: Some(View::hstack(
            2.,
            vec![
                image(44, 20, 6.).key("old-cover"),
                View::text("lead", TextStyle::Label).key("shared"),
            ],
        )),
        compact_trailing: Some(View::hstack(
            2.,
            vec![
                View::symbol("Play").key("old-action"),
                View::text("tail", TextStyle::Label).key("shared"),
            ],
        )),
        expanded: ExpandedViews {
            leading: Some(image(44, 52, 14.)),
            center: Some(View::text("center", TextStyle::Title).key("shared")),
            trailing: Some(View::symbol("Play")),
            bottom: Some(View::text("bottom", TextStyle::Subtitle).key("shared")),
            ..ExpandedViews::default()
        },
        ..ActivityViews::default()
    };
    let dest = expanded(&views, ExpandedSize::M, 800., &Monospace);
    assert!(matches!(slot(&dest, Slot::Center).id, NodeId::Stable(_)));
    assert!(matches!(slot(&dest, Slot::Bottom).id, NodeId::Path(_)));
    let anchor = compact(&views, 800., Single, Some(&dest), &Monospace);
    assert_eq!(anchor.primitives.len(), 3);
    assert!(matches!(anchor.primitives[0].paint, Paint::Image(..)));
    assert!(matches!(anchor.primitives[1].paint, Paint::Symbol(_)));
    let last = &anchor.primitives[2];
    assert!(matches!(&last.paint, Paint::Text(t) if &*t.text.content == "tail"));
    assert!(matches!(last.id, NodeId::Path(_)));
    assert_eq!(
        (last.path.slot, last.path.children.as_ref()),
        (Slot::CompactTrailing, [1].as_slice())
    );
}

#[test]
fn nested_stacks_wrap_each_text_using_its_own_final_width() {
    let mut text = View::text("abcdefghijkl", TextStyle::Subtitle);
    if let ViewKind::Text(t) = &mut text.kind {
        t.lines = 3;
    }
    let inner = View::vstack(2., vec![text, canvas(40., 4.)]);
    let views = ActivityViews {
        expanded: ExpandedViews {
            center: Some(View::hstack(6., vec![inner, canvas(40., 4.)])),
            trailing: Some(canvas(88., 20.)),
            ..ExpandedViews::default()
        },
        ..ActivityViews::default()
    };
    let l = expanded(&views, ExpandedSize::M, 1920., &Monospace);
    let text = &l.primitives[0];
    assert!(text.rect.width < 156. && text.rect.width >= 78.);
    assert_eq!(text.rect.height, 36.);
    assert_eq!(l.primitives[1].rect.y, text.rect.bottom() + 2.);
}

#[test]
fn a_keyed_container_migrates_by_relative_path_but_identical_unkeyed_visuals_stay() {
    let icons = || View::hstack(2., vec![image(42, 20, 6.), View::symbol("Play")]);
    let views = ActivityViews {
        compact_leading: Some(View::hstack(2., vec![icons().key("group"), icons()])),
        minimal: Some(icons()),
        expanded: ExpandedViews {
            leading: Some(icons().key("group")),
            center: Some(image(42, 56, 16.)),
            trailing: Some(View::symbol("Play")),
            ..Default::default()
        },
        ..Default::default()
    };
    let source = compact(&views, 800., Single, None, &Monospace);
    let destination = expanded(&views, ExpandedSize::M, 800., &Monospace);
    let anchor = compact(&views, 800., Single, Some(&destination), &Monospace);
    let small = minimal(&views, Some(&destination), &Monospace);
    assert_eq!(anchor.primitives.len(), 2);
    assert_eq!(small.primitives.len(), 2);
    for i in 0..2 {
        let child = NodeId::Stable(Identity::Child("group".into(), [i].into()));
        assert_eq!(source.primitives[i].id, child);
        assert_eq!(destination.primitives[i].id, child);
        assert_eq!(anchor.primitives[i].id, source.primitives[i + 2].id);
        for p in [
            &anchor.primitives[i],
            &small.primitives[i],
            &destination.primitives[i + 2],
        ] {
            assert_eq!(p.id, NodeId::Path(p.path.clone()));
        }
    }
}

#[test]
fn a_nested_image_can_migrate_by_its_own_key_when_the_destination_container_is_clipped() {
    let views = ActivityViews {
        compact_leading: Some(View::hstack(2., vec![image(42, 20, 6.).key("cover")]).key("group")),
        expanded: ExpandedViews {
            center: Some(image(42, 32, 6.).key("cover")),
            trailing: Some(
                View::hstack(2., vec![View::symbol("Play")])
                    .key("group")
                    .frame(Some(0.), None),
            ),
            ..Default::default()
        },
        ..Default::default()
    };
    let destination = expanded(&views, ExpandedSize::M, 210., &Monospace);
    assert_eq!(destination.primitives.len(), 1);
    assert_eq!(destination.primitives[0].path.slot, Slot::Center);
    let anchor = compact(&views, 210., Single, Some(&destination), &Monospace);
    assert!(!anchor.has_elements());
}

#[test]
fn numeric_uses_advances_of_the_shaped_run_including_negative_tracking() {
    struct Kerned;
    impl TextMeasurer for Kerned {
        fn measure(&self, text: &str, style: TextStyle, width: f32, _: u8) -> Size {
            let metrics = style.metrics();
            let count = text.chars().count() as f32;
            let length = metrics.size * (count + (count - 1.).max(0.) * metrics.tracking);
            Size::new(length.min(width), metrics.line_height)
        }
        fn measure_cells(
            &self,
            text: &str,
            style: TextStyle,
            width: f32,
        ) -> Option<Vec<(f32, f32)>> {
            let metrics = style.metrics();
            let advance = (1. + metrics.tracking) * metrics.size;
            let n = text.chars().count();
            let measured = self.measure(text, style, f32::MAX, 1).width;
            (measured <= width).then(|| {
                (0..n)
                    .map(|i| {
                        let cell = if i + 1 == n { metrics.size } else { advance };
                        (i as f32 * advance, cell)
                    })
                    .collect()
            })
        }
    }
    let views = ActivityViews {
        expanded: ExpandedViews {
            center: Some(View::text_with(
                "123",
                TextStyle::Kpi,
                None,
                Some(island_core::view::ContentTransition::Numeric),
            )),
            ..Default::default()
        },
        ..Default::default()
    };
    let l = expanded(&views, ExpandedSize::M, 800., &Kerned);
    let p = slot(&l, Slot::Center);
    let Paint::Text(run) = &p.paint else {
        panic!("expected numeric text")
    };
    let advance = 24. * 0.98;
    assert_eq!(
        run.cells.as_ref(),
        [(0., advance), (advance, advance), (2. * advance, 24.)]
    );
    assert!((p.rect.width - (2. * advance + 24.)).abs() < 0.001);
    // Hosts implementing only measure() still support negative tracking.
    struct PrefixOnly;
    impl TextMeasurer for PrefixOnly {
        fn measure(&self, text: &str, style: TextStyle, width: f32, lines: u8) -> Size {
            Kerned.measure(text, style, width, lines)
        }
    }
    let l = expanded(&views, ExpandedSize::M, 800., &PrefixOnly);
    let p = slot(&l, Slot::Center);
    let Paint::Text(run) = &p.paint else {
        panic!("expected numeric text")
    };
    assert_eq!(run.cells.len(), 3);
    let (left, last_advance) = run.cells[2];
    assert!((left + last_advance - p.rect.width).abs() < 0.001);
}

#[test]
fn implicit_image_corners_follow_presentation_and_an_only_ring_has_two_optical_insets() {
    let source = Arc::new(DecodedImage {
        natural: (1, 1),
        width: 1,
        height: 1,
        source_hash: 1,
        opaque: true,
        bgra: vec![255; 4].into_boxed_slice(),
    });
    let views = ActivityViews {
        compact_leading: Some(View::ring(0.5, None)),
        minimal: Some(View::image(source.clone(), None, None)),
        expanded: ExpandedViews {
            leading: Some(View::image(source, None, None)),
            ..Default::default()
        },
        ..Default::default()
    };
    let m = minimal(&views, None, &Monospace);
    assert_eq!(m.primitives[0].rect, Rect::new(2., 2., 22., 22.));
    assert_eq!(m.primitives[0].radius, 11.);
    for (tier, corner) in [
        (ExpandedSize::S, 14.),
        (ExpandedSize::M, 16.),
        (ExpandedSize::L, 16.),
        (ExpandedSize::Xl, 20.),
    ] {
        let destination = expanded(&views, tier, 800., &Monospace);
        assert_eq!(destination.primitives[0].radius, corner);
        let anchor = compact(&views, 800., Single, Some(&destination), &Monospace);
        assert_eq!(anchor.size, Size::new(34., 34.));
        assert_eq!(anchor.primitives[0].rect, Rect::new(6., 6., 22., 22.));
    }
}
