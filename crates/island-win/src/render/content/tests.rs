use super::*;
use crate::{
    Pixels,
    native::Apartment,
    render::{Pipeline, PreviewRenderer},
};
use island_core::{
    activity::{ActivityViews, ExpandedViews, InterruptionLevel::Banner, Presentation},
    layout::{Choice, CompactKind, Monospace, compact},
    prefs::PreviewResponse,
    stage::preview,
    theme::palette::{Appearance, Pair, Palette, Rule, Scheme},
    view::{
        Button, CanvasBrush, CanvasGradient, CanvasOp, GradientKind, Progress, ProgressBar, View,
        ViewKind,
    },
};

// 直接读透明内容层，避免与根底色合成后漏掉预乘、遮罩和重复衰减错误。
fn render(
    gpu: &mut Pipeline,
    paint: &Paint,
    update: impl FnOnce(&mut DrawCommand<'_>),
) -> Result<Pixels> {
    let stage = preview::settled(
        &PreviewResponse {
            views: ActivityViews {
                compact_leading: Some(View::canvas(96., 22., [])),
                ..Default::default()
            },
            accent: None,
        },
        Presentation::Compact,
        None,
        Monospace,
    )
    .unwrap();
    let mut command = None;
    stage.draw_commands(|c| command = Some(c));
    let mut c = DrawCommand {
        paint,
        rect: Rect::new(0., 0., 96., 32.),
        layout_size: Size::new(96., 32.),
        ..command.unwrap()
    };
    update(&mut c);
    let dc = gpu.painter.dc.clone();
    let layers = Layers::new(&gpu.device, &dc, (96, 32), 1, 1.)?;
    // SAFETY: 当前线程独占画刷和内容层，结束绘制并解绑后再读回。
    let texture = unsafe {
        dc.SetTarget(layers.target(0));
        dc.BeginDraw();
        dc.Clear(None);
        let draw = gpu
            .painter
            .command(c, (0., 0.), &layers, 0)
            .and_then(|()| gpu.painter.finish_buttons(None, &layers, 0));
        let end = dc.EndDraw(None, None);
        dc.SetTarget(None);
        crate::render::finish_draw(draw, end)?;
        layers.view(1).GetResource()?.cast()?
    };
    gpu.readback(&texture)
}

fn pixel(frame: &Pixels, x: usize, y: usize) -> [u8; 4] {
    frame.bgra.as_chunks::<4>().0[y * frame.width as usize + x]
}

fn label_ink(frame: &Pixels) -> [u8; 4] {
    *frame
        .bgra
        .as_chunks::<4>()
        .0
        .iter()
        .max_by_key(|p| p[3])
        .unwrap()
}

fn near(actual: [u8; 4], expected: [u8; 4]) {
    assert!(
        actual
            .into_iter()
            .zip(expected)
            .all(|(a, b)| a.abs_diff(b) <= 1),
        "{actual:?} != {expected:?}"
    );
}

fn theme(scheme: Scheme) -> Theme {
    Theme {
        palette: Some(Arc::new(Palette {
            dark: Some(scheme),
            ..Default::default()
        })),
        ..Default::default()
    }
}

#[test]
fn data_ink_contrasts_with_composited_light_tracks() -> std::result::Result<(), crate::Error> {
    let _apartment = Apartment::init()?;
    // 模拟浅色玻璃的实色底和半透明轨道；只配置 series，防止误用 stroke 也通过。
    let mut scheme = Scheme {
        surface: Pair {
            fill: Color::rgb(0xf6f9ff),
            on_fill: Color::rgb(0x10141c),
        },
        ..Default::default()
    };
    scheme.rules[SurfaceId::Root as usize][Usage::Series as usize] = Rule {
        min_contrast: Some(7.),
        opaque: true,
        ..Default::default()
    };
    let mut theme = Theme {
        appearance: Appearance::Light,
        palette: Some(Arc::new(Palette {
            light: Some(scheme),
            ..Default::default()
        })),
        ..Default::default()
    };
    let controls = Arc::make_mut(&mut theme.controls);
    controls.progress.background = Some(Surface::Color(Color::rgba(0x142a4624)));
    controls.slider.states.background = Some(Surface::Color(Color::rgba(0x142a4630)));
    let mut renderer = PreviewRenderer::with_theme(Arc::new(theme), None)?;
    let mut draw = |role, usage| {
        let tint = |rgba| Color {
            role,
            usage,
            ..Color::rgba(rgba)
        };
        let blue = tint(0x55c9ffff);
        let amber = tint(0xffd082ff);
        let bar = View::new(ViewKind::ProgressBar(ProgressBar {
            progress: Progress {
                value: 0.5,
                binding: None,
                color: Some(amber),
            },
            buffer: None,
            segments: 1,
            indeterminate: false,
            track: Color {
                role: Role::Adaptive,
                usage: Usage::Fill,
                ..Color::rgb(0x343b45)
            },
        }));
        let ring = View::ring(0.5, None).frame(Some(56.), Some(56.));
        let mut gauge = ring.clone();
        let ViewKind::Ring(g) = &mut gauge.kind else {
            unreachable!()
        };
        g.ring.gauge = true;
        g.ring.start_angle = 225.;
        let chart = View::new(ViewKind::Series(Series {
            kind: SeriesKind::Sparkline,
            samples: [0.5, 0.5].into(),
            color: None,
            progress: 1.,
            binding: None,
            instant: true,
        }))
        .frame(Some(140.), None);
        let response = PreviewResponse {
            accent: Some(blue),
            views: ActivityViews {
                expanded: ExpandedViews {
                    leading: Some(ring),
                    center: Some(chart),
                    trailing: Some(gauge),
                    bottom: Some(View::vstack(
                        6.,
                        vec![
                            View::progress(0.5, None),
                            bar,
                            View::slider(0.5, Some(tint(0xffffffbf))),
                        ],
                    )),
                    ..Default::default()
                },
                ..Default::default()
            },
        };
        renderer.pixels(
            &response,
            Presentation::Expanded,
            Some(Banner),
            2.,
            f32::MAX,
        )
    };
    // 显式 fill 复现旧进度色，保真色应逐像素相同。自动用途用合成后的两侧像素测量。
    let before = draw(Role::Adaptive, Usage::Fill)?;
    assert!(before.bgra == draw(Role::Fixed, Usage::Auto)?.bgra);
    let after = draw(Role::Adaptive, Usage::Auto)?;
    let mid = after.width as usize / 2;
    let top = (0..after.height as usize)
        .find(|&y| pixel(&after, mid, y)[3] == 255)
        .unwrap();
    let contrast = |a: [u8; 4], b: [u8; 4]| {
        let [a, b] = [a, b].map(|[b, g, r, a]| {
            assert_eq!(a, 255);
            Color {
                r,
                g,
                b,
                ..Color::ISLAND_BG
            }
            .contrast_on_black()
        });
        a.max(b) / a.min(b)
    };
    // M 档底栏三条轨道的中心距顶边 94、106、118 DIP，避开圆角和滑块端点。
    for (name, y, expected_track) in [
        ("progress", 94, [229, 220, 214, 255]),
        ("progress_bar", 106, [229, 220, 214, 255]),
        ("slider", 118, [220, 210, 203, 255]),
    ] {
        let y = top + 2 * y;
        let track = pixel(&after, mid + 160, y);
        near(track, expected_track);
        assert_eq!(track, pixel(&before, mid + 160, y));
        let old = contrast(pixel(&before, mid - 160, y), track);
        let new = contrast(pixel(&after, mid - 160, y), track);
        println!("{name}: {old:.2}:1 -> {new:.2}:1");
        assert!(old < 1.5 && new >= 4.5);
    }
    // 同一强调色用于进度、环、折线和仪表时，读数应一致；背轨保持低亮度差。
    let blue = pixel(&after, mid - 160, top + 188);
    let header = |x: isize| pixel(&after, mid.checked_add_signed(2 * x).unwrap(), top + 92);
    near(header(0), blue);
    for (name, value, rest) in [("ring", -116, -168), ("gauge", 116, 168)] {
        let ink = header(value);
        let track = header(rest);
        near(ink, blue);
        let ratio = contrast(ink, track);
        println!("{name}: {ratio:.2}:1");
        assert!(ratio >= 4.5);
    }
    if let Some(dir) = std::env::var_os("ISLAND_EXPORT_THEME_FRAMES") {
        crate::export_frames(
            dir.into(),
            vec![("data-fill", before), ("data-series", after)],
        )?;
    }
    Ok(())
}

#[test]
fn template_masks_once_and_shares_the_original_texture() -> Result<()> {
    let _apartment = Apartment::init()?;
    let mut gpu = Pipeline::new(TextLayouts::new()?, 1.)?;
    gpu.painter.layouts.set_theme(Some(&Arc::new(theme(Scheme {
        icon: Some(Color::rgba(0x0000ff80)),
        ..Default::default()
    }))));
    let row = [
        [0, 0, 255, 255].repeat(4),
        [0, 128, 0, 128].repeat(8),
        vec![0; 16],
    ]
    .concat();
    let image = Arc::new(DecodedImage {
        natural: (16, 4),
        width: 16,
        height: 4,
        source_hash: 1,
        opaque: false,
        bgra: row.repeat(4).into_boxed_slice(),
    });
    let original = Paint::Image(image.clone(), ImageFit::Contain);
    let template = Paint::Template(image, ImageFit::Contain, Color::semantic(Role::Icon));
    let fade = |c: &mut DrawCommand<'_>| c.opacity = 0.5;
    let before = render(&mut gpu, &original, fade)?;
    let mask = render(&mut gpu, &template, fade)?;
    near(pixel(&mask, 12, 16), [64, 0, 0, 64]);
    near(pixel(&mask, 48, 16), [32, 0, 0, 32]);
    assert_eq!(pixel(&mask, 84, 16), [0; 4]);
    assert_eq!(pixel(&mask, 48, 1), [0; 4]);
    assert!(!gpu.painter.has_image_binding());
    let after = render(&mut gpu, &original, fade)?;
    assert_eq!(before.bgra, after.bgra);
    near(pixel(&after, 12, 16), [0, 0, 128, 128]);
    assert_eq!(gpu.painter.cache_counts(), (1, 0));
    Ok(())
}

#[test]
fn gradient_resolves_per_usage_and_rebuilds_on_theme_change() -> Result<()> {
    let _apartment = Apartment::init()?;
    let mut gpu = Pipeline::new(TextLayouts::new()?, 1.)?;
    let primary = Color::semantic(Role::Primary);
    let white = Color::TEXT_PRIMARY;
    let seed = Color {
        role: Role::Adaptive,
        ..Color::rgb(0x0080f0)
    };
    let brush = CanvasBrush::Gradient(Arc::new(CanvasGradient {
        kind: GradientKind::Linear {
            from: (0., 0.),
            to: (96., 0.),
        },
        stops: Box::new([
            (0., primary),
            (0.3, primary),
            (0.4, white),
            (0.6, white),
            (0.7, seed),
            (1., seed),
        ]),
    }));
    let ViewKind::Canvas(canvas) = View::canvas(
        96.,
        32.,
        [
            CanvasOp::Rect {
                rect: Rect::new(0., 0., 96., 12.),
                corner: 0.,
                color: brush.clone(),
            },
            CanvasOp::Line {
                from: (0., 24.),
                to: (96., 24.),
                width: 8.,
                color: brush,
            },
            CanvasOp::Rect {
                rect: Rect::new(0., 12., 96., 6.),
                corner: 0.,
                color: white.into(),
            },
        ],
    )
    .kind
    else {
        unreachable!()
    };
    let paint = Paint::Canvas(canvas);
    let red = Color::rgb(0xff0000);
    let green = Color::rgb(0x00ff00);
    let legacy = Theme {
        colors: Arc::new([(white, red), (red, green)].into()),
        ..Default::default()
    };
    gpu.painter.layouts.set_theme(Some(&Arc::new(legacy)));
    let frame = render(&mut gpu, &paint, |_| {})?;
    assert_eq!(pixel(&frame, 48, 6), [255; 4]);
    assert_eq!(pixel(&frame, 48, 15), [0, 0, 255, 255]);
    for (ink, expected) in [(red, [0, 0, 255, 255]), (green, [0, 255, 0, 255])] {
        let mut scheme = Scheme {
            surface: Pair {
                on_fill: ink,
                ..Default::default()
            },
            ..Default::default()
        };
        scheme.rules[SurfaceId::Root as usize][Usage::Fill as usize].brightness = 0.5;
        scheme.rules[SurfaceId::Root as usize][Usage::Stroke as usize].min_contrast = Some(1.);
        gpu.painter
            .layouts
            .set_theme(Some(&Arc::new(theme(scheme))));
        let frame = render(&mut gpu, &paint, |_| {})?;
        assert_eq!(pixel(&frame, 12, 6), expected);
        assert_eq!(pixel(&frame, 48, 6), [255; 4]);
        assert_eq!(pixel(&frame, 48, 15), [255; 4]);
        near(pixel(&frame, 84, 6), [120, 64, 0, 255]);
        near(pixel(&frame, 84, 24), [240, 128, 0, 255]);
        assert_eq!(gpu.painter.cache_counts(), (0, 2));
    }
    gpu.painter.layouts.set_theme(None);
    assert_eq!(pixel(&render(&mut gpu, &paint, |_| {})?, 12, 6), [255; 4]);
    Ok(())
}

#[test]
fn button_label_restores_normal_ink_after_deselection() -> Result<()> {
    let _apartment = Apartment::init()?;
    let mut gpu = Pipeline::new(TextLayouts::new()?, 1.)?;
    let mut theme = theme(Scheme::default());
    let style = &mut Arc::make_mut(&mut theme.controls).button.normal;
    style.foreground = Some(Color::rgba(0xff000080));
    style.selected_foreground = Some(Color::rgb(0x0000ff));
    style.disabled_foreground = Some(Color::rgb(0x00ff00));
    gpu.painter.layouts.set_theme(Some(&Arc::new(theme)));
    // 同一排版跨多次快照复用，控件指定的颜色不能再按业务文本校正。
    for (selected, disabled, expected) in [
        (false, false, [0, 0, 64, 64]),
        (true, false, [128, 0, 0, 128]),
        (false, false, [0, 0, 64, 64]),
        (true, true, [0, 128, 0, 128]),
    ] {
        let mut button = View::button(View::text("██", TextStyle::Label));
        let ViewKind::Button { options, .. } = &mut button.kind else {
            unreachable!()
        };
        options.selected = selected;
        options.disabled = disabled;
        let layout = compact(
            &ActivityViews {
                compact_leading: Some(button),
                ..Default::default()
            },
            180.,
            CompactKind::Single,
            None,
            &gpu.painter.layouts,
        );
        let text = layout
            .primitives
            .iter()
            .find(|p| matches!(p.paint, Paint::Text(_)))
            .unwrap();
        let frame = render(&mut gpu, &text.paint, |c| c.opacity = 0.5 * text.opacity)?;
        near(label_ink(&frame), expected);
    }
    Ok(())
}

#[test]
fn bounds_skin_requires_explicit_coverage_and_respects_the_page_clip() -> Result<()> {
    let _apartment = Apartment::init()?;
    let mut gpu = Pipeline::new(TextLayouts::new()?, 1.)?;
    let mut theme = Theme::default();
    let style = &mut Arc::make_mut(&mut theme.controls).button;
    style.radius = Some(0.);
    style.normal.states.background = Some(Surface::Color(Color::rgb(0xffffff)));
    let mut skin = style.normal.clone();
    skin.states.background = Some(Surface::Color(Color::rgb(0x000000)));
    skin.states.hover = Some(Surface::Color(Color::rgb(0xff0000)));
    skin.states.pressed = Some(Surface::Color(Color::rgb(0x0000ff)));
    skin.border = Some(Color::rgb(0x000000));
    skin.border_width = Some(2.);
    style.bounds = Some(Box::new(skin));
    gpu.painter.layouts.set_theme(Some(&Arc::new(theme)));
    let button = |bounds, plain| {
        Paint::Button(Button {
            bounds,
            plain,
            ..Default::default()
        })
    };
    for (bounds, plain, feedback, expected) in [
        (false, false, 0., [255; 4]),
        (true, false, 0., [0, 0, 0, 255]),
        (true, true, 0., [0; 4]),
        (true, true, 1., [0, 0, 255, 255]),
        (true, false, 2., [255, 0, 0, 255]),
    ] {
        let frame = render(&mut gpu, &button(bounds, plain), |c| {
            c.button_feedback = feedback;
        })?;
        near(pixel(&frame, 48, 16), expected);
    }
    let frame = render(&mut gpu, &button(true, false), |c| {
        c.button_state = 1.;
        c.page_clip = Some(Rect::new(0., 4., 80., 24.));
    })?;
    assert_eq!(pixel(&frame, 0, 0), [0; 4]);
    assert_eq!(pixel(&frame, 95, 16), [0; 4]);
    assert_eq!(pixel(&frame, 0, 16), [0, 0, 0, 255]);
    assert!(pixel(&frame, 2, 16)[0] > 0, "黑底上的黑描边仍须可辨");
    Ok(())
}

#[test]
fn bounds_button_edges_survive_an_opaque_image_without_covering_siblings()
-> std::result::Result<(), crate::Error> {
    use crate::render::Constants;
    use island_core::{
        stage::{Gesture, Input, NavigationKey},
        view::Align,
    };
    use std::time::Duration;

    let _apartment = Apartment::init()?;
    let mut gpu = Pipeline::new(TextLayouts::new()?, 2.)?;
    let layers = Layers::new(&gpu.device, &gpu.painter.dc, (192, 64), 1, 2.)?;
    let image = View::image(
        Arc::new(DecodedImage {
            natural: (2, 1),
            width: 2,
            height: 1,
            source_hash: 7,
            opaque: true,
            bgra: Box::new([0, 0, 0, 255, 255, 255, 255, 255]),
        }),
        Some(Size::new(96., 32.)),
        Some(0.),
    );
    let mut draw = |bounds, feedback, selected, edge, width| -> Result<Pixels> {
        let mut theme = Theme {
            // 关闭按压缩放，保证测到的是边缘反馈。
            press_scale: Some(1.),
            // 旧主题即使替换了同一透明色，也不能重新打开边线。
            colors: Arc::new([(Color::rgba(0xff000000), Color::TEXT_PRIMARY)].into()),
            ..Default::default()
        };
        let style = &mut Arc::make_mut(&mut theme.controls).button;
        style.radius = Some(0.);
        let mut skin = style.normal.clone();
        skin.border = Some(Color::rgb(0x00ff00));
        skin.border_width = Some(width);
        skin.edge = edge;
        style.bounds = Some(Box::new(skin));
        let tile = View::new(ViewKind::Button {
            child: Box::new(image.clone()),
            options: Button {
                bounds,
                plain: true,
                selected,
                ..Default::default()
            },
            generation: 1,
        })
        .frame(Some(96.), Some(32.));
        // 左上角由后绘制的兄弟按钮占据，Tab 可从缩略图移到该按钮。
        let cover = View::canvas(
            4.,
            4.,
            [CanvasOp::Rect {
                rect: Rect::new(0., 0., 4., 4.),
                corner: 0.,
                color: Color::rgb(0x0000ff).into(),
            }],
        );
        let cover = View::button(cover).frame(Some(4.), Some(4.));
        let mut response = PreviewResponse {
            views: ActivityViews::default(),
            accent: None,
        };
        response.views.expanded.bottom = Some(View::zstack(Align::Start, vec![tile, cover]));
        let mut stage = preview::settled_with_theme(
            &response,
            Presentation::Expanded,
            None,
            gpu.painter.layouts.clone(),
            Some(Arc::new(theme)),
        )
        .unwrap();
        let mut button = None;
        stage.draw_commands(|c| {
            if matches!(c.paint, Paint::Button(_)) {
                button.get_or_insert(c.rect);
            }
        });
        let r = button.unwrap();
        let mut now = Duration::from_secs(2);
        if selected {
            stage.handle(Input::BeginNavigation, now);
            assert!(stage.focused_button().unwrap().selected);
            stage.handle(Input::Key(NavigationKey::Tab), now);
            assert!(!stage.focused_button().unwrap().selected);
        }
        if feedback > 0 {
            stage.handle(Input::Move(r.midpoint()), now);
        }
        if feedback == 2 {
            stage.handle(Input::Down(r.midpoint(), Gesture::Left), now);
        }
        let frames = (0..144)
            .filter(|_| {
                now += Duration::from_millis(7);
                stage.advance(0.007, now)
            })
            .count();
        assert!(!stage.advance(0.007, now + Duration::from_millis(7)));
        eprintln!("bounds={bounds} feedback={feedback} selected={selected} frames={frames} idle=0");
        let cluster = &stage.frame().clusters[0];
        let constants =
            Constants::from_cluster(stage.frame(), cluster, 2., (2. * r.x, 2. * r.y), &stage);
        gpu.painter
            .cluster(&stage, cluster, &constants, (r.x, r.y), &layers, None)?;
        // SAFETY: 簇已结束绘制并解绑，读回本线程在同一设备创建的内容层。
        let texture = unsafe { layers.view(1).GetResource()?.cast()? };
        gpu.readback(&texture)
    };
    let red = Some(Color::rgba(0xff000080));
    let off = Some(Color::rgba(0xff000000));
    let before = draw(false, 1, true, red, 2.)?;
    let idle = draw(true, 0, false, None, 2.)?;
    assert!(before.bgra == idle.bgra);
    let hover = draw(true, 1, false, None, 2.)?;
    let pressed = draw(true, 2, false, None, 2.)?;
    let selected = draw(true, 0, true, None, 2.)?;
    let tinted = draw(true, 1, false, red, 2.)?;
    let full = draw(true, 2, false, red, 2.)?;
    let hidden = draw(true, 2, false, off, 2.)?;
    let border = draw(true, 0, true, off, 2.)?;
    let both = draw(true, 0, true, red, 2.)?;
    assert!(hidden.bgra == idle.bgra);
    assert!(draw(true, 0, true, red, 0.)?.bgra == full.bgra);
    // 2 倍 DPI 下，单线只占两行像素；透明边线仍保留四行选中描边。
    near(pixel(&tinted, 16, 0), [0, 0, 64, 255]);
    near(pixel(&full, 16, 1), [0, 0, 128, 255]);
    assert_eq!(pixel(&full, 176, 2), pixel(&idle, 176, 2));
    near(pixel(&border, 16, 3), [0, 255, 0, 255]);
    assert_eq!(pixel(&border, 16, 4), pixel(&idle, 16, 4));
    near(pixel(&both, 16, 3), [0, 255, 0, 255]);
    near(pixel(&both, 16, 4), [0, 0, 128, 255]);
    for frame in [&hover, &pressed, &selected, &tinted, &full, &border, &both] {
        assert_eq!(pixel(frame, 0, 0), [255, 0, 0, 255]);
        for x in [16, 96, 176] {
            assert_eq!(pixel(frame, x, 32), pixel(&idle, x, 32));
        }
    }
    for (x, y) in [(16, 0), (176, 3)] {
        assert_ne!(pixel(&hover, x, y), pixel(&idle, x, y));
        assert_ne!(pixel(&pressed, x, y), pixel(&hover, x, y));
        near(pixel(&selected, x, y), [0, 255, 0, 255]);
    }
    near(pixel(&selected, 191, 63), [0, 255, 0, 255]);
    if let Some(dir) = std::env::var_os("ISLAND_EXPORT_THEME_FRAMES") {
        crate::export_frames(
            dir.into(),
            vec![
                ("plain-before", before),
                ("bounds-idle", idle),
                ("bounds-hover", hover),
                ("bounds-pressed", pressed),
                ("bounds-selected", selected),
                ("bounds-edge-hover", tinted),
                ("bounds-edge-pressed", full),
                ("bounds-edge-off", hidden),
                ("bounds-border-only", border),
                ("bounds-edge-selected", both),
            ],
        )?;
    }
    Ok(())
}

#[test]
fn plain_button_keeps_feedback_and_choices_blend_in_both_directions() -> Result<()> {
    let _apartment = Apartment::init()?;
    let mut gpu = Pipeline::new(TextLayouts::new()?, 1.)?;
    let mut theme = theme(Scheme {
        destructive: Some(Pair {
            fill: Color::rgba(0xff000080),
            on_fill: Color::rgb(0x00ff00),
        }),
        ..Default::default()
    });
    let style = Arc::make_mut(&mut theme.controls);
    style.button.normal.states.background = Some(Surface::Color(Color::TEXT_PRIMARY));
    style.segmented.foreground = Some(Color::rgba(0xff000080));
    style.segmented.selected_foreground = Some(Color::rgb(0x0000ff));
    style.segmented.disabled_foreground = Some(Color::rgb(0x00ff00));
    gpu.painter.layouts.set_theme(Some(&Arc::new(theme)));
    let surface = Paint::Surface(Color::surface(SurfaceId::Destructive));
    let frame = render(&mut gpu, &surface, |c| {
        c.opacity = 0.5;
        c.radius = 16.;
    })?;
    near(pixel(&frame, 48, 16), [0, 0, 64, 64]);
    assert_eq!(pixel(&frame, 0, 0), [0; 4]);
    let plain = Paint::Button(Button {
        plain: true,
        ..Default::default()
    });
    assert_eq!(pixel(&render(&mut gpu, &plain, |_| {})?, 48, 16), [0; 4]);
    let hover = render(&mut gpu, &plain, |c| c.button_feedback = 1.)?;
    near(pixel(&hover, 48, 16), [15; 4]);
    let pressed = render(&mut gpu, &plain, |c| {
        c.button_feedback = 2.;
        c.accent.surface = SurfaceId::Destructive;
    })?;
    near(pixel(&pressed, 48, 16), [0, 31, 0, 31]);
    let mut label = |selected, disabled, progress| -> Result<_> {
        let choice = Paint::Choice(Choice {
            label: "██".into(),
            selected,
            disabled,
        });
        let frame = render(&mut gpu, &choice, |c| {
            c.progress = Some(progress);
            c.opacity = 0.5;
        })?;
        Ok(label_ink(&frame))
    };
    near(label(false, false, 0.)?, [0, 0, 64, 64]);
    near(label(true, false, 1.)?, [128, 0, 0, 128]);
    near(label(false, false, 0.5)?, [48, 0, 48, 96]);
    assert_eq!(label(true, false, 0.5)?, label(false, false, 0.5)?);
    near(label(true, true, 1.)?, [0, 128, 0, 128]);
    Ok(())
}
