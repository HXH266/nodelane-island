use super::*;
use island_core::{theme::Theme, view::DecodedImage};
use surface::Pass;

fn shader() -> Arc<[u8]> {
    include_bytes!(concat!(env!("OUT_DIR"), "/blob.ps.cso"))
        .as_slice()
        .into()
}

fn backdrop_desktop() -> Result<Desktop> {
    let mut d = Desktop::new(1., false)?;
    d.gpu.capture = false;
    d.activity("backdrop", 1, ActivityViews::default());
    d.input(Input::Theme(Some(Arc::new(Theme {
        shader: Some(shader()),
        backdrop: true,
        ..Default::default()
    }))));
    d.settle();
    Ok(d)
}

#[test]
fn synthetic_desktop_texture_is_cropped_reused_and_released() -> Result<()> {
    let mut d = backdrop_desktop()?;
    d.gpu.draw(&d.stage, None)?;
    let i = d.gpu.order[0];
    d.gpu.synthetic_desktop(i, d.extent, d.now)?;
    d.gpu.assert_desktop_lifetime(i);
    Ok(())
}

#[test]
#[ignore = "需要允许 DXGI 桌面复制的交互式会话，直接在主屏显卡上验证"]
fn desktop_texture_is_available_then_released_without_readback() -> Result<()> {
    let mut d = backdrop_desktop()?;
    let screen = crate::native::Display::on(crate::native::primary_monitor())?.rect;
    d.window.exclude_from_capture(true)?;
    // 首帧可能只含指针更新。高刷新率下，一次 DwmFlush 不保证已产生桌面图像。
    // 宿主仍只请求一次重试，联测在有效会话上模拟后续绘制，最多等一秒。
    let start = std::time::Instant::now();
    let mut first = true;
    loop {
        d.gpu.begin_backdrop(Some(screen), d.now + start.elapsed());
        d.gpu.draw(&d.stage, None)?;
        let retry = d.gpu.finish_backdrop();
        let i = d.gpu.order[0];
        let waiting = d.gpu.waiting_for_desktop_frame(i);
        assert_eq!(retry, first && waiting);
        if !waiting || start.elapsed() >= Duration::from_secs(1) {
            d.gpu.assert_desktop_lifetime(i);
            break;
        }
        first = false;
        // SAFETY: 仅在测试中用 DWM 模拟宿主的下一次合成节拍。
        unsafe { DwmFlush()? };
    }
    d.window.exclude_from_capture(false)?;
    Ok(())
}

fn texture(bytes: &[u8]) -> Arc<DecodedImage> {
    Arc::new(DecodedImage {
        natural: (1, 1),
        width: 1,
        height: 1,
        source_hash: 0,
        opaque: false,
        bgra: bytes.into(),
    })
}

fn solid_shader() -> Result<Arc<[u8]>> {
    compile_composite(
        "Texture2DArray<float4> content : register(t0);
        float4 composite() : SV_Target {
            uint w,h,n;
            content.GetDimensions(w,h,n);
            return float4(n/255.,0,0,1);
        }",
    )
}

fn compile_composite(source: &str) -> Result<Arc<[u8]>> {
    use windows::{
        Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_WARNINGS_ARE_ERRORS, D3DCompile},
        core::s,
    };
    let mut code = None;
    // SAFETY: 同步编译测试着色器，字节码在释放 blob 前复制到主题。
    unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            s!("theme-tests"),
            None,
            None,
            s!("composite"),
            s!("ps_5_0"),
            D3DCOMPILE_WARNINGS_ARE_ERRORS,
            0,
            &mut code,
            None,
        )?;
        let blob = code.unwrap();
        Ok(
            slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
                .into(),
        )
    }
}

#[test]
fn side_readout_pixels_keep_material_masks() -> std::result::Result<(), crate::Error> {
    use island_core::{
        DockPosition,
        activity::{AlertSnapshot, ChannelPolicy, InterruptionLevel},
        arbiter::PluginPolicy,
        geometry::Polygon,
    };
    use std::fmt::Write;

    // 仅展开轮廓有上沿凹口。材质用红、绿通道分别回读展开位和提醒位。
    let shape = Polygon::new(vec![
        Point::new(0., 0.),
        Point::new(0.5, 0.35),
        Point::new(1., 0.),
        Point::new(1., 1.),
        Point::new(0., 1.),
    ])
    .unwrap();
    let mut source = String::from(
        "#define ISLAND_THEME 1\n#define ISLAND_MATERIAL 1\n#define ISLAND_SHAPE 0u\n\
         #define ISLAND_EXPANDED_SHAPE 5u\nstatic const uint2 island_vertices[] = {",
    );
    for p in shape.points() {
        write!(source, "uint2({}u,{}u),", p.x.to_bits(), p.y.to_bits()).unwrap();
    }
    source.push_str(concat!(
        "};\n",
        include_str!("../../../../../sdk/hlsl/island.hlsl"),
        "\nfloat4 material(IslandSurface s) {
            if (!((expanded_mask | alert_mask) & (1u << s.slot))) return 0;
            return float4((expanded_mask >> s.slot) & 1u, (alert_mask >> s.slot) & 1u, 0, 1) * s.mask;
        }
        float4 composite(float4 p : SV_Position) : SV_Target { return pixel(p); }"
    ));
    let theme = Theme {
        shader: Some(compile_composite(&source)?),
        expanded_shape: Some(shape),
        ..Default::default()
    };
    let mut d = Desktop::new(1.5, false)?;
    d.input(Input::Theme(Some(theme.clone().into())));
    d.input(Input::DockPosition(DockPosition::LeftCenter));
    let mut policy = PluginPolicy::default();
    policy.channels.insert(
        "alert".into(),
        ChannelPolicy::Alert {
            level: InterruptionLevel::Peek,
            enabled: true,
        },
    );
    d.input(Input::Configure("test".into(), policy));
    let views = ActivityViews {
        compact_leading: Some(View::text("42", TextStyle::Label)),
        minimal: Some(View::symbol("Clock")),
        ..Default::default()
    };
    let id = d.activity("timer", 1, views.clone());
    d.settle();
    let card = BlobId::Expanded(Anchor::Dock);
    let sample = |d: &mut Desktop| -> Result<_> {
        // Peek 只展示 1.5 秒，不能等到所有期限结束。
        for _ in 0..140 {
            d.advance(Duration::from_millis(8));
        }
        assert!(d.stage.is_settled());
        let image = d.capture(None)?;
        d.stage.set_theme_shader_active(d.gpu.has_theme_shader());
        let r = d.blob(card).contour.rect();
        let samples = [0.2, 0.8].map(|v| {
            let p = Point::new(r.midpoint().x, r.y + v * r.height);
            let color = d.pixel(&image, p);
            assert_eq!(d.stage.hit_test(p).is_some(), color[3] == 255);
            color
        });
        Ok((image, samples))
    };
    let peek_id = ActivityId::new("test", "peek");
    let alert = AlertSnapshot::new(peek_id.clone(), views);
    d.input(Input::Command(HostCommand::Alert(Box::new(alert))));
    let (peek, alert) = sample(&mut d)?;
    d.input(Input::Command(HostCommand::Dismiss(peek_id)));
    d.settle();
    let dock = BlobId::Anchor(Anchor::Dock);
    d.input(Input::Move(d.blob(dock).contour.center));
    let (readout, hover) = sample(&mut d)?;
    d.input(Input::OpenActivity(id, false));
    // 模拟设备恢复首帧：绘制后宿主才会通知核心重新启用多边形命中。
    d.stage.set_theme_shader_active(false);
    let (expanded, open) = sample(&mut d)?;
    let invalid = Theme {
        shader: Some(b"invalid".as_slice().into()),
        ..theme
    };
    d.input(Input::Theme(Some(invalid.into())));
    let (fallback, round) = sample(&mut d)?;
    assert!(!d.gpu.has_theme_shader());
    if let Some(dir) = std::env::var_os("ISLAND_EXPORT_THEME_FRAMES") {
        crate::export_frames(
            dir.into(),
            vec![
                ("side-peek", peek),
                ("side-hover", readout),
                ("side-expanded", expanded),
                ("side-fallback", fallback),
            ],
        )?;
    }
    assert_eq!(alert, [[0, 255, 255, 255]; 2]);
    assert_eq!(hover, [[0, 0, 255, 255]; 2]);
    assert_eq!(open, [[0; 4], [0, 0, 255, 255]]);
    assert_eq!(round[0][3], 255);
    Ok(())
}

#[test]
fn palette_fallback_and_material_preserve_ink() -> std::result::Result<(), crate::Error> {
    use island_core::theme::palette::{Appearance, Pair, Palette, Scheme};
    let mut d = Desktop::new(1.5, false)?;
    let decor = Color::rgb(0x104080);
    d.activity(
        "palette",
        1,
        ActivityViews {
            compact_leading: Some(View::text("08:18", TextStyle::Title)),
            background: Some(View::canvas(
                1.,
                1.,
                [CanvasOp::Rect {
                    rect: Rect::new(0., 0., 1., 1.),
                    corner: 0.,
                    color: decor.into(),
                }],
            )),
            ..Default::default()
        },
    );
    let fill = Color::rgb(0xf6f8fc);
    let on_fill = Color::rgb(0x10141c);
    let mut theme = Theme {
        appearance: Appearance::Light,
        palette: Some(Arc::new(Palette {
            light: Some(Scheme {
                surface: Pair { fill, on_fill },
                ..Default::default()
            }),
            ..Default::default()
        })),
        ..Default::default()
    };
    let render = |d: &mut Desktop, theme: &Theme| {
        d.input(Input::Theme(Some(Arc::new(theme.clone()))));
        d.settle();
        d.capture(None)
    };
    let solid = render(&mut d, &theme)?;
    let r = d.blob(BlobId::Anchor(Anchor::Dock)).contour.rect();
    let sample = Point::new(r.midpoint().x, r.y + 3.);
    assert_eq!(d.pixel(&solid, sample), bgra(fill));
    let pixels = solid.bgra.as_chunks::<4>().0;
    assert!(pixels.iter().all(|p| p[..3].iter().all(|&v| v <= p[3])));
    assert_eq!(d.gpu.pool[d.gpu.order[0]].last.unwrap().layers, 1);
    let counts = (d.gpu.presents, d.gpu.rasterizations);
    assert!(!d.advance(Duration::from_millis(250)));
    d.gpu.draw(&d.stage, None)?;
    assert_eq!((d.gpu.presents, d.gpu.rasterizations), counts);

    // 只有自定义轮廓或后处理也会生成着色器；没有材质时仍须使用根底色。
    theme.shader = Some(shader());
    assert!(render(&mut d, &theme)?.bgra == solid.bgra);
    theme.shader = Some(b"invalid shader".as_slice().into());
    let failed = render(&mut d, &theme)?;
    assert!(!d.gpu.has_theme_shader());
    assert_eq!(d.gpu.pool[d.gpu.order[0]].last.unwrap().layers, 1);
    assert!(solid.bgra == failed.bgra);

    // 用同一份字节码检查环境切换、背景只合成一次，以及透明材质不影响正文抗锯齿。
    theme.shader = Some(compile_composite(concat!(
        "#define ISLAND_THEME 1\n#define ISLAND_MATERIAL 1\n",
        include_str!("../../../../../sdk/hlsl/island.hlsl"),
        "\nfloat4 material(IslandSurface s) {
            if (!theme_light || any(s.base != theme_base)) return 0;
            if (theme_reduce_transparency) return s.base * s.mask;
            if (theme_high_contrast) return s.background * 0.5;
            return 0;
        }
        float4 composite(float4 p : SV_Position) : SV_Target {
            return pixel(p);
        }"
    ))?);
    let clear = render(&mut d, &theme)?;
    assert!(d.gpu.has_theme_shader());
    let ink = read_first_layer(&d)?;
    assert!(clear.bgra.as_chunks::<4>().0.contains(&bgra(on_fill)));
    for y in clear.top..clear.top + clear.height as i32 {
        for x in clear.left..clear.left + clear.width as i32 {
            assert_eq!(pixel(&clear, x, y), pixel(&ink, x, y));
        }
    }
    theme.high_contrast = true;
    let half = render(&mut d, &theme)?;
    assert_eq!(d.pixel(&half, sample), [64, 32, 8, 128]);
    theme.reduce_transparency = true;
    let opaque = render(&mut d, &theme)?;
    assert_eq!(d.pixel(&opaque, sample), bgra(fill));

    // 旧主题即使材质完全透明，宿主仍叠加原背景。
    let legacy = render(
        &mut d,
        &Theme {
            shader: theme.shader,
            ..Default::default()
        },
    )?;
    assert_eq!(d.pixel(&legacy, sample), bgra(decor));

    // 后处理可改写整帧，仍能直接读取正文和装饰两张切片。
    theme.shader = Some(shader());
    theme.passes = [solid_shader()?].into();
    let post = render(&mut d, &theme)?;
    assert_eq!(d.pixel(&post, sample), [0, 0, 2, 255]);
    if let Some(dir) = std::env::var_os("ISLAND_EXPORT_THEME_FRAMES") {
        crate::export_frames(
            dir.into(),
            vec![
                ("palette-legacy", legacy),
                ("palette-fallback", failed),
                ("palette-material", half),
                ("palette-clear", clear),
            ],
        )?;
    }
    Ok(())
}

#[test]
fn taskbar_shadows_fade_inside_the_slot_without_dimming_the_body() -> Result<()> {
    use island_core::{DockPosition, geometry::Taskbar};
    for scale in [1., 1.5] {
        let mut d = Desktop::new(scale, false)?;
        d.input(Input::Viewport(Viewport {
            work: Rect::new(0., 0., 952., 464.),
            ..VIEWPORT
        }));
        d.stage.set_taskbars(vec![Taskbar {
            bounds: Rect::new(0., 464., 952., 48.),
            left: 32.0..216.,
            right: 0.0..0.,
        }]);
        d.input(Input::DockPosition(DockPosition::TaskbarLeft));
        d.activity("timer", 1, ActivityViews::default());
        d.settle();
        let frame = d.capture(None)?;
        let x = (124. * scale) as i32;
        let y = (512. * scale) as i32;
        assert_eq!(pixel(&frame, x, y - 1)[3], 0);
        assert!(pixel(&frame, x, y - 5)[3] > 0);
        assert_eq!(
            pixel(&frame, (40. * scale) as i32, (480. * scale) as i32)[3],
            0
        );
        assert_eq!(pixel(&frame, x, (488. * scale) as i32)[3], 255);
    }
    Ok(())
}

#[test]
fn taskbar_clips_even_full_surface_post_processing_after_hover_and_remeasurement() -> Result<()> {
    use island_core::{DockPosition, geometry::Taskbar};
    let mut d = Desktop::new(1.5, false)?;
    let bounds = Rect::new(0., 488., 952., 24.);
    d.input(Input::Viewport(Viewport {
        work: Rect::new(0., 0., 952., bounds.y),
        ..VIEWPORT
    }));
    let mut theme = Theme {
        shader: Some(shader()),
        passes: [solid_shader()?].into(),
        hover_scale: Some(3.),
        ..Default::default()
    };
    theme.layout.capsule.compact_min_width = 96.;
    theme.layout.capsule.compact_height = 22.;
    d.input(Input::Theme(Some(theme.into())));
    d.input(Input::DockPosition(DockPosition::TaskbarRight));
    d.activity(
        "timer",
        1,
        ActivityViews {
            compact_leading: Some(View::text("A", TextStyle::Caption)),
            ..Default::default()
        },
    );
    for width in [136., 112., 136.] {
        d.stage.set_taskbars(vec![Taskbar {
            bounds,
            left: 0.0..0.,
            right: (700. - width)..700.,
        }]);
        d.settle();
        let slot = d.stage.taskbar_slot().unwrap();
        d.input(Input::Move(slot.midpoint()));
        d.settle();
        let frame = d.capture(None)?;
        let y = slot.midpoint().y;
        for (x, alpha) in [
            (slot.x - 1., 0),
            (slot.x + 1., 255),
            (slot.right() - 1., 255),
            (slot.right() + 1., 0),
        ] {
            assert_eq!(
                d.pixel(&frame, Point::new(x, y))[3],
                alpha,
                "{slot:?} at {x}"
            );
        }
        assert!(!d.advance(Duration::from_millis(100)));
    }
    // 展开体仍可覆盖工作区。空隙消失后，退回工作区的表面也不能盖住任务栏。
    d.open();
    d.settle();
    let slot = d.stage.taskbar_slot().unwrap();
    let card = d.blob(BlobId::Expanded(Anchor::Dock)).contour.center;
    let frame = d.capture(None)?;
    assert_eq!(d.pixel(&frame, card)[3], 255);
    assert_eq!(
        d.pixel(&frame, Point::new(slot.x - 1., slot.midpoint().y))[3],
        0
    );
    d.stage.set_taskbars(vec![]);
    d.settle();
    let frame = d.capture(None)?;
    let center = d.blob(BlobId::Anchor(Anchor::Dock)).contour.center;
    assert!(center.y < bounds.y);
    assert_eq!(d.pixel(&frame, center)[3], 255);
    assert_eq!(d.pixel(&frame, Point::new(center.x, bounds.y + 1.))[3], 0);
    Ok(())
}

#[test]
fn reused_content_exposes_only_the_current_slices_to_hlsl() -> Result<()> {
    let mut d = Desktop::new(1., false)?;
    d.settle();
    d.capture(None)?;
    let i = d.gpu.order[0];
    let theme = Arc::new(Theme {
        shader: Some(solid_shader()?),
        overlays: true,
        ..Default::default()
    });
    d.gpu.pipeline.set_theme(Some(&theme))?;
    let single = d.gpu.pool[i].last.unwrap();
    let mut double = single;
    double.layers = 2;
    for c in [double, single, Constants::menu(1.), single] {
        let gpu = &mut d.gpu.pipeline;
        let surface = &mut d.gpu.pool[i];
        if c.pass == Pass::Menu {
            // 切换主题和表面用途均允许复用同尺寸内容纹理，不能暴露上次的背景。
            surface.reset_theme();
            gpu.set_theme(Some(&theme))?;
        }
        surface.prepare(&gpu.device, &gpu.painter.dc, c.layers, 1., true)?;
        assert_eq!(surface.buffers.as_ref().unwrap().content_layers().count, 2);
        d.gpu.present_surface(i, &c)?;
        let back = d.gpu.pool[i]
            .buffers
            .as_ref()
            .unwrap()
            .readback
            .as_ref()
            .unwrap();
        assert_eq!(d.gpu.pipeline.readback(back)?.bgra[2], c.layers as u8);
    }
    Ok(())
}

#[test]
fn pooled_history_is_private_to_the_pass_and_members() -> Result<()> {
    let mut d = Desktop::new(1., false)?;
    d.activity("first", 1, ActivityViews::default());
    d.input(Input::Theme(Some(Arc::new(Theme {
        shader: Some(shader()),
        passes: vec![shader(); 3].into(),
        textures: [texture(&[2, 4, 8, 16]), texture(&[1, 3, 5, 7])].into(),
        history: true,
        overlays: true,
        ..Default::default()
    }))));
    d.settle();
    d.gpu.draw(&d.stage, None)?;
    let gpu = &d.gpu.pipeline;
    let s = &mut d.gpu.pool[d.gpu.order[0]];
    let buffers = s.buffers.as_mut().unwrap();
    let history = buffers.targets.history_texture().unwrap().clone();
    let frame = gpu.readback(&history)?.bgra;
    assert!(frame.iter().any(|&v| v != 0));
    let mut resources = [const { None }; 6];
    let mut sampler = [None];
    // SAFETY: 读取当前线程刚完成合成的上下文，输出槽覆盖 t0..t5 和 s0。
    unsafe {
        gpu.context.PSGetShaderResources(0, Some(&mut resources));
        gpu.context.PSGetSamplers(0, Some(&mut sampler));
    }
    assert!(resources.iter().all(Option::is_none) && sampler[0].is_none());

    for (pass, same) in [
        (Pass::Cluster, true),
        (Pass::Menu, false),
        (Pass::FocusRing, false),
        (Pass::Cluster, false),
    ] {
        let program = gpu.program(pass).unwrap();
        program.prepare(gpu, &mut buffers.targets, s.size, pass)?;
        assert_eq!(buffers.targets.history_texture(), Some(&history));
        let pixels = gpu.readback(&history)?.bgra;
        if same {
            assert_eq!(pixels, frame);
        } else {
            assert!(pixels.iter().all(|&v| v == 0));
        }
        // SAFETY: 用翻转前保存的等大 BGRA 副本模拟本次写入，下一次切换必须清空。
        unsafe {
            gpu.context
                .CopyResource(&history, buffers.readback.as_ref().unwrap())
        };
    }
    s.reset_members();
    let buffers = s.buffers.as_mut().unwrap();
    gpu.program(Pass::Cluster).unwrap().prepare(
        gpu,
        &mut buffers.targets,
        s.size,
        Pass::Cluster,
    )?;
    assert!(gpu.readback(&history)?.bgra.iter().all(|&v| v == 0));
    s.reset_theme();
    assert!(
        s.buffers
            .as_ref()
            .unwrap()
            .targets
            .history_texture()
            .is_none()
    );
    Ok(())
}

#[test]
fn rejected_pass_or_truncated_texture_disables_the_entire_program() -> Result<()> {
    let _apartment = Apartment::init()?;
    let mut gpu = Pipeline::new(TextLayouts::new()?, 1.)?;
    let valid = Theme {
        shader: Some(shader()),
        ..Default::default()
    };
    for theme in [
        Theme {
            passes: [b"invalid shader".as_slice().into()].into(),
            ..valid.clone()
        },
        Theme {
            textures: [texture(&[0; 3])].into(),
            ..valid.clone()
        },
    ] {
        gpu.set_theme(Some(&Arc::new(theme)))?;
        assert!(gpu.custom.is_none());
        gpu.set_theme(Some(&Arc::new(valid.clone())))?;
        assert!(gpu.program(Pass::Cluster).is_some());
        assert!(gpu.program(Pass::FocusRing).is_none() && gpu.program(Pass::Menu).is_none());
    }
    Ok(())
}
