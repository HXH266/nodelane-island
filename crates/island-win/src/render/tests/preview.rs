use super::*;
use island_core::{
    activity::{ExpandedSize, ExpandedViews, InterruptionLevel::*, Presentation::*},
    prefs::PreviewResponse,
    view::{
        DecodedImage, Image, ImageFit, Progress, ProgressBar, Ring, RingView, Size, TextSpan,
        Truncate, ViewKind,
    },
};
use std::sync::Arc;

#[test]
fn preview_image_fit_and_avatar_masks_use_the_actual_slot_without_a_window() -> Result<()> {
    let _apartment = Apartment::init()?;
    let mut renderer = PreviewRenderer::new()?;
    let red = [0, 0, 255, 255];
    let blue = [255, 0, 0, 255];
    let black = [0, 0, 0, 255];
    let image = |fit, side, solid| {
        // 横图两侧蓝、中间红。居中裁剪后蓝边消失，完整显示时上下留黑。
        let row = if solid {
            blue.repeat(80)
        } else {
            [blue.repeat(20), red.repeat(40), blue.repeat(20)].concat()
        };
        View::new(ViewKind::Image(Image {
            source: Arc::new(DecodedImage {
                natural: (80, 40),
                width: 80,
                height: 40,
                source_hash: u64::from(solid),
                opaque: true,
                bgra: row.repeat(40).into_boxed_slice(),
            }),
            size: Some(Size::new(side, side)),
            corner: Some(0.),
            fit,
        }))
    };
    let response = PreviewResponse {
        views: ActivityViews {
            compact_leading: Some(View::new(ViewKind::AvatarGroup(Arc::from([
                image(ImageFit::Avatar, 22., false),
                image(ImageFit::Avatar, 22., true),
            ])))),
            compact_trailing: Some(View::hstack(
                0.,
                [ImageFit::Cover, ImageFit::Contain, ImageFit::Stretch]
                    .map(|fit| image(fit, 20., false))
                    .into(),
            )),
            ..Default::default()
        },
        accent: None,
    };
    for scale in [1., 2.] {
        let img = renderer.pixels(&response, Compact, None, scale, f32::MAX)?;
        let left = (img.width as i32 - (168. * scale) as i32) / 2;
        let top = (0..img.height as i32)
            .find(|&y| pixel(&img, img.width as i32 / 2, y)[3] == 255)
            .unwrap();
        let at = |x: f32, y: f32| pixel(&img, left + (x * scale) as i32, top + (y * scale) as i32);
        assert_eq!(at(8., 8.), black, "头像左上角应在圆外");
        assert_eq!(at(11., 17.), red);
        // 100% 时采样像素跨越圆弧的外轮廓，抗锯齿会混入少量后方红色。
        let seam = at(22.5, 17.);
        if scale == 1. {
            assert!(matches!(seam, [0, 0, 0..=20, 255]), "{seam:?}");
        } else {
            assert_eq!(seam, black, "覆盖在前一个头像上的纯黑边");
        }
        assert_eq!(at(25., 17.), blue);
        assert_eq!(at(99., 17.), red);
        assert_eq!(at(119., 17.), blue);
        assert_eq!(at(126., 9.), black);
        assert_eq!(at(139., 9.), blue);
    }
    Ok(())
}

#[test]
fn preview_contain_and_cover_follow_the_original_ratio_after_rounding() -> Result<()> {
    let _apartment = Apartment::init()?;
    let mut renderer = PreviewRenderer::new()?;
    // 512×384 经 WIC 预缩放到 3×2；用绿色定位图像，用中间的红色分量核对裁剪范围。
    let source = Arc::new(DecodedImage {
        natural: (512, 384),
        width: 3,
        height: 2,
        source_hash: 1,
        opaque: true,
        bgra: [0, 255, 0, 255, 0, 255, 255, 255, 0, 255, 0, 255]
            .repeat(2)
            .into(),
    });
    let image = |fit, side, width| {
        View::new(ViewKind::Image(Image {
            source: source.clone(),
            size: Some(Size::new(side, side)),
            corner: Some(0.),
            fit,
        }))
        .frame(Some(width), Some(24.))
    };
    let response = PreviewResponse {
        views: ActivityViews {
            compact_leading: Some(image(ImageFit::Contain, 1., 80.)),
            compact_trailing: Some(image(ImageFit::Cover, 0.8, 24.)),
            ..Default::default()
        },
        accent: None,
    };
    let img = renderer.pixels(&response, Compact, None, 2., f32::MAX)?;
    let mut rows = img
        .bgra
        .as_chunks::<4>()
        .0
        .chunks_exact(img.width as usize)
        .filter(|row| row.iter().any(|p| p[1] > 200));
    let (left, right) = rows.next().unwrap().split_at(img.width as usize / 2);
    let ink = |row: &[[u8; 4]]| {
        row.iter()
            .filter(|p| p[1] > 200)
            .map(|p| p[2])
            .collect::<Vec<_>>()
    };
    let (full, crop) = (ink(left), ink(right));
    assert_eq!(rows.count() + 1, 48);
    assert_eq!((full.len(), crop.len()), (64, 48));
    // 两框等高，右图应恰好是左图 64×48 的正中 48×48。
    for (a, b) in full[8..56].iter().zip(crop) {
        assert!(a.abs_diff(b) <= 1, "{a} vs {b}");
    }
    Ok(())
}

#[test]
fn spinner_preview_has_a_static_open_arc_in_accent_or_explicit_color() -> Result<()> {
    let _apartment = Apartment::init()?;
    let mut renderer = PreviewRenderer::new()?;
    let response = PreviewResponse {
        views: ActivityViews {
            compact_leading: Some(View::spinner(None, None)),
            compact_trailing: Some(View::spinner(Some(16.), Some(Color::rgb(0x00ff00)))),
            ..Default::default()
        },
        accent: Some(Color::rgb(0xff0000)),
    };
    for scale in [1., 1.5, 2.] {
        let image = renderer.pixels(&response, Compact, None, scale, f32::MAX)?;
        let pixels = image.bgra.as_chunks::<4>().0;
        // 限定着色面积，既能发现空白预览，也能排除画成实心圆或完整闭环。
        for (channel, diameter) in [(2, 22.), (1, 16.)] {
            let area = pixels
                .iter()
                .map(|p| f32::from(p[channel].saturating_sub(p[0])) / 255.)
                .sum::<f32>();
            let ring = std::f32::consts::TAU * (diameter - 2.) * scale * scale;
            assert!(
                (0.65..0.9).contains(&(area / ring)),
                "{scale}: {area}/{ring}"
            );
        }
    }
    Ok(())
}

#[test]
fn ring_and_gauge_keep_gaps_and_partial_arcs_at_fractional_dpi() -> Result<()> {
    let _apartment = Apartment::init()?;
    let mut renderer = PreviewRenderer::new()?;
    let dial = |gauge, value, clockwise, start_angle, segments| {
        View::new(ViewKind::Ring(RingView {
            ring: Ring {
                gauge,
                value,
                binding: None,
                clockwise,
                start_angle,
                round: false,
                segments,
                width: Some(6.),
                color: None,
            },
            center: None,
        }))
        .frame(Some(56.), Some(56.))
    };
    for scale in [1., 1.25, 2.] {
        for value in [0., 0.625, 1.] {
            let response = PreviewResponse {
                views: ActivityViews {
                    expanded: ExpandedViews {
                        size: ExpandedSize::M,
                        leading: Some(dial(true, value, true, 225., 1)),
                        trailing: Some(dial(false, value, false, 90., 4)),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                accent: Some(Color::TEXT_PRIMARY),
            };
            let image = renderer.pixels(&response, Expanded, Some(Banner), scale, f32::MAX)?;
            let stride = image.width as usize;
            let pixels = image.bgra.as_chunks::<4>().0;
            let top = pixels
                .chunks_exact(stride)
                .position(|row| row[stride / 2][3] == 255)
                .unwrap();
            // M 顶行的圆心距展开体中心 ±142 DIP，纵向距顶 46 DIP。
            let sample = |dx: f32, angle: f32, radius: f32| {
                let (sin, cos) = angle.to_radians().sin_cos();
                let x = (stride as f32 * 0.5 + (dx + radius * sin) * scale).floor() as usize;
                let y = top + ((46. - radius * cos) * scale).floor() as usize;
                pixels[y * stride + x][0]
            };
            let ink = if value > 0. {
                255
            } else {
                Color::SURFACE_SUBTLE.a
            };
            let rest = if value == 1. {
                255
            } else {
                Color::SURFACE_SUBTLE.a
            };
            // 仪表在半量时越过 12 点；同一个像素不能因两层遮罩各抗锯齿一次而变暗。
            assert_eq!(sample(-142., 0., 25.), ink);
            assert_eq!(sample(-142., 270., 25.), ink);
            assert_eq!(sample(-142., 90., 25.), rest);
            assert_eq!(sample(-142., 180., 25.), 0);
            assert_eq!(sample(-142., 270., 20.), 0);
            // 从右侧逆时针，62.5% 时第三段只填一半；即使满值也保留缝隙。
            assert_eq!(sample(142., 45., 25.), ink);
            assert_eq!(sample(142., 250., 25.), ink);
            assert_eq!(sample(142., 205., 25.), rest);
            if scale == 2. {
                assert_eq!(sample(142., 3., 25.), 0);
            }
        }
    }
    Ok(())
}

#[test]
fn round_dials_extend_both_ends_without_dots_or_double_ink() -> Result<()> {
    let _apartment = Apartment::init()?;
    let mut renderer = PreviewRenderer::new()?;
    let mut render = |gauge, round, value, scale| {
        let mut dial = View::ring(value, Some(Color::rgba(0xffffff80))).frame(Some(56.), Some(56.));
        let ViewKind::Ring(r) = &mut dial.kind else {
            unreachable!()
        };
        r.ring.width = Some(if gauge { 24. } else { 10. });
        r.ring.round = round;
        r.ring.gauge = gauge;
        r.ring.clockwise = !gauge;
        r.ring.start_angle = if gauge { 135. } else { 0. };
        let response = PreviewResponse {
            views: ActivityViews {
                expanded: ExpandedViews {
                    size: ExpandedSize::M,
                    leading: Some(dial),
                    ..Default::default()
                },
                ..Default::default()
            },
            accent: None,
        };
        renderer.pixels(&response, Expanded, Some(Banner), scale, f32::MAX)
    };
    for scale in [1., 1.25, 1.5, 2.] {
        for value in [0., 1.] {
            assert!(
                render(false, true, value, scale)?.bgra == render(false, false, value, scale)?.bgra
            );
        }
        // 先绘制平头仪表，圆头不能误用已缓存的固定开口。
        render(true, false, 1., scale)?;
        for (gauge, value) in [(false, 0.25), (false, 0.99), (true, 0.5), (true, 1.)] {
            let image = render(gauge, true, value, scale)?;
            let stride = image.width as usize;
            let top = image
                .bgra
                .as_chunks::<4>()
                .0
                .chunks_exact(stride)
                .position(|row| row[stride / 2][3] == 255)
                .unwrap();
            let at = |x: f32, y: f32| {
                let x = (stride as f32 * 0.5 + (x - 142.) * scale) as usize;
                let y = top + ((y + 46.) * scale) as usize;
                image.bgra[4 * (y * stride + x)]
            };
            if gauge {
                // 逆时针仪表半量指向正上，满量时粗圆头也不能在底部相交。
                assert!(at(16., 0.) > 120 && at(-5., -16.) > 120);
                assert_eq!(at(-16., 0.) > 120, value == 1.);
                assert_eq!(at(0., 11.), 0);
            } else if value == 0.99 {
                // 两个半圆交界处不能漏出背轨，重叠圆头也只能合成一次透明度。
                assert!(at(0., 23.) > 120 && at(0., -23.) > 120);
                assert!(image.bgra.as_chunks::<4>().0.iter().all(|p| p[0] <= 142));
                // 125% 时右缘覆盖半个物理像素，不能只剩背轨。
                if scale == 1.25 {
                    assert!(at(28., 0.) > 45);
                }
            } else {
                // 四分之一圈的两端切线外仍有半径 5 的圆头，但不能填满方角。
                assert!(at(-2., -23.) > 120 && at(23., 2.) > 120);
                assert!(at(-4.5, -27.5) < 60 && at(27.5, 4.5) < 60);
                assert!(at(-23., 0.) < 60);
            }
        }
    }
    Ok(())
}

#[test]
fn progress_keeps_plain_pixels_and_separates_buffer_gaps_and_track() -> Result<()> {
    let _apartment = Apartment::init()?;
    let mut renderer = PreviewRenderer::new()?;
    let accent = Color::rgb(0x64d2ff);
    let track = Color::rgb(0x163344);
    let mut render = |bar, scale| {
        let response = PreviewResponse {
            views: ActivityViews {
                expanded: ExpandedViews {
                    center: Some(View::text("离线地图", TextStyle::Title)),
                    bottom: Some(bar),
                    ..Default::default()
                },
                ..Default::default()
            },
            accent: Some(accent),
        };
        renderer.pixels(&response, Expanded, Some(Banner), scale, f32::MAX)
    };
    let bar = ProgressBar {
        progress: Progress {
            value: 0.375,
            binding: None,
            color: None,
        },
        buffer: None,
        segments: 1,
        track: Color::SURFACE_SUBTLE,
        indeterminate: false,
    };
    let view = |b| View::new(ViewKind::ProgressBar(b));
    for scale in [1., 1.25, 1.5, 2.] {
        let plain = render(View::progress(0.375, None), scale)?;
        assert!(plain.bgra == render(view(bar), scale)?.bgra);
    }

    let segmented = render(
        view(ProgressBar {
            track,
            buffer: Some(0.625),
            segments: 4,
            ..bar
        }),
        2.,
    )?;
    let busy = render(
        view(ProgressBar {
            track,
            indeterminate: true,
            ..bar
        }),
        2.,
    )?;
    // 2× 的 Expanded-M 轨道占 680 px，四段各 167 px，间距 4 px。
    fn track_row(image: &Pixels, accent: Color) -> &[[u8; 4]] {
        let width = image.width as usize;
        let row = image
            .bgra
            .as_chunks::<4>()
            .0
            .chunks_exact(width)
            .max_by_key(|row| row.iter().filter(|p| **p == bgra(accent)).count())
            .unwrap();
        &row[width / 2 - 340..width / 2 + 340]
    }
    let row = track_row(&segmented, accent);
    assert_eq!(row[169], [0, 0, 0, 255]);
    assert_eq!(row[210], bgra(accent));
    assert_eq!(row[300], row[380]);
    assert!(track.b < row[300][0] && row[300][0] < accent.b);
    assert_eq!(row[460], bgra(track));
    let row = track_row(&busy, accent);
    assert_eq!(row[90], bgra(track));
    assert_eq!(row[340], bgra(accent));
    assert_eq!(row[590], bgra(track));
    Ok(())
}

#[test]
fn canvas_replays_local_curves_and_gradients_and_unwinds_failed_clips() -> Result<()> {
    use island_core::{
        DrawCommand,
        layout::Monospace,
        stage::preview::settled,
        view::{Canvas, CanvasBrush, CanvasGradient, CanvasScroll, GradientKind},
    };
    use std::sync::Arc;
    use windows::Win32::Foundation::E_INVALIDARG;
    use windows_numerics::Matrix3x2;

    let _apartment = Apartment::init()?;
    let mut gpu = Pipeline::new(TextLayouts::new()?, 1.)?;
    let stage = settled(
        &PreviewResponse {
            views: ActivityViews {
                compact_leading: Some(View::canvas(128., 22., [])),
                ..Default::default()
            },
            accent: None,
        },
        Compact,
        None,
        Monospace,
    )
    .unwrap();
    let mut command = None;
    stage.draw_commands(|c| command = Some(c));
    let cmd = command.unwrap();
    let arc = |x, sweep| CanvasOp::Arc {
        center: (x, 11.),
        radius: 8.,
        start: 0.,
        sweep,
        width: 3.,
        color: Color::TEXT_PRIMARY.into(),
    };
    let clip = |rect, op| CanvasOp::Clip {
        rect,
        ops: [op].into(),
    };
    let axis = GradientKind::Linear {
        from: (110., 0.),
        to: (124., 0.),
    };
    let gradient = |kind, stops| CanvasBrush::Gradient(Arc::new(CanvasGradient { kind, stops }));
    let spot = |x, edge| CanvasOp::Rect {
        rect: Rect::new(x - 5., 6., 10., 10.),
        corner: 5.,
        color: gradient(
            GradientKind::Radial {
                center: (x, 11.),
                radius: 5.,
            },
            Box::new([(0., Color::TEXT_PRIMARY), (edge, Color::ISLAND_BG)]),
        ),
    };
    let band = |color| {
        clip(
            Rect::new(106., 2., 18., 18.),
            clip(
                Rect::new(110., 4., 20., 14.),
                CanvasOp::Rect {
                    rect: Rect::new(104., 0., 26., 22.),
                    corner: 0.,
                    color,
                },
            ),
        )
    };
    let canvas = |ops, scroll| {
        Paint::Canvas(Canvas {
            width: 128.,
            height: 22.,
            ops,
            scroll,
            instant: false,
            hover: false,
            generation: 0,
        })
    };
    let bad = canvas(
        [band(gradient(axis, Box::new([])))].into(),
        Some(CanvasScroll {
            vertical: true,
            period_ms: 1000_u16.try_into().unwrap(),
        }),
    );
    let paint = canvas(
        [
            arc(12., 270.),
            arc(34., -90.),
            arc(56., -360.),
            spot(56., 1.),
            spot(12., 1.),
            spot(34., 0.5),
            CanvasOp::Bezier {
                from: (66., 19.),
                control1: (75., 3.),
                control2: None,
                to: (84., 19.),
                width: 3.,
                color: Color::TEXT_PRIMARY.into(),
            },
            CanvasOp::Bezier {
                from: (86., 19.),
                control1: (92., 3.),
                control2: Some((98., 3.)),
                to: (104., 19.),
                width: 3.,
                color: Color::TEXT_PRIMARY.into(),
            },
            band(gradient(
                axis,
                // 密集色标放在起点，中央采样仍跨越不透明红到全透明蓝，能检出错误的直通插值。
                (0..255)
                    .map(|i| (i as f32 / 65536., Color::rgb(0xff0000)))
                    .chain([(1., Color::rgba(0x0000ff00))])
                    .collect(),
            )),
            CanvasOp::Line {
                from: (126., 3.),
                to: (126., 19.),
                width: 2.,
                color: Color::TEXT_PRIMARY.into(),
            },
        ]
        .into(),
        None,
    );
    // 同一快照改变 DPI 与不透明度，复用几何和画刷。直接读内容层，保留预乘 alpha。
    for (scale, opacity) in [(1., 0.5), (2.5, 1.)] {
        let dc = gpu.painter.dc.clone();
        let size = ((132. * scale) as u32, (26. * scale) as u32);
        let layers = Layers::new(&gpu.device, &dc, size, 1, scale)?;
        let draw = |paint| DrawCommand {
            paint,
            phase: 0.5,
            rect: Rect::new(2., 2., 128., 22.),
            opacity,
            ..cmd.clone()
        };
        // SAFETY: 故意让内层裁剪中的资源创建失败，随后在同一次 BeginDraw 内正常重绘。
        let source = unsafe {
            dc.SetDpi(96. * scale, 96. * scale);
            dc.SetTarget(layers.target(0));
            dc.BeginDraw();
            dc.Clear(None);
            let err = gpu
                .painter
                .command(draw(&bad), (0., 0.), &layers, 0)
                .unwrap_err();
            assert_eq!(err.code(), E_INVALIDARG);
            // 下一条 command 会主动重置变换，必须在此之前检查失败路径。
            let mut transform = Matrix3x2::default();
            dc.GetTransform(&mut transform);
            assert_eq!(transform, Matrix3x2::identity());
            gpu.painter.command(draw(&paint), (0., 0.), &layers, 0)?;
            dc.EndDraw(None, None)?;
            dc.SetTarget(None);
            layers.view(1).GetResource()?.cast()?
        };
        let frame = gpu.readback(&source)?;
        let at =
            |x: f32, y: f32| pixel(&frame, ((x + 2.) * scale) as i32, ((y + 2.) * scale) as i32);
        for (x, y) in [
            (6., 5.),
            (18., 17.),
            (40., 5.),
            (48., 11.),
            (75., 11.),
            (95., 7.),
            (126., 11.),
        ] {
            assert!(
                at(x, y)[3] as f32 > 200. * opacity,
                "{x} {y}: {:?}",
                at(x, y)
            );
        }
        for (x, y) in [(18., 5.), (40., 17.), (108., 11.), (115., 3.), (124., 11.)] {
            assert_eq!(at(x, y), [0; 4]);
        }
        assert!(at(56., 11.)[0] > at(59., 11.)[0]);
        // 同色标的两支画刷各有中心；色标位置变化时不能沿用旧集合。
        assert!(at(12., 11.)[0].abs_diff(at(56., 11.)[0]) <= 1);
        assert!(at(15., 11.)[0] > at(37., 11.)[0]);
        let [b, g, r, a] = at(117., 11.);
        assert!(
            b <= 1 && g == 0 && r.abs_diff(a) <= 1,
            "透明蓝色标不能带蓝边"
        );
        assert!((f32::from(a) / opacity - 128.).abs() < 12.);
        assert_eq!(gpu.painter.cache_counts(), (0, 8));
    }
    drop(paint);
    gpu.painter.prune_caches();
    assert_eq!(gpu.painter.cache_counts(), (0, 0));
    Ok(())
}

#[test]
fn text_progress_sweeps_visible_runs_in_reading_order_and_steps_only_after_zero() -> Result<()> {
    use island_core::{clock::ProgressBinding, view::TextReveal};

    let _apartment = Apartment::init()?;
    let mut renderer = PreviewRenderer::new()?;
    let red = Color::rgb(0xff0000);
    let blue = Color::rgb(0x0000ff);
    let green = Color::rgb(0x00ff00);
    let mut render = |s: &str, progress, reveal, fill_color| {
        let mut label = View::text_with(s, TextStyle::Title, Some(blue), None).opacity(0.5);
        let ViewKind::Text(t) = &mut label.kind else {
            unreachable!()
        };
        t.lines = 2;
        t.reveal = reveal;
        t.fill_color = fill_color;
        t.spans = [TextSpan {
            range: 0..s.encode_utf16().count() as u32,
            color: None,
            highlight: false,
            progress: Some(ProgressBinding::fixed(progress)),
        }]
        .into();
        let response = PreviewResponse {
            views: ActivityViews {
                expanded: ExpandedViews {
                    bottom: Some(label),
                    ..Default::default()
                },
                ..Default::default()
            },
            accent: Some(red),
        };
        renderer.pixels(&response, Expanded, None, 2., f32::MAX)
    };
    let span = |pixels: &Pixels, channel: usize, vertical| {
        let width = pixels.width as usize;
        pixels
            .bgra
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, pixel)| pixel[channel] > 64)
            .map(|(i, _)| if vertical { i / width } else { i % width })
            .fold((usize::MAX, 0), |(lo, hi), n| (lo.min(n), hi.max(n)))
    };
    for (s, rtl, vertical) in [
        ("MMMMMM", false, false),
        ("ממממממ", true, false),
        ("MMMM\nMMMM", false, true),
    ] {
        let half = render(s, 0.5, TextReveal::Sweep, None)?;
        let (a, b) = span(&half, if rtl { 0 } else { 2 }, vertical);
        let (c, d) = span(&half, if rtl { 2 } else { 0 }, vertical);
        assert!(a < b && b < c && c < d, "{s}: {a}..{b}, {c}..{d}");
        // 半透明文字的扫过部分不能重复合成。
        assert!(
            half.bgra
                .as_chunks::<4>()
                .0
                .iter()
                .all(|&[b, _, r, _]| u16::from(b) + u16::from(r) <= 130)
        );
    }
    let zero = render("MMMMMM", 0., TextReveal::Step, None)?;
    let step = render("MMMMMM", 0.001, TextReveal::Step, None)?;
    let full = render("MMMMMM", 1., TextReveal::Sweep, Some(green))?;
    let empty = (usize::MAX, 0);
    assert_eq!(span(&zero, 2, false), empty);
    assert_eq!(span(&step, 0, false), empty);
    assert_eq!(span(&full, 2, false), empty);
    let extent = span(&zero, 0, false);
    assert_ne!(extent, empty);
    assert_eq!(span(&step, 2, false), extent);
    assert_eq!(span(&full, 1, false), extent);
    Ok(())
}

#[test]
fn styled_text_only_tints_visible_glyphs_and_does_not_leak_into_plain_layouts() -> Result<()> {
    let _apartment = Apartment::init()?;
    let mut renderer = PreviewRenderer::new()?;
    let file = "星河👩‍💻工作室·冬季作品集·设计定稿.pdf";
    let end = file.encode_utf16().count() as u32;
    let mut render = |mode, spans, alpha| {
        let mut title = View::text(file, TextStyle::Label)
            .frame(Some(120.), None)
            .opacity(alpha);
        let ViewKind::Text(t) = &mut title.kind else {
            unreachable!()
        };
        t.spans = spans;
        t.truncate = mode;
        let response = PreviewResponse {
            views: ActivityViews {
                compact_leading: Some(title),
                ..Default::default()
            },
            accent: None,
        };
        renderer.pixels(&response, Compact, None, 2., f32::MAX)
    };
    let parts = || {
        [
            TextSpan {
                range: 0..2,
                color: Some(Color::SEMANTIC_WARNING),
                highlight: false,
                progress: None,
            },
            TextSpan {
                range: end - 4..end,
                color: Some(Color::SEMANTIC_POSITIVE),
                highlight: true,
                progress: None,
            },
        ]
        .into()
    };
    let plain = render(Truncate::Tail, Default::default(), 1.)?;
    for mode in [Truncate::Head, Truncate::Middle, Truncate::Tail] {
        let pixels = render(mode, parts(), 1.)?;
        let data = pixels.bgra.as_chunks::<4>().0;
        let orange = data.iter().any(|&[b, _, r, _]| r > 180 && b < 55);
        let green = data.iter().any(|&[_, g, r, _]| g > 150 && r < 70);
        let tint = data
            .iter()
            .filter(|&&[b, g, r, _]| b < 22 && (40..=43).contains(&g) && r < 13)
            .count();
        assert_eq!(orange, mode != Truncate::Head, "{mode:?}");
        assert_eq!(green, mode != Truncate::Tail, "{mode:?}");
        assert_eq!(tint > 100, mode != Truncate::Tail, "{mode:?}: {tint}");
    }
    // 同一布局以另一透明度复绘；背景和文字一起变淡。
    let half = render(Truncate::Middle, parts(), 0.5)?;
    assert!(
        half.bgra
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&[_, g, r, _]| g < 145 && r < 145)
    );
    assert_eq!(
        plain.bgra,
        render(Truncate::Tail, Default::default(), 1.)?.bgra
    );
    // 同一片段跨过整段省略区间时，省略号仍应保留白色。
    for mode in [Truncate::Head, Truncate::Middle, Truncate::Tail] {
        let span = TextSpan {
            range: 0..end,
            color: Some(Color::SEMANTIC_POSITIVE),
            highlight: true,
            progress: None,
        };
        let pixels = render(mode, [span].into(), 1.)?;
        assert!(
            pixels
                .bgra
                .as_chunks::<4>()
                .0
                .iter()
                .any(|&[b, g, r, _]| b > 100 && b == r && r == g),
            "missing neutral ellipsis: {mode:?}"
        );
    }
    Ok(())
}

#[test]
fn short_highlight_clips_at_the_frame_center_without_changing_the_cached_line() -> Result<()> {
    let _apartment = Apartment::init()?;
    let mut renderer = PreviewRenderer::new()?;
    let mut label = View::text("Text", TextStyle::Label);
    let ViewKind::Text(t) = &mut label.kind else {
        unreachable!()
    };
    t.spans = [TextSpan {
        range: 0..4,
        color: Some(Color::SEMANTIC_POSITIVE),
        highlight: true,
        progress: None,
    }]
    .into();
    // 同一行在 2× 预览中切换框高，浅底和字形都要以同一中心裁剪。
    let mut center = None;
    for (height, rows) in [(4., 8), (16., 32), (4., 8)] {
        let response = PreviewResponse {
            views: ActivityViews {
                compact_trailing: Some(label.clone().frame(None, Some(height))),
                ..Default::default()
            },
            accent: None,
        };
        let image = renderer.pixels(&response, Compact, None, 2., f32::MAX)?;
        let mut green = image
            .bgra
            .as_chunks::<4>()
            .0
            .chunks_exact(image.width as usize)
            .enumerate()
            .filter_map(|(y, row)| {
                row.iter()
                    .any(|&[_, g, r, _]| g > r.saturating_add(20))
                    .then_some(y)
            });
        let top = green.next().unwrap();
        let bottom = green.next_back().unwrap();
        assert_eq!(bottom - top + 1, rows);
        assert_eq!(*center.get_or_insert(top + bottom), top + bottom);
    }
    Ok(())
}

#[test]
fn wrapped_highlight_inherits_color_and_stops_at_the_last_visible_line() -> Result<()> {
    let _apartment = Apartment::init()?;
    let mut renderer = PreviewRenderer::new()?;
    let mut label = View::text_with(
        &"甲乙丙丁戊己庚辛壬癸".repeat(5),
        TextStyle::Subtitle,
        Some(Color::SEMANTIC_POSITIVE),
        None,
    )
    .frame(Some(87.), None);
    let ViewKind::Text(t) = &mut label.kind else {
        unreachable!()
    };
    t.lines = 10;
    t.spans = [TextSpan {
        range: 0..50,
        color: None,
        highlight: true,
        progress: None,
    }]
    .into();
    let response = PreviewResponse {
        views: ActivityViews {
            expanded: ExpandedViews {
                size: ExpandedSize::L,
                bottom: Some(label),
                ..Default::default()
            },
            ..Default::default()
        },
        accent: None,
    };
    let pixels = renderer.pixels(&response, Expanded, None, 2., f32::MAX)?;
    // L 的底栏只容纳 5 行。每行浅底都应铺满 18 DIP 的行高，允许边缘抗锯齿。
    let rows = pixels
        .bgra
        .as_chunks::<4>()
        .0
        .chunks_exact(pixels.width as usize)
        .filter(|row| {
            row.iter()
                .any(|&[b, g, r, _]| b < 22 && (40..=43).contains(&g) && r < 13)
        })
        .count();
    assert!((178..=182).contains(&rows), "{rows}");
    Ok(())
}

#[test]
fn preview_renders_settled_activity_and_alert_pixels_without_a_window() -> Result<()> {
    let _apartment = Apartment::init()?;
    let mut renderer = PreviewRenderer::new()?;
    // 黑底低对比度的强调色也应与插件直接绘制的色块一致。
    let accent = Color::rgb(0x18583a);
    let mark = View::canvas(
        16.,
        16.,
        [CanvasOp::Rect {
            rect: Rect::new(0., 0., 16., 16.),
            corner: 4.,
            color: accent.into(),
        }],
    );
    let response = PreviewResponse {
        views: ActivityViews {
            compact_leading: Some(View::text("Playback", TextStyle::Label)),
            compact_trailing: Some(View::ring(0.7, None)),
            minimal: Some(mark.clone()),
            expanded: ExpandedViews {
                size: ExpandedSize::S,
                leading: Some(mark),
                center: Some(View::text("Playback", TextStyle::Title)),
                ..Default::default()
            },
            ..Default::default()
        },
        accent: Some(accent),
    };

    // 故意传入冲突的 Presentation；只有 Activity 的展开体保留未迁移的锚点和液桥。
    for (form, level, width, height) in [
        (Compact, None, 168, 34),
        (Minimal, None, 34, 34),
        (Expanded, None, 380, 34 + 6 + 84),
        (Expanded, Some(Peek), 168, 34),
        (Minimal, Some(Banner), 380, 84),
        (Compact, Some(Prominent), 480, 260),
    ] {
        let image = renderer.pixels(&response, form, level, 1., f32::MAX)?;
        let stride = image.width as usize;
        let pixels = image.bgra.as_chunks::<4>().0;
        let rows = pixels.chunks_exact(stride);
        let widest = rows
            .clone()
            .map(|row| row.iter().filter(|p| p[3] == 255).count())
            .max();
        let mut center = rows.map(|row| row[stride / 2]).filter(|p| p[3] == 255);
        assert_eq!(
            (widest, center.clone().count()),
            (Some(width), height),
            "{form:?} {level:?}"
        );
        let rim = center.next().unwrap();
        assert_eq!(rim[1] > rim[0] && rim[0] > rim[2], level == Some(Prominent));
        assert!(
            pixels.contains(&bgra(accent)),
            "{form:?} {level:?} 缺少真实内容"
        );
        assert!(pixels.iter().any(|p| matches!(p, [0, 0, 0, 1..=254])));
        assert!(pixels.iter().all(|[b, g, r, a]| b <= a && g <= a && r <= a));
        assert_eq!(pixels[0], [0; 4]);
    }

    // 缩略后的 XL 顶边仍有连续的单像素强调色，不能只在圆角剩下零星采样点。
    for scale in [1., 1.25, 1.5, 2.] {
        let image = renderer.pixels(&response, Expanded, Some(Prominent), scale, 128.)?;
        let stride = image.width as usize;
        assert_eq!(image.height, (128. * scale) as u32);
        let pixels = image.bgra.as_chunks::<4>().0;
        let mut rows = pixels.chunks_exact(stride);
        let top = rows.find(|row| row[stride / 2][3] == 255).unwrap();
        assert!(
            top[stride / 4..3 * stride / 4]
                .iter()
                .all(|p| p[1] > p[0] && p[0] > p[2])
        );
        assert_eq!(rows.next().unwrap()[stride / 2], [0, 0, 0, 255]);
    }

    Ok(())
}
