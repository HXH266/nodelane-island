use super::*;
use island_core::{theme::Theme, view::DecodedImage};
use surface::Pass;

fn shader() -> Arc<[u8]> {
    include_bytes!(concat!(env!("OUT_DIR"), "/blob.ps.cso"))
        .as_slice()
        .into()
}

#[test]
#[ignore = "需要允许 DXGI 桌面复制的交互式会话，直接在主屏显卡上验证"]
fn desktop_texture_is_available_then_released_without_readback() -> Result<()> {
    let mut d = Desktop::new(1., false)?;
    let screen = crate::native::Display::on(crate::native::primary_monitor())?.rect;
    d.window.exclude_from_capture(true)?;
    d.gpu.capture = false;
    d.activity("backdrop", 1, ActivityViews::default());
    d.input(Input::Theme(Some(Arc::new(Theme {
        shader: Some(shader()),
        backdrop: true,
        ..Default::default()
    }))));
    d.settle();
    // 只核对 GPU 视图存在和释放，不读取或导出任何桌面像素。
    for _ in 0..2 {
        d.gpu.begin_backdrop(Some(screen), d.now);
        d.gpu.draw(&d.stage, None)?;
        if !d.gpu.finish_backdrop() {
            break;
        }
        // SAFETY: 仅在测试中用 DWM 模拟宿主的下一次合成节拍。
        unsafe { DwmFlush()? };
        d.now += Duration::from_millis(16);
    }
    let i = d.gpu.order[0];
    assert!(d.gpu.desktop_view(i).is_some());
    d.gpu.begin_backdrop(None, d.now);
    assert!(d.gpu.desktop_view(i).is_none());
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
    use windows::{Win32::Graphics::Direct3D::Fxc::D3DCompile, core::s};
    let source = b"Texture2DArray<float4> content : register(t0);
        float4 pixel() : SV_Target {
            uint w,h,n;
            content.GetDimensions(w,h,n);
            return float4(n/255.,0,0,1);
        }";
    let mut code = None;
    // SAFETY: 同步编译测试着色器，字节码在释放 blob 前复制到主题。
    unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            s!("layers"),
            None,
            None,
            s!("pixel"),
            s!("ps_5_0"),
            0,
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
