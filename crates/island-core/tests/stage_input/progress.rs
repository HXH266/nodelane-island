use super::*;
use island_core::view::{Canvas, CanvasOp, CanvasScroll, Color, Progress, ProgressBar, ViewKind};

fn bar(value: f32, buffer: f32, indeterminate: bool) -> View {
    View::new(ViewKind::ProgressBar(ProgressBar {
        progress: Progress {
            value,
            binding: None,
            color: None,
        },
        buffer: Some(buffer),
        segments: 4,
        track: Color::SURFACE_SUBTLE,
        indeterminate,
    }))
    .key("sync")
}

fn sample(h: &Host) -> (f32, Option<f32>) {
    let mut result = None;
    h.stage.draw_commands(|c| {
        if let Some(value) = c.progress {
            assert!(result.is_none(), "同一读数只能绘制一次");
            assert_eq!(c.thumb_radius, 0.);
            assert!(c.buffer.is_none_or(|b| (value..=1.).contains(&b)));
            result = Some((value, c.buffer));
        }
    });
    result.unwrap()
}

pub(super) fn scrolling(vertical: bool, ms: u16) -> View {
    View::new(ViewKind::Canvas(Canvas {
        width: 16.,
        height: 16.,
        ops: [CanvasOp::Rect {
            rect: Rect::new(2., 2., 6., 6.),
            corner: 0.,
            color: Color::TEXT_PRIMARY.into(),
        }]
        .into(),
        scroll: Some(CanvasScroll {
            vertical,
            period_ms: ms.try_into().unwrap(),
        }),
        instant: false,
        hover: false,
        generation: 0,
    }))
}

#[test]
fn inherited_accent_controls_gradient_and_spinner_visibility_without_stale_wakeups() {
    use island_core::{
        theme::{
            Theme,
            palette::{Pair, Palette, Role, Scheme},
        },
        view::{CanvasBrush, CanvasGradient, GradientKind},
    };
    let mut chart = scrolling(false, 1000);
    let ViewKind::Canvas(c) = &mut chart.kind else {
        unreachable!()
    };
    c.ops = [CanvasOp::Rect {
        rect: Rect::new(0., 0., 16., 16.),
        corner: 0.,
        color: CanvasBrush::Gradient(
            CanvasGradient {
                kind: GradientKind::Linear {
                    from: (0., 0.),
                    to: (16., 16.),
                },
                stops: Box::new([(0., Color::rgba(0)), (1., Color::semantic(Role::Accent))]),
            }
            .into(),
        ),
    }]
    .into();
    let mut h = Host::new(false);
    let mut a = snapshot("tint", 1);
    let visible = Color::rgb(0x3399ff);
    let clear = Color::rgba(0);
    for (accent, tint, foreground) in [
        (visible, Some(clear), clear),
        (visible, None, visible),
        (clear, None, clear),
        (clear, Some(visible), visible),
    ] {
        let mut row = View::hstack(2., vec![chart.clone(), View::spinner(Some(16.), None)]);
        row.common.tint = tint;
        a.accent = Some(accent);
        a.views.compact_leading = Some(row);
        h.upsert(a.clone());
        h.ticks(180);
        let mut layers = 0;
        h.stage.draw_commands(|cmd| {
            layers += 1;
            assert_eq!(cmd.accent, foreground);
            if matches!(cmd.paint, Paint::Canvas(_)) {
                assert_eq!(cmd.phase > 0., foreground == visible);
            }
        });
        assert_eq!(layers, 2);
        assert_eq!(h.ticks(30), if foreground == visible { 30 } else { 0 });
        assert_eq!(h.stage.next_deadline(), None);
    }
    // 与绘制端一样，按 series 识别旧版内置色；只换色板也要让可见性缓存失效。
    a.views.compact_leading = Some(View::spinner(None, Some(Color::ACCENT_DEFAULT)));
    h.upsert(a);
    for (fill, frames) in [(clear, 0), (visible, 30)] {
        let scheme = Scheme {
            accent: Some(Pair {
                fill,
                ..Default::default()
            }),
            ..Default::default()
        };
        let palette = Palette {
            dark: Some(scheme),
            ..Default::default()
        };
        let theme = Theme {
            palette: Some(palette.into()),
            ..Default::default()
        };
        h.input(Input::Theme(Some(theme.into())));
        h.ticks(180);
        assert_eq!(h.ticks(30), frames);
    }
}

#[test]
fn clipped_canvas_ink_only_drives_frames_inside_the_tile_and_clip() {
    let mut h = Host::new(false);
    let mut a = snapshot("chart", 1);
    for (x, visible) in [(9., false), (7., true), (16., false)] {
        let mut view = scrolling(false, 1000);
        let ViewKind::Canvas(c) = &mut view.kind else {
            unreachable!()
        };
        c.ops = [CanvasOp::Clip {
            rect: Rect::new(x, 0., 6., 10.),
            ops: vec![
                c.ops[0].clone(),
                CanvasOp::Line {
                    from: (17., 1.),
                    to: (20., 8.),
                    width: 1.,
                    color: Color::TEXT_PRIMARY.into(),
                },
            ]
            .into(),
        }]
        .into();
        a.views.compact_leading = Some(view);
        h.upsert(a.clone());
        h.ticks(240);
        assert_eq!(h.ticks(144), if visible { 144 } else { 0 });
    }
}

#[test]
fn scrolling_canvases_keep_independent_phases_only_while_visible() {
    use island_core::{activity::Presentation, prefs::PreviewResponse, stage::preview};
    let phases = |stage: &Stage<Monospace>| {
        let mut phases = [None; 2];
        stage.draw_commands(|cmd| {
            if let Paint::Canvas(c) = cmd.paint
                && let Some(scroll) = c.scroll
            {
                assert!(
                    phases[usize::from(scroll.vertical)]
                        .replace(cmd.phase)
                        .is_none()
                );
            }
        });
        phases.map(Option::unwrap)
    };
    let background = |h: &Host| {
        let mut phase = None;
        h.stage.draw_commands(|c| {
            if c.path.slot == Slot::Background {
                assert_eq!(c.rect, h.blob(c.blob).contour.rect());
                assert!(!c.interactive && !c.blocks_input && !c.migrating);
                assert!(h.stage.has_background(c.blob) && phase.replace(c.phase).is_none());
            }
        });
        phase
    };
    let mut a = snapshot("scene", 1);
    a.views.compact_leading = Some(View::symbol("Clock").key("x"));
    a.views.expanded.background = Some(scrolling(false, 23750).key("x"));
    a.views.expanded.bottom = Some(scrolling(true, 800).key("y"));
    let preview = preview::settled(
        &PreviewResponse {
            views: a.views.clone(),
            accent: None,
        },
        Presentation::Expanded,
        None,
        Monospace,
    )
    .unwrap();
    assert_eq!(phases(&preview), [0., 0.]);
    assert!(preview.is_settled());
    let mut h = Host::new(false);
    h.upsert(a.clone());
    h.ticks(180);
    assert_eq!(h.ticks(144), 0);
    h.click(h.center(Anchor::Dock));
    for _ in 0..180 {
        h.tick();
        background(&h);
    }
    let mut anchor = false;
    h.stage
        .draw_commands(|c| anchor |= c.path.slot == Slot::CompactLeading);
    assert!(anchor);
    let mut last = phases(&h.stage);
    let mut timings = Vec::with_capacity(864);
    for tick in 0..864 {
        if tick == 432 {
            a.views.expanded.center = Some(View::text("updated", TextStyle::Title));
            h.upsert(a.clone());
        }
        let start = Instant::now();
        assert!(h.tick());
        let now = phases(&h.stage);
        timings.push(start.elapsed());
        for (i, period) in [23.75, 0.8].into_iter().enumerate() {
            let delta = (now[i] - last[i]).rem_euclid(1.);
            assert!((delta - FRAME.as_secs_f32() / period).abs() < 1e-6);
        }
        last = now;
    }
    timings.sort_unstable();
    let p99 = timings[(timings.len() * 99).div_ceil(100) - 1];
    h.input(Input::Theme(Some(
        island_core::theme::Theme {
            colors: std::sync::Arc::new([(Color::TEXT_PRIMARY, Color::rgba(0))].into()),
            ..Default::default()
        }
        .into(),
    )));
    h.ticks(180);
    assert_eq!(h.ticks(144), 0);
    assert_eq!(phases(&h.stage), last);
    h.input(Input::Theme(None));
    h.input(Input::ReducedMotion(true));
    h.ticks(180);
    assert_eq!(phases(&h.stage), last);
    assert_eq!(h.ticks(144), 0);
    h.input(Input::ReducedMotion(false));
    for close in [Input::OutsideDown, Input::Hidden(true)] {
        assert_eq!(h.ticks(144), 144);
        let last = background(&h).unwrap();
        h.input(close);
        h.tick();
        assert_eq!(background(&h), Some(last));
        for _ in 0..180 {
            h.tick();
            assert!(background(&h).is_none_or(|p| p == last));
        }
        assert_eq!(h.ticks(144), 0);
        assert_eq!(h.stage.next_deadline(), None);
        if !h.stage.concealed() {
            assert!(!h.stage.has_background(&BlobId::Expanded(Anchor::Dock)));
            h.click(h.center(Anchor::Dock));
        }
    }
    eprintln!(
        "canvas 144 Hz: 6s=864 frames, advance+commands p99={p99:?}, reduced/hidden/closed 1s=0 frames"
    );
}

#[test]
fn a_covered_canvas_pauses_even_with_another_cycle_in_the_same_blob() {
    let phase = |h: &Host| {
        let mut value = None;
        h.stage.draw_commands(|cmd| {
            if matches!(cmd.paint, Paint::Canvas(c) if c.scroll.is_some()) {
                value = Some(cmd.phase);
            }
        });
        value.unwrap()
    };
    let mut h = Host::new(false);
    let mut a = snapshot("scene", 1);
    let mut cover = View::canvas(
        22.,
        22.,
        [CanvasOp::Rect {
            rect: Rect::new(0., 0., 22., 22.),
            corner: 0.,
            color: Color::TEXT_PRIMARY.into(),
        }],
    );
    a.views.compact_leading = Some(View::zstack(
        Align::Center,
        vec![scrolling(false, 1200), cover.clone()],
    ));
    a.views.compact_trailing = Some(View::spinner(None, None));
    h.upsert(a.clone());
    h.ticks(180);
    let paused = phase(&h);
    assert_eq!(h.ticks(144), 144);
    assert_eq!(phase(&h), paused);
    a.views.compact_trailing = None;
    h.upsert(a.clone());
    h.ticks(180);
    assert_eq!(h.ticks(144), 0);

    // 局部圆底足以盖住中间的画布；图层半透明或画布延伸到圆角外时仍要滚动。
    for (side, opacity, frames) in [(8., 1., 0), (8., 0.8, 144), (16., 1., 144)] {
        let mut badge = View::hstack(0., vec![View::symbol("Clock")])
            .frame(Some(22.), Some(22.))
            .opacity(opacity);
        badge.common.surface = island_core::theme::palette::SurfaceId::Neutral;
        let tile = scrolling(false, 1200).frame(Some(side), Some(side));
        a.views.compact_leading = Some(View::zstack(Align::Center, vec![tile, badge]));
        h.upsert(a.clone());
        h.ticks(180);
        assert_eq!(h.ticks(144), frames);
    }
    a.views.compact_leading = Some(View::symbol("Clock"));
    h.upsert(a.clone());
    h.ticks(180);
    h.click(h.center(Anchor::Dock));
    let mut ink = scrolling(true, 800);
    for (width, frames) in [(22., 0), (f32::MIN_POSITIVE, 144)] {
        if let ViewKind::Canvas(c) = &mut cover.kind {
            c.width = width;
        }
        a.views.expanded.background = Some(View::zstack(
            Align::Center,
            vec![ink.clone(), cover.clone()],
        ));
        h.upsert(a.clone());
        h.ticks(180);
        assert_eq!(h.ticks(144), frames);
    }
    // 同一轮廓上只有纹理与图层都完全不透明时，下一层才不会透出。
    for (alpha, opacity, template, frames) in [
        (255u8, 1., None, 0),
        (255, 0.9, None, 144),
        (240, 1., None, 144),
        (255, 1., Some(Color::TEXT_PRIMARY), 0),
        (255, 1., Some(Color::rgba(0)), 144),
        (240, 1., Some(Color::TEXT_PRIMARY), 144),
    ] {
        let pixels = island_core::view::DecodedImage {
            natural: (1, 1),
            width: 1,
            height: 1,
            source_hash: alpha.into(),
            opaque: alpha == 255,
            bgra: Box::new([0, 0, 0, alpha]),
        };
        let mut image = View::image(pixels.into(), None, None).opacity(opacity);
        image.common.template = template;
        a.views.expanded.background = Some(View::zstack(Align::Center, vec![ink.clone(), image]));
        h.upsert(a.clone());
        h.ticks(180);
        assert_eq!(h.ticks(144), frames);
    }
    if let ViewKind::Canvas(c) = &mut ink.kind {
        c.height = f32::MIN_POSITIVE;
    }
    a.views.expanded.background = Some(ink);
    h.upsert(a);
    h.ticks(180);
    assert_eq!(h.ticks(144), 0);
}

#[test]
fn a_held_page_drag_only_cycles_ink_inside_the_moving_page_mask() {
    let cover = View::canvas(
        64.,
        38.,
        [CanvasOp::Rect {
            rect: Rect::new(0., 0., 64., 38.),
            corner: 0.,
            color: Color::TEXT_PRIMARY.into(),
        }],
    )
    .key("cover");
    for ink in [
        View::spinner(Some(16.), None).key("spin"),
        bar(0., 0., true).frame(Some(32.), Some(6.)),
        scrolling(false, 1200).key("cloud"),
    ] {
        let mut h = Host::new(false);
        let mut a = snapshot("sync", 1);
        a.views.expanded.bottom = Some(View::pager(vec![ink, cover.clone()]).key("pages"));
        h.upsert(a);
        h.ticks(180);
        h.click(h.center(Anchor::Dock));
        h.ticks(180);
        let p = h.blob(&BlobId::Expanded(Anchor::Dock)).contour.center;
        h.input(left_down(p));
        // 相邻页的画布还没到位；本页完全滑出后休眠，拖回时立即恢复。
        for (dy, frames) in [(8., 144), (44., 0), (8., 144)] {
            h.input(Input::Move(Point::new(p.x, p.y - dy)));
            h.ticks(180);
            assert!(h.stage.capturing());
            assert_eq!(h.ticks(144), frames);
        }
    }
}

#[test]
fn buffered_progress_preserves_both_velocities_across_updates() {
    let mut h = Host::new(false);
    let mut a = snapshot("sync", 1);
    a.views.compact_leading = Some(View::progress(0.2, None).key("sync"));
    h.upsert(a.clone());
    h.ticks(180);
    a.views.compact_leading = Some(bar(0.6, 0.9, false));
    h.upsert(a.clone());
    assert_eq!(sample(&h), (0.2, Some(0.2)));
    h.ticks(6);
    let halfway = sample(&h);
    assert!(halfway.0 > 0.2 && halfway.1.unwrap() > halfway.0);
    a.views.compact_leading = Some(bar(0.1, 0., false));
    h.upsert(a);
    assert_eq!(sample(&h), halfway);
    h.tick();
    let next = sample(&h);
    assert!(next.0 > halfway.0 && next.1 > halfway.1);
    h.ticks(180);
    assert_eq!(sample(&h), (0.1, Some(0.1)));
    assert_eq!(h.ticks(144), 0);
}

#[test]
fn clock_progress_wakes_only_when_the_visible_buffer_can_move() {
    use island_core::{
        clock::Clock,
        theme::{Theme, controls::Surface},
    };
    let theme = |fill, buffer| {
        let mut theme = Theme::default();
        let style = &mut std::sync::Arc::make_mut(&mut theme.controls).progress;
        style.fill = Some(fill);
        style.buffer = buffer;
        Input::Theme(Some(theme.into()))
    };
    let clear = Surface::Color(Color::rgba(0));
    let green = Surface::Color(Color::rgb(0x00ff00));
    let mut h = Host::new(false);
    let binding = Clock::new(h.now, 0., 1.)
        .unwrap()
        .progress(0., 30000.)
        .unwrap();
    let mut a = snapshot("sync", 1);
    let mut view = bar(0., 0.2, false);
    let ViewKind::ProgressBar(b) = &mut view.kind else {
        unreachable!()
    };
    b.progress.binding = Some(binding);
    a.views.compact_leading = Some(view);
    h.input(theme(clear.clone(), Some(green)));
    h.upsert(a);
    h.ticks(180);
    assert_eq!(h.ticks(144), 0);
    assert_eq!(sample(&h).1, Some(0.2));
    let start = binding.deadline(f64::from(0.2_f32)).unwrap();
    assert_eq!(h.stage.next_deadline(), Some(start));
    let revision = h.blob(&DOCK).content_revision;
    h.now = start;
    h.stage.advance(0., h.now);
    assert_eq!(h.blob(&DOCK).content_revision, revision);
    h.now = h.stage.next_deadline().unwrap();
    assert!(h.stage.advance(0., h.now));
    assert_ne!(h.blob(&DOCK).content_revision, revision);
    let (value, buffer) = sample(&h);
    assert!(value > 0.2 && buffer == Some(value));

    let ViewKind::Canvas(mut visible) = scrolling(false, 1000).kind else {
        unreachable!()
    };
    visible.scroll = None;
    let mut hidden = visible.clone();
    hidden.ops = [].into();
    let hidden = Surface::Canvas(hidden);
    // 未指定缓冲样式时沿用透明前景；显式透明也不能留下定时唤醒。
    for buffer in [None, Some(clear.clone()), Some(hidden.clone())] {
        h.input(theme(clear.clone(), buffer));
        h.ticks(180);
        assert_eq!(h.ticks(144), 0);
        assert_eq!(h.stage.next_deadline(), None);
    }

    // 两层画布的可见性互不影响，换主题后按新画布重新判断。
    h.input(theme(hidden, Some(Surface::Canvas(visible))));
    h.ticks(180);
    assert!(h.stage.next_deadline().is_some());
    h.now = Duration::from_secs(30);
    assert!(h.stage.advance(0., h.now));
    assert_eq!(sample(&h), (1., Some(1.)));
    assert_eq!(h.ticks(144), 0);
    assert_eq!(h.stage.next_deadline(), None);
}

#[test]
fn interrupting_the_same_keys_indeterminate_fade_restores_the_reading_and_sleeps() {
    let mut h = Host::new(false);
    let mut a = snapshot("sync", 1);
    a.views.compact_leading = Some(bar(0.6, 0.8, false));
    h.upsert(a.clone());
    h.ticks(180);
    let mut busy = a.clone();
    busy.views.compact_leading = Some(bar(0., 1., true));
    h.upsert(busy);
    h.ticks(6);
    let mut layers = 0;
    h.stage.draw_commands(|c| {
        if let Paint::ProgressBar(b) = c.paint {
            layers += 1;
            assert!(c.opacity > 0. && c.opacity < 1.);
            if b.indeterminate {
                assert!(c.buffer.is_none());
            } else {
                assert_eq!((c.progress, c.buffer), (Some(0.6), Some(0.8)));
            }
        }
    });
    assert_eq!(layers, 2);
    h.upsert(a);
    h.ticks(180);
    assert_eq!(sample(&h), (0.6, Some(0.8)));
    assert_eq!(h.ticks(144), 0);
}

#[test]
fn indeterminate_progress_only_redraws_the_active_presentation() {
    let mut h = Host::new(false);
    let mut a = snapshot("sync", 1);
    a.views.expanded.bottom = Some(bar(0.8, 0.9, true));
    h.upsert(a);
    h.ticks(180);
    assert_eq!(h.ticks(144), 0);
    h.click(h.center(Anchor::Dock));
    h.ticks(180);
    let dock = BlobId::Anchor(Anchor::Dock);
    let expanded = BlobId::Expanded(Anchor::Dock);
    let revisions = (
        h.blob(&dock).content_revision,
        h.blob(&expanded).content_revision,
    );
    let before = sample(&h);
    assert_eq!(before.1, None);
    assert_eq!(h.ticks(144), 144);
    assert_ne!(sample(&h), before);
    assert_eq!(h.blob(&dock).content_revision, revisions.0);
    assert_ne!(h.blob(&expanded).content_revision, revisions.1);
    assert!(
        h.stage
            .frame()
            .clusters
            .iter()
            .all(|c| c.dirty && c.settled)
    );
    assert_eq!(h.stage.next_deadline(), None);

    h.input(Input::ReducedMotion(true));
    h.ticks(180);
    assert_eq!(sample(&h), (0.5, None));
    assert_eq!(h.ticks(144), 0);
    h.input(Input::ReducedMotion(false));
    h.ticks(180);
    assert_eq!(h.ticks(144), 144);
    h.input(Input::OutsideDown);
    h.ticks(180);
    assert_eq!(h.ticks(144), 0);
    assert_eq!(h.stage.next_deadline(), None);
}

#[test]
fn hidden_progress_pauses_without_catching_up_and_transparent_ink_sleeps() {
    let mut h = Host::new(false);
    let mut a = snapshot("sync", 1);
    a.views.compact_leading = Some(bar(0., 0., true));
    h.upsert(a.clone());
    h.ticks(180);
    let before = sample(&h);
    h.input(Input::Hidden(true));
    h.ticks(180);
    assert_eq!(h.ticks(144), 0);
    assert_eq!(h.stage.next_deadline(), None);
    h.input(Input::Hidden(false));
    h.tick();
    assert!((sample(&h).0 - before.0).abs() < 0.015);
    a.views.compact_leading = Some(bar(0., 0., true).opacity(0.));
    h.upsert(a);
    h.ticks(180);
    assert_eq!(h.ticks(144), 0);
}
