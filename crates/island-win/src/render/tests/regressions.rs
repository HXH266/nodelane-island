use super::*;
use island_core::{
    DockPosition,
    activity::{ExpandedSize, ExpandedViews},
    geometry::{Contour, Taskbar, smooth_min},
    scene::Frame,
    view::{DecodedImage, ImageFit, SymbolId},
};
use std::sync::Arc;

fn blank_anchor() -> ActivityViews {
    ActivityViews {
        compact_leading: Some(View::canvas(4., 4., vec![])),
        ..Default::default()
    }
}

#[test]
fn interrupted_expansion_keeps_each_swap_chain_at_one_screen_origin() -> Result<()> {
    for position in [
        DockPosition::TaskbarRight,
        DockPosition::LeftCenter,
        DockPosition::RightCenter,
        DockPosition::BottomCenter,
        DockPosition::TopCenter,
    ] {
        let mut d = Desktop::new(1.5, false)?;
        d.input(Input::Viewport(Viewport {
            monitor: Rect::new(0., 0., 952., 512.),
            work: Rect::new(0., 0., 952., 464.),
        }));
        d.stage.set_taskbars(vec![Taskbar {
            bounds: Rect::new(0., 464., 952., 48.),
            left: 0.0..400.,
            right: 500.0..952.,
        }]);
        d.input(Input::DockPosition(position));
        for (name, priority) in [("first", 3), ("middle", 2), ("last", 1)] {
            let mut views = blank_anchor();
            if name == "last" {
                views.expanded.size = ExpandedSize::Xl;
            }
            d.activity(name, priority, views);
        }
        d.settle();
        d.gpu.draw(&d.stage, None)?;
        let surface = &d.gpu.pool[d.gpu.order[0]];
        let initial = surface.size;
        let mut chain = surface.chain.clone();
        let mut origin = surface.offset;
        let mut replacements = 0;
        for tick in 0..90 {
            match tick {
                0 | 5 | 16 => {
                    let p = d
                        .stage
                        .segments(&BlobId::Anchor(Anchor::Dock))
                        .nth(if tick == 5 { 2 } else { 0 })
                        .unwrap()
                        .rect
                        .midpoint();
                    d.input(Input::Down(p, Gesture::Left));
                    d.input(Input::Up(p));
                }
                11 | 36 => d.input(Input::OutsideDown),
                _ => {}
            }
            if !d.advance(Duration::from_millis(24)) {
                continue;
            }
            d.gpu.draw(&d.stage, None)?;
            let s = &d.gpu.pool[d.gpu.order[0]];
            if chain == s.chain {
                assert_eq!(s.offset, origin, "{position:?} tick {tick}");
            } else {
                assert!(s.snapshot, "首帧必须和新原点一起提交");
                replacements += 1;
                chain = s.chain.clone();
                origin = s.offset;
            }
            let (x, y) = origin.unwrap();
            let r = d.stage.frame().clusters[0].bounds;
            assert!(x <= r.x * d.scale + 1. && y <= r.y * d.scale + 1.);
            assert!(x + s.size.0 as f32 >= r.right() * d.scale - 1.);
            assert!(y + s.size.1 as f32 >= r.bottom() * d.scale - 1.);
        }
        assert!(d.stage.is_settled());
        assert!(
            (2..=4).contains(&replacements),
            "{position:?}: {replacements}"
        );
        assert_eq!(d.gpu.pool[d.gpu.order[0]].size, initial);
        let commits = d.gpu.draw_commits;
        let frame = d.capture(None)?;
        assert_eq!(d.gpu.draw_commits, commits);
        let dock = d.blob(BlobId::Anchor(Anchor::Dock));
        assert_eq!(d.pixel(&frame, dock.contour.center)[3], 255);
    }
    Ok(())
}

#[test]
fn rescaling_an_opening_cluster_keeps_its_first_frame_visible() -> Result<()> {
    let mut d = Desktop::new(1.5, false)?;
    d.activity("single", 1, blank_anchor());
    d.settle();
    d.gpu.draw(&d.stage, None)?;
    d.open();
    for scale in [1.5, 1.25, 1.] {
        d.scale = scale;
        d.gpu.set_scale(scale);
        for first in [true, false] {
            assert!(d.advance(Duration::from_millis(16)));
            let frame = d.capture(None)?;
            let s = &d.gpu.pool[d.gpu.order[0]];
            assert_eq!(s.snapshot, first);
            let center = d.blob(BlobId::Expanded(Anchor::Dock)).contour.center;
            assert!(d.pixel(&frame, center)[3] > 0);
        }
    }
    Ok(())
}

#[test]
fn reduced_idle_and_compact_feedback_leave_a_black_rim_inside_the_stroke() -> Result<()> {
    for occupied in [false, true] {
        let mut d = Desktop::new(2., true)?;
        if occupied {
            d.activity("resident", 1, blank_anchor());
        }
        d.settle();
        let dock = BlobId::Anchor(Anchor::Dock);
        let rest = d.blob(dock).contour;
        let idle = d.capture(None)?;
        assert_eq!(d.pixel(&idle, rest.center), [0, 0, 0, 255]);
        d.input(Input::Move(rest.center));
        d.settle();
        let hover = d.capture(None)?;
        assert_eq!(d.blob(dock).contour, rest);
        assert_eq!(d.pixel(&hover, rest.center), [41, 41, 41, 255]);
        d.input(Input::Down(rest.center, Gesture::Left));
        d.settle();
        let pressed = d.capture(None)?;
        assert_eq!(d.blob(dock).contour, rest);
        assert_eq!(d.pixel(&pressed, rest.center), [56, 56, 56, 255]);
        let rim = Point::new(rest.center.x, rest.rect().y + 2.);
        assert_eq!(d.pixel(&pressed, rim), [0, 0, 0, 255]);
    }
    Ok(())
}

#[test]
fn seamless_segments_paint_one_concentric_surface_and_leave_the_seam_black() -> Result<()> {
    for scale in SCALES {
        let mut d = Desktop::new(scale, false)?;
        for (id, priority) in [("left", 2), ("right", 1)] {
            d.activity(
                id,
                priority,
                ActivityViews {
                    compact_leading: Some(View::canvas(40., 16., vec![])),
                    ..Default::default()
                },
            );
        }
        d.settle();
        let dock = BlobId::Anchor(Anchor::Dock);
        let contour = d.blob(dock).contour;
        let rects: Vec<_> = d.stage.segments(&dock).map(|s| s.rect).collect();
        assert_eq!(d.stage.frame().blobs.len(), 1);
        let [left, right] = rects.as_slice() else {
            panic!("two Segment frames expected")
        };
        let outer = contour.rect();
        assert_eq!(
            (
                left.x - outer.x,
                outer.right() - right.right(),
                right.x - left.right()
            ),
            (4., 4., 4.)
        );
        assert_eq!(
            (
                left.y - outer.y,
                outer.bottom() - left.bottom(),
                left.height
            ),
            (4., 4., 26.)
        );
        let seam = Point::new(left.right() + 2., left.midpoint().y);
        let idle = d.capture(None)?;
        for p in [left.midpoint(), seam, right.midpoint()] {
            assert_eq!(d.pixel(&idle, p), [0, 0, 0, 255]);
        }
        d.input(Input::Move(left.midpoint()));
        d.advance(Duration::from_millis(79));
        let pending = d.capture(None)?;
        assert_eq!(d.pixel(&pending, left.midpoint()), [0, 0, 0, 255]);
        d.settle();
        let hover = d.capture(None)?;
        let inner = Contour::new(*left, 13., 2.);
        for y in (outer.y * scale).ceil() as i32..(outer.bottom() * scale).floor() as i32 {
            for x in (outer.x * scale).ceil() as i32..(outer.right() * scale).floor() as i32 {
                let p = Point::new((x as f32 + 0.5) / scale, (y as f32 + 0.5) / scale);
                if contour.sdf(p) * scale < -3. && (inner.sdf(p) * scale).abs() > 1.5 {
                    let expected = if inner.sdf(p) < 0. { 41 } else { 0 };
                    let px = pixel(&hover, x, y);
                    assert!(
                        px[3] == 255 && px[..3].iter().all(|v| v.abs_diff(expected) <= 1),
                        "scale={scale}, pixel={p:?}, expected={expected}, BGRA={px:?}"
                    );
                }
            }
        }
        let surface_span = |image: &Pixels| {
            let y = (seam.y * scale).floor() as i32;
            let interior = ((outer.x + 2.) * scale).ceil() as i32
                ..((outer.right() - 2.) * scale).floor() as i32;
            let mut lit = interior.filter(|&x| pixel(image, x, y)[0] >= 8);
            let start = lit.next().expect("a visible hover surface");
            let mut end = start;
            for x in lit {
                assert_eq!(x, end + 1, "two separate highlights at scale={scale}");
                end = x;
            }
            assert!(pixel(image, (start + end) / 2, y)[0].abs_diff(41) <= 1);
            (start, end)
        };
        let initial = surface_span(&hover);
        let mut previous = initial;
        d.input(Input::Move(right.midpoint()));
        for _ in 0..2 {
            d.advance(Duration::from_millis(16));
            let span = surface_span(&d.capture(None)?);
            assert!(span.0 > previous.0 && span.1 > previous.1);
            assert!(span.0 < (right.x * scale).floor() as i32);
            assert!((span.1 - span.0).abs_diff(initial.1 - initial.0) <= 1);
            previous = span;
        }
        d.input(Input::Down(right.midpoint(), Gesture::Left));
        d.settle();
        let pressed = d.capture(None)?;
        assert_eq!(d.blob(dock).contour.rect(), outer);
        assert!((d.stage.segments(&dock).last().unwrap().scale - 0.96).abs() < 1e-5);
        assert_eq!(d.pixel(&pressed, left.midpoint()), [0, 0, 0, 255]);
        assert_eq!(d.pixel(&pressed, seam), [0, 0, 0, 255]);
        assert_eq!(d.pixel(&pressed, right.midpoint()), [56, 56, 56, 255]);
    }
    Ok(())
}

#[test]
fn normal_expanded_button_and_shadow() -> Result<()> {
    for scale in SCALES {
        let mut d = Desktop::new(scale, false)?;
        let mut views = blank_anchor();
        views.expanded.bottom =
            Some(View::button(View::text("Resume", TextStyle::Title)).frame(Some(120.), None));
        d.activity("playback", 1, views);
        d.settle();
        d.open();
        d.settle();
        let body = d.blob(BlobId::Expanded(Anchor::Dock)).contour.rect();
        let mut button = None;
        d.stage.draw_commands(|cmd| {
            if matches!(cmd.paint, Paint::Button(_)) {
                assert!(button.replace(cmd.rect).is_none());
            }
        });
        let button = button.expect("expanded button");
        let fill = Point::new(button.x + 10., button.midpoint().y);
        let rest = d.capture(None)?;
        assert_eq!(d.pixel(&rest, fill), [26, 26, 26, 255]);
        let x = (body.midpoint().x * scale) as i32;
        let bottom = (body.bottom() * scale).round() as i32;
        assert!((19..=22).contains(&pixel(&rest, x, bottom - 1)[0]));
        assert_eq!(pixel(&rest, x, bottom - 2), [0, 0, 0, 255]);
        assert!(pixel(&rest, x, bottom + 1)[3] > pixel(&rest, x, bottom + 12)[3]);
        d.input(Input::Move(button.midpoint()));
        d.settle();
        let hover = d.capture(None)?;
        assert_eq!(d.pixel(&hover, fill), [41, 41, 41, 255]);
    }
    Ok(())
}

#[test]
fn short_plain_text_clips_the_themed_line_to_its_frame() -> Result<()> {
    use island_core::theme::{Theme, Typography};
    let mut d = Desktop::new(2., false)?;
    let mut theme = Theme::default();
    Arc::make_mut(&mut theme.typography).insert(
        TextStyle::Label,
        Typography {
            font_size: Some(40.),
            line_height: Some(52.),
            ..Default::default()
        },
    );
    d.input(Input::Theme(Some(theme.into())));
    d.activity(
        "short",
        1,
        ActivityViews {
            compact_leading: Some(
                View::text_with("国", TextStyle::Label, Some(Color::rgb(0x00ff00)), None)
                    .frame(Some(52.), Some(8.)),
            ),
            ..Default::default()
        },
    );
    d.settle();
    let frame = d.capture(None)?;
    let mut rows = frame
        .bgra
        .as_chunks::<4>()
        .0
        .chunks_exact(frame.width as usize)
        .enumerate()
        .filter_map(|(i, row)| {
            row.iter()
                .any(|&[_, g, r, _]| g > r.saturating_add(20))
                .then_some(i)
        });
    let first = rows.next().expect("框内仍有字形");
    assert!(rows.next_back().unwrap() - first < 16);
    Ok(())
}

#[test]
fn default_button_maps_each_state_by_its_original_rgba_once() -> Result<()> {
    let mut d = Desktop::new(1., false)?;
    let red = Color::rgb(0xff0000);
    d.input(Input::Theme(Some(
        island_core::theme::Theme {
            colors: Arc::new(
                [
                    (Color::SURFACE_SUBTLE, red),
                    (red, Color::rgb(0x00ff00)),
                    (Color::TEXT_PRIMARY, Color::rgb(0x0000ff)),
                ]
                .into(),
            ),
            ..Default::default()
        }
        .into(),
    )));
    d.activity(
        "button",
        1,
        ActivityViews {
            compact_leading: Some(View::button(View::canvas(24., 16., vec![]))),
            ..Default::default()
        },
    );
    d.settle();
    let mut center = None;
    d.stage.draw_commands(|c| {
        if matches!(c.paint, Paint::Button(_)) {
            center = Some(c.rect.midpoint());
        }
    });
    let p = center.unwrap();
    let idle = d.capture(None)?;
    assert_eq!(d.pixel(&idle, p), bgra(red));
    d.input(Input::Move(p));
    d.settle();
    let hover = d.capture(None)?;
    assert_eq!(d.pixel(&hover, p), [41, 41, 41, 255]);
    Ok(())
}

#[test]
fn identically_keyed_buttons_in_neighboring_segments_receive_independent_feedback() -> Result<()> {
    let mut d = Desktop::new(1., false)?;
    let dock = BlobId::Anchor(Anchor::Dock);
    for name in ["left", "right"] {
        d.activity(
            name,
            1,
            ActivityViews {
                compact_leading: Some(View::button(View::canvas(24., 16., vec![])).key("action")),
                ..Default::default()
            },
        );
    }
    d.settle();
    let mut rects = Vec::new();
    d.stage.draw_commands(|c| {
        if matches!(c.paint, Paint::Button(_)) {
            rects.push(c.rect);
        }
    });
    assert_eq!(rects.len(), 2);
    let p = rects[0].midpoint();
    let other = rects[1].midpoint();
    let resting = d.capture(None)?;
    d.input(Input::Move(p));
    d.settle();
    let hovered = d.capture(None)?;
    assert!(d.pixel(&hovered, p)[0] > d.pixel(&resting, p)[0]);
    assert_eq!(d.pixel(&hovered, other), d.pixel(&resting, other));
    d.input(Input::Down(p, Gesture::Left));
    d.settle();
    let pressed = d.capture(None)?;
    assert!(d.pixel(&pressed, p)[0] > d.pixel(&hovered, p)[0]);
    assert_eq!(d.pixel(&pressed, other), d.pixel(&resting, other));
    d.input(Input::Up(p));
    assert!(!d.stage.arbiter().decision().any_expanded());
    let clicked = d.stage.hit_test(p).unwrap().owner.unwrap();
    assert!(
        d.stage
            .drain_events()
            .any(|e| matches!(e,island_core::stage::StageEvent::Click{owner,..} if owner==clicked))
    );
    assert_eq!(d.stage.segments(&dock).count(), 2);
    Ok(())
}

#[test]
fn blur_and_digit_primitive_errors_leave_the_context_reusable() -> Result<()> {
    use windows::Win32::{
        Foundation::{D2DERR_RECREATE_TARGET, E_FAIL, E_INVALIDARG},
        Graphics::Direct2D::{Common::*, D2D1_BITMAP_PROPERTIES1, ID2D1Bitmap1},
    };
    let mut d = Desktop::new(1., false)?;
    d.activity("shape", 1, blank_anchor());
    d.settle();
    d.capture(None)?;
    let bad = Paint::Image(
        Arc::new(DecodedImage {
            source_hash: 42,
            natural: (16, 16),
            width: 16,
            height: 16,
            opaque: false,
            bgra: Box::new([]),
        }),
        ImageFit::Stretch,
    );
    let s = &mut d.gpu.pool[d.gpu.order[0]];
    let layers = s.buffers.as_mut().unwrap().layers.as_mut().unwrap();
    let target = layers.target(0).clone();
    let local = s.offset.unwrap();
    let painter = &mut d.gpu.pipeline.painter;
    // SAFETY: Draw and finish on the fixture's owning context and inspect only its own target.
    unsafe {
        painter.dc.SetTarget(&target);
        for blur in [0., 2.] {
            painter.dc.BeginDraw();
            let mut attempted = false;
            d.stage.draw_commands(|cmd| {
                let rect = cmd.rect;
                let bad = island_core::DrawCommand {
                    paint: &bad,
                    blur,
                    digit_window: Some(rect),
                    ..cmd
                };
                let e = painter.command(bad, local, layers, 0).unwrap_err();
                assert_eq!(e.code(), E_INVALIDARG);
                attempted = true;
            });
            assert!(attempted);
            assert_eq!(painter.dc.GetTarget()?.cast::<ID2D1Bitmap1>()?, target);
            assert!(!painter.has_blur_input());
            painter.dc.EndDraw(None, None)?;
        }
        painter.dc.BeginDraw();
        // Put an unbalanced clip into D2D's deferred error state. Flush must fail
        // while the scratch bitmap is active and still restore the layer target.
        painter.dc.PopAxisAlignedClip();
        d.stage.draw_commands(|cmd| {
            assert!(
                painter
                    .command(
                        island_core::DrawCommand { blur: 2., ..cmd },
                        local,
                        layers,
                        0
                    )
                    .is_err()
            )
        });
        assert_eq!(painter.dc.GetTarget()?.cast::<ID2D1Bitmap1>()?, target);
        let _ = painter.dc.EndDraw(None, None);
        // The scratch source is valid. Restoring a bitmap without TARGET marks
        // this draw invalid only after the blur input can have been attached.
        let bad_target = painter.dc.CreateBitmap(
            D2D_SIZE_U {
                width: 8,
                height: 8,
            },
            None,
            0,
            &D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.,
                dpiY: 96.,
                ..Default::default()
            },
        )?;
        layers.targets[1] = Some(bad_target);
        painter.dc.SetTarget(&target);
        painter.dc.BeginDraw();
        d.stage.draw_commands(|cmd| {
            let rect = cmd.rect;
            assert!(
                painter
                    .command(
                        island_core::DrawCommand {
                            blur: 2.,
                            digit_window: Some(rect),
                            ..cmd
                        },
                        local,
                        layers,
                        1
                    )
                    .is_err()
            );
        });
        let _ = painter.dc.EndDraw(None, None);
        assert!(!painter.has_blur_input());
        painter.dc.SetTarget(&target);
        painter.dc.BeginDraw();
        painter.dc.Clear(None);
        painter.dc.EndDraw(None, None)?;
        painter.dc.SetTarget(None);
    }
    for device in [
        D2DERR_RECREATE_TARGET,
        DXGI_ERROR_DEVICE_REMOVED,
        DXGI_ERROR_DEVICE_RESET,
        DXGI_ERROR_DEVICE_HUNG,
    ] {
        for (paint, end) in [(E_FAIL, device), (device, E_FAIL)] {
            let err = finish_draw(Err(paint.into()), Err(end.into())).unwrap_err();
            assert_eq!(err.code(), device);
        }
    }
    Ok(())
}

#[test]
fn migration_draws_one_key_in_the_dock_cluster_and_keeps_other_segments_live() -> Result<()> {
    let mut d = Desktop::new(1.5, false)?;
    d.input(Input::Viewport(Viewport {
        monitor: Rect::new(0., 0., 952., 512.),
        work: Rect::new(0., 0., 952., 464.),
    }));
    d.stage.set_taskbars(vec![Taskbar {
        bounds: Rect::new(0., 464., 952., 48.),
        left: 0.0..400.,
        right: 600.0..952.,
    }]);
    d.input(Input::DockPosition(DockPosition::TaskbarLeft));
    let tile = |side: f32, color| {
        View::canvas(
            side,
            side,
            vec![CanvasOp::Rect {
                rect: Rect::new(0., 0., side, side),
                corner: 0.,
                color: Color::rgb(color).into(),
            }],
        )
        .key("tile")
    };
    let other = d.activity("parked", 1, blank_anchor());
    d.restore(vec![other.clone()], 0.77, 0.23);
    d.activity(
        "resident",
        3,
        ActivityViews {
            compact_leading: Some(tile(12., 0x00ff00)),
            ..Default::default()
        },
    );
    let moving = d.activity(
        "migrating",
        2,
        ActivityViews {
            compact_leading: Some(tile(12., 0xff0000)),
            expanded: ExpandedViews {
                leading: Some(tile(48., 0xff0000)),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    d.settle();
    let dock = BlobId::Anchor(Anchor::Dock);
    let expanded = BlobId::Expanded(Anchor::Dock);
    let park = BlobId::Anchor(d.stage.anchor_for(&other).unwrap());
    // 固定屏幕采样列，跟随实时单元中心取色会漏掉整条或单元的水平漂移。
    let edge = (d.stage.taskbar_slot().unwrap().x * d.scale).round() as i32;
    let green = d.stage.segments(&dock).next().unwrap().rect.midpoint().x;
    let x = ((green - 6.) * d.scale).round() as i32;
    let source = d
        .stage
        .segments(&dock)
        .find(|s| *s.owner == island_core::arbiter::Owner::Activity(moving.clone()))
        .unwrap()
        .rect
        .midpoint();
    d.input(Input::Down(source, Gesture::Left));
    d.input(Input::Up(source));
    let mut samples = 0;
    for _ in 0..150 {
        d.advance(Duration::from_millis(7));
        let frame = d.capture(None)?;
        let y = (d.blob(dock).contour.center.y * d.scale) as i32;
        assert!(pixel(&frame, edge, y)[3] >= 250);
        assert!(pixel(&frame, edge - 1, y)[3] < 128);
        // 抗锯齿可改变边缘覆盖率，首个绿色像素和内部实色不能换列。
        assert!(pixel(&frame, x - 1, y)[1] < 128 && pixel(&frame, x, y)[1] >= 128);
        assert_eq!(pixel(&frame, (green * d.scale) as i32, y), [0, 255, 0, 255]);
        if d.stage.is_settled() {
            break;
        }
        let mut ink = Vec::new();
        d.stage.draw_commands(|c| {
            if c.migrating
                && matches!(c.paint, Paint::Canvas(_))
                && c.owner == &island_core::arbiter::Owner::Activity(moving.clone())
            {
                ink.push(c.rect.midpoint());
            }
        });
        let [p] = ink.as_slice() else {
            assert!(ink.is_empty(), "duplicate migrating tile");
            continue;
        };
        if [dock, expanded]
            .iter()
            .any(|&id| d.blob(id).contour.sdf(*p) < -2.)
        {
            let red = d.pixel(&frame, *p);
            assert!(
                red[2] > 245 && red[1] < 5 && red[0] < 5,
                "lost migrating ink at {p:?}: {red:?}"
            );
            samples += 1;
        }
        assert_eq!(
            d.pixel(&frame, d.blob(park).contour.center),
            [0, 0, 0, 255],
            "migrating ink in unrelated cluster"
        );
    }
    assert!(samples >= 2);
    assert!(d.stage.is_settled());
    Ok(())
}

#[test]
fn reduced_migration_is_visible_at_the_two_fixed_endpoints_in_both_directions() -> Result<()> {
    let mut d = Desktop::new(1., true)?;
    let tile = |side| {
        View::canvas(
            side,
            side,
            vec![CanvasOp::Rect {
                rect: Rect::new(0., 0., side, side),
                corner: 0.,
                color: Color::rgb(0xff0000).into(),
            }],
        )
        .key("tile")
    };
    d.activity(
        "only",
        1,
        ActivityViews {
            compact_leading: Some(tile(12.)),
            expanded: ExpandedViews {
                center: Some(tile(32.)),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    d.settle();
    let ink = |d: &Desktop| {
        let mut sample = None;
        d.stage.draw_commands(|cmd| {
            if matches!(cmd.paint, Paint::Canvas(_)) {
                assert!(
                    sample
                        .replace((*cmd.blob, cmd.rect.midpoint(), cmd.opacity))
                        .is_none()
                );
            }
        });
        sample
    };
    for opening in [true, false] {
        let (source, start, _) = ink(&d).unwrap();
        if opening {
            d.open();
        } else {
            d.input(Input::OutsideDown);
        }
        let mut end = None;
        let mut sampled = [false; 2];
        for _ in 0..48 {
            d.advance(Duration::from_millis(8));
            let Some((blob, point, alpha)) = ink(&d) else {
                continue;
            };
            let arriving = blob != source;
            assert_eq!(
                point,
                if arriving {
                    *end.get_or_insert(point)
                } else {
                    start
                }
            );
            let seen = &mut sampled[usize::from(arriving)];
            if !*seen && (0.2..0.8).contains(&alpha) {
                let image = d.capture(None)?;
                let [blue, green, red, _] = d.pixel(&image, point);
                assert!(
                    blue < 4 && green < 4 && (f32::from(red) - 255. * alpha).abs() < 8.,
                    "opening={opening} at {point:?}: red={red} alpha={alpha}"
                );
                *seen = true;
            }
        }
        assert_eq!(sampled, [true, true]);
        d.settle();
        assert_eq!(Some(ink(&d).unwrap().1), end);
    }
    Ok(())
}

#[test]
fn text_replacement_matches_the_new_glyph_mask_at_every_pixel() -> Result<()> {
    use island_core::view::ContentTransition::{Fade, Numeric};
    for (effect, reduced) in [(Numeric, true), (Fade, true), (Fade, false)] {
        let mut d = Desktop::new(1.5, reduced)?;
        let views = |s, color| ActivityViews {
            compact_leading: Some(
                View::text_with(s, TextStyle::Metric, Some(Color::rgb(color)), Some(effect))
                    .key("value"),
            ),
            ..Default::default()
        };
        d.activity("value", 1, views("88", 0xff0000));
        d.settle();
        let before = d.capture(None)?;
        d.activity("value", 1, views("11", 0x00ff00));
        d.advance(Duration::from_millis(24));
        let during = d.capture(None)?;
        let mut alpha = None;
        d.stage.draw_commands(|c| {
            if let Paint::Text(run) = c.paint {
                assert_eq!(&*run.text.content, "11");
                assert_eq!((c.scale, c.blur), (1., 0.));
                assert!(alpha.replace(c.opacity).is_none());
            }
        });
        let alpha = alpha.unwrap();
        assert!((0.72..1.).contains(&alpha));
        d.settle();
        let after = d.capture(None)?;
        let bounds = |p: &Pixels| (p.left, p.top, p.width, p.height);
        assert_eq!(bounds(&before), bounds(&during));
        assert_eq!(bounds(&before), bounds(&after));
        let mut exclusive = [0; 2];
        for ((old, mid), new) in before
            .bgra
            .as_chunks::<4>()
            .0
            .iter()
            .zip(during.bgra.as_chunks::<4>().0)
            .zip(after.bgra.as_chunks::<4>().0)
        {
            let red = old[2].saturating_sub(old[0]);
            let green = new[1].saturating_sub(new[0]);
            // 旧字独有的笔画应完全消失；新字只变透明度，边缘也不能扩散。
            assert!(mid[2].abs_diff(mid[0]) <= 1);
            let visible = mid[1].saturating_sub(mid[0]);
            assert!((f32::from(visible) - f32::from(green) * alpha).abs() < 3.);
            if red > 32 && green == 0 {
                exclusive[0] += 1;
            } else if green > 32 && red == 0 {
                exclusive[1] += 1;
            }
        }
        assert!(exclusive.iter().all(|&n| n > 5));
    }
    Ok(())
}

#[test]
fn reduced_capsule_reflow_keeps_the_surviving_segment_ink_inside_its_mask() -> Result<()> {
    let mut d = Desktop::new(1., true)?;
    let side = 12.;
    let red = View::canvas(
        side,
        side,
        vec![CanvasOp::Rect {
            rect: Rect::new(0., 0., side, side),
            corner: 0.,
            color: Color::rgb(0xff0000).into(),
        }],
    )
    .key("stay");
    d.activity(
        "stay",
        1,
        ActivityViews {
            compact_leading: Some(red),
            ..Default::default()
        },
    );
    d.settle();
    let dock = BlobId::Anchor(Anchor::Dock);
    let ink = |d: &Desktop| {
        let mut at = None;
        d.stage.draw_commands(|c| {
            if matches!(c.paint, Paint::Canvas(_)) {
                at = Some(c.rect.midpoint());
            }
        });
        at.unwrap()
    };
    for growing in [true, false] {
        let start = ink(&d);
        if growing {
            d.activity(
                "wide",
                2,
                ActivityViews {
                    compact_leading: Some(View::progress(0.5, None)),
                    compact_trailing: Some(View::progress(0.8, None)),
                    ..Default::default()
                },
            );
        } else {
            d.input(Input::Command(HostCommand::End(ActivityId::new(
                "test", "wide",
            ))));
        }
        assert_eq!(ink(&d), start);
        for ms in [4, 12, 16, 24] {
            d.advance(Duration::from_millis(ms));
            let at = ink(&d);
            assert!(d.blob(dock).contour.sdf(at) < -5.);
            let image = d.capture(None)?;
            assert_eq!(d.pixel(&image, at), [0, 0, 255, 255]);
        }
        d.settle();
        assert!(start.distance(ink(&d)) > 40.);
    }
    Ok(())
}

#[test]
fn interrupting_a_font_migration_keeps_visible_ink_on_the_upper_silhouette() -> Result<()> {
    fn red_bounds(pixels: &Pixels) -> Option<Rect> {
        let mut bounds = None::<Rect>;
        for y in pixels.top..pixels.top + pixels.height as i32 {
            for x in pixels.left..pixels.left + pixels.width as i32 {
                let [blue, green, red, _] = pixel(pixels, x, y);
                if red > 32 && red > green.saturating_add(16) && blue < 12 {
                    let px = Rect::new(x as f32, y as f32, 1., 1.);
                    bounds = Some(bounds.map_or(px, |r| r.union(px)));
                }
            }
        }
        bounds
    }
    let mut d = Desktop::new(2., false)?;
    let text = |style| View::text_with("77", style, Some(Color::rgb(0xff0000)), None).key("clock");
    d.activity("sibling", 3, blank_anchor());
    let moving = d.activity(
        "clock",
        2,
        ActivityViews {
            compact_leading: Some(text(TextStyle::Metric)),
            expanded: ExpandedViews {
                center: Some(text(TextStyle::Kpi)),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    d.settle();
    let dock = BlobId::Anchor(Anchor::Dock);
    let expanded = BlobId::Expanded(Anchor::Dock);
    let owner = island_core::arbiter::Owner::Activity(moving);
    let slot = d
        .stage
        .segments(&dock)
        .find(|s| s.owner == &owner)
        .unwrap()
        .rect
        .midpoint();
    d.input(Input::Down(slot, Gesture::Left));
    d.input(Input::Up(slot));
    d.advance(Duration::from_millis(7));
    let ink = |d: &Desktop| {
        let mut ink = None;
        d.stage.draw_commands(|c| {
            if c.owner == &owner && matches!(c.paint, Paint::Text(_)) {
                assert!(
                    ink.replace((*c.blob, c.rect.midpoint(), c.scale, c.opacity))
                        .is_none()
                );
            }
        });
        ink
    };
    let (_, at, scale, _) = ink(&d).unwrap();
    assert!(
        scale < 0.8
            && [dock, expanded]
                .iter()
                .all(|&id| d.blob(id).contour.sdf(at) < 0.)
    );
    let before = d.capture(None)?;
    let original = red_bounds(&before).unwrap();
    d.input(Input::ReducedMotion(true));
    assert_eq!(ink(&d), Some((expanded, at, 1., 1.)));
    let immediate = d.capture(None)?;
    let frozen = red_bounds(&immediate).expect("the upper silhouette must show the source");
    for (old, new) in [
        (original.x, frozen.x),
        (original.y, frozen.y),
        (original.width, frozen.width),
        (original.height, frozen.height),
    ] {
        assert!(
            (old - new).abs() <= 2.,
            "interrupted type jumped: {original:?} to {frozen:?}"
        );
    }
    d.advance(Duration::from_millis(24));
    let faded = d.capture(None)?;
    let source = red_bounds(&faded)
        .expect("the source silhouette still clips the font at its frozen position");
    assert!(source.midpoint().distance(frozen.midpoint()) <= 2.);
    let mut sampled = false;
    for _ in 0..120 {
        d.advance(Duration::from_millis(4));
        if let Some((_, destination, _, alpha)) = ink(&d)
            && at.distance(destination) > 2.
            && (0.2..0.8).contains(&alpha)
        {
            let arrived = d.capture(None)?;
            let shown = red_bounds(&arrived)
                .expect("the destination ink must be inside its mask as it fades in");
            assert!(shown.midpoint().distance(source.midpoint()) > 10.);
            sampled = true;
            break;
        }
    }
    assert!(sampled);
    Ok(())
}

#[test]
fn reduced_drag_refreshes_stationary_text_even_if_the_crossing_frame_was_skipped() -> Result<()> {
    let mut d = Desktop::new(1.5, true)?;
    d.input(Input::ExpandOnHover(false));
    d.restore(vec![ActivityId::new("test", "moving")], 0.5, 0.7);
    let label = |color| ActivityViews {
        compact_leading: Some(View::text_with("MMMMM", TextStyle::Label, color, None)),
        ..Default::default()
    };
    let id = d.activity("moving", 1, label(None));
    d.activity("resident", 2, label(Some(Color::rgb(0xff0000))));
    d.settle();
    let from = d
        .blob(BlobId::Anchor(d.stage.anchor_for(&id).unwrap()))
        .contour
        .center;
    let dock = d.blob(BlobId::Anchor(Anchor::Dock)).contour.center;
    d.input(Input::Down(from, Gesture::Left));
    // 错开半行宽，实色前景没盖住的左半行也必须随避让一起消失、恢复。
    for (dy, visible) in [(39., true), (0., false), (39., true)] {
        d.input(Input::Move(Point::new(dock.x + 24., dock.y + dy)));
        d.settle();
        let image = d.capture(None)?;
        let pixels = image.bgra.as_chunks::<4>().0;
        assert_eq!(pixels.iter().any(|p| p[2] > 128 && p[1] < 32), visible);
    }
    Ok(())
}

#[test]
fn connected_deep_overlap_has_no_internal_hairline_in_expansion_and_drag() -> Result<()> {
    for expanded in [false, true] {
        let mut d = Desktop::new(2., false)?;
        d.activity("first", 2, blank_anchor());
        if !expanded {
            d.activity("second", 1, blank_anchor());
        }
        d.settle();
        let first = d
            .stage
            .segments(&BlobId::Anchor(Anchor::Dock))
            .next()
            .unwrap()
            .rect
            .midpoint();
        if expanded {
            d.open();
            d.advance(Duration::from_millis(22));
        } else {
            d.input(Input::Down(first, Gesture::Left));
            d.input(Input::Move(Point::new(480., 25.)));
            d.settle();
        }
        let p = d.capture(None)?;
        let frame = d.stage.frame();
        assert_eq!(
            frame.clusters.len(),
            1,
            "connected geometry remains in one cluster"
        );
        let c = &frame.clusters[0];
        assert_eq!(c.blobs().len(), 2);
        assert!(
            matches!(c.couplings(), [link] if link.k == 0.),
            "deep-overlap fixture must hit a connected, zero-radius fold: {:?}",
            c.couplings()
        );
        let surface = &d.gpu.pool[d.gpu.order[0]];
        assert_eq!(
            surface.last.unwrap().groups,
            1,
            "deep overlap of an active link"
        );
        let [a, b] = [
            frame.blobs[c.blobs()[0]].contour,
            frame.blobs[c.blobs()[1]].contour,
        ];
        let mut inside = 0;
        for y in p.top..p.top + p.height as i32 {
            for x in p.left..p.left + p.width as i32 {
                let sample = Point::new((x as f32 + 0.5) / d.scale, (y as f32 + 0.5) / d.scale);
                let (da, db) = (a.sdf(sample), b.sdf(sample));
                if da.min(db) < -2. && da.max(db).abs() < 0.22 {
                    assert_eq!(
                        pixel(&p, x, y),
                        [0, 0, 0, 255],
                        "internal outline at {sample:?} for expanded={expanded}"
                    );
                    inside += 1;
                }
            }
        }
        assert!(inside > 3, "fixture must sample the occluded stroke");

        d.input(Input::ReducedMotion(true));
        let separate = d.capture(None)?;
        let frame = d.stage.frame();
        assert!(frame.clusters.iter().all(|c| c.couplings().is_empty()));
        let [lower, upper] = frame.blobs.as_slice() else {
            panic!("both overlapping silhouettes survive the switch");
        };
        let mut visible_rim = 0;
        for y in separate.top..separate.top + separate.height as i32 {
            for x in separate.left..separate.left + separate.width as i32 {
                let at = Point::new((x as f32 + 0.5) / d.scale, (y as f32 + 0.5) / d.scale);
                if lower.contour.sdf(at) < -2.
                    && (-1.0..=0.).contains(&(upper.contour.sdf(at) * d.scale))
                    && pixel(&separate, x, y)[0] > 4
                {
                    visible_rim += 1;
                }
            }
        }
        assert!(
            visible_rim > 3,
            "lost the upper Blob's inset stroke, expanded={expanded}"
        );
    }
    Ok(())
}

#[test]
fn coincident_top_edges_in_a_short_work_area_show_only_the_upper_accent_stroke() -> Result<()> {
    use island_core::{
        activity::{AlertSnapshot, ChannelPolicy, InterruptionLevel},
        arbiter::PluginPolicy,
        theme::{
            Theme,
            palette::{Palette, Role, Scheme, SurfaceId, Usage},
        },
    };
    let mut d = Desktop::new(2., true)?;
    d.input(Input::Viewport(Viewport {
        monitor: Rect::new(0., 0., 952., 512.),
        // 仅容得下最小展开高度和上下留白，强制两条描边重合。
        work: Rect::new(0., 0., 952., 116.),
    }));
    let mut policy = PluginPolicy::default();
    policy.channels.insert(
        "urgent".into(),
        ChannelPolicy::Alert {
            level: InterruptionLevel::Prominent,
            enabled: true,
        },
    );
    d.input(Input::Configure("test".into(), policy));
    let mut alert = AlertSnapshot::new(ActivityId::new("test", "urgent"), ActivityViews::default());
    alert.channel = "urgent".into();
    alert.accent = Some(Color {
        role: Role::Adaptive,
        ..Color::rgba(0xff000040)
    });
    d.input(Input::Command(HostCommand::Alert(Box::new(alert))));
    for _ in 0..80 {
        d.advance(Duration::from_millis(8));
    }
    assert!(d.stage.is_settled());
    let anchor = d.blob(BlobId::Anchor(Anchor::Dock)).contour;
    let upper = d.blob(BlobId::Expanded(Anchor::Dock)).contour;
    assert_eq!(anchor.rect().y, upper.rect().y);
    assert!(d.stage.frame().clusters[0].couplings().is_empty());
    let top = Point::new(anchor.center.x, anchor.rect().y);
    let bottom = Point::new(upper.center.x, upper.rect().bottom() - 1. / d.scale);
    let raw = d.capture(None)?;
    assert!(d.pixel(&raw, top)[2].abs_diff(38) <= 2);
    assert!(d.pixel(&raw, bottom)[2].abs_diff(19) <= 2);

    // 色板将强调色改为不透明，上下描边仍各自保留 60% 和 30% 的强度。
    let mut dark = Scheme::default();
    dark.rules[SurfaceId::Root as usize][Usage::Stroke as usize].opaque = true;
    let palette = Palette {
        dark: Some(dark),
        ..Default::default()
    };
    let theme = Theme {
        palette: Some(palette.into()),
        ..Default::default()
    };
    d.input(Input::Theme(Some(theme.into())));
    d.advance(Duration::from_millis(8));
    assert!(d.stage.is_settled());
    let image = d.capture(None)?;
    let [blue, green, red, alpha] = d.pixel(&image, top);
    assert!(blue < 4 && green < 4 && red.abs_diff(153) <= 2 && alpha == 255);
    assert!(d.pixel(&image, bottom)[2].abs_diff(77) <= 2);
    Ok(())
}

#[test]
fn bridge_blends_prominent_stroke_and_opacity_with_the_same_smooth_min_weight() -> Result<()> {
    let mut d = Desktop::new(2., false)?;
    d.activity("first", 1, blank_anchor());
    d.settle();
    d.open();
    d.settle();
    d.capture(None)?;
    let base = d.stage.frame();
    let mut frame = Frame {
        blobs: base.blobs.clone(),
        clusters: base.clusters.clone(),
    };
    let c = &frame.clusters[0];
    let [edge] = c.couplings() else {
        panic!("one attached bridge expected")
    };
    let ids = [c.blobs()[edge.a as usize], c.blobs()[edge.b as usize]];
    let x = 476.;
    let y = 75.;
    for (i, &j) in ids.iter().enumerate() {
        let b = &mut frame.blobs[j];
        b.contour = Contour::new(
            Rect::new(x + if i == 0 { -37. } else { 3. }, y - 17., 34., 34.),
            17.,
            2.,
        );
        b.stroke = if i == 0 {
            Color::TEXT_PRIMARY
        } else {
            Color::rgb(0xff0000)
        };
        b.stroke_alpha = (0.60, 0.60);
        b.shadows.key.opacity = 0.;
        b.shadows.contact.opacity = 0.;
    }
    let index = d.gpu.order[0];
    let origin = d.gpu.pool[index].offset.unwrap();
    for opacity in [[1., 1.], [0.2, 0.8]] {
        for (&j, a) in ids.iter().zip(opacity) {
            frame.blobs[j].opacity = a;
        }
        let constants = Constants::from_cluster(&frame, c, d.scale, origin, &d.stage);
        d.gpu.paint(&d.stage, 0, index, &constants, origin, None)?;
        let image = d.gpu.capture(d.extent)?;
        assert!(
            image
                .bgra
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| p[..3].iter().all(|&v| v <= p[3])),
            "premultiplied BGRA"
        );
        for sx in [-0.75, 0.25, 0.75] {
            let px = ((x + sx) * d.scale).floor() as i32;
            let py = (y * d.scale).floor() as i32;
            let sample = Point::new((px as f32 + 0.5) / d.scale, (py as f32 + 0.5) / d.scale);
            let [da, db] = ids.map(|j| frame.blobs[j].contour.sdf(sample));
            assert!(da > 0. && db > 0. && smooth_min(da, db, edge.k) < -1.);
            let h = (0.5 + 0.5 * (db - da) / edge.k).clamp(0., 1.);
            let blend = (opacity[0] * h + opacity[1] * (1. - h)) * 255.;
            assert!(
                (f32::from(pixel(&image, px, py)[3]) - blend).abs() < 4.,
                "opacity at h={h}"
            );
            if opacity[0] == 1. {
                let mut mixed = false;
                for py in (y * d.scale) as i32 - 45..(y * d.scale) as i32 {
                    let p = pixel(&image, px, py);
                    if p[2] > 30 {
                        assert!(
                            (0.25..0.75).contains(&(f32::from(p[0]) / f32::from(p[2]))),
                            "abrupt nearest-Blob stroke {p:?}"
                        );
                        mixed = true;
                    }
                }
                assert!(mixed, "bridge rim must cross the probe column");
            }
        }
    }
    Ok(())
}

#[test]
fn settled_clusters_release_excess_idle_surfaces() -> Result<()> {
    let mut d = Desktop::new(1., false)?;
    let mut ids = Vec::new();
    for i in 0..8 {
        let name = i.to_string();
        let id = ActivityId::new("test", &name);
        d.restore(
            vec![id.clone()],
            0.15 + (i % 3) as f32 * 0.35,
            0.28 + (i / 3) as f32 * 0.27,
        );
        d.activity(&name, 1, ActivityViews::default());
        ids.push(id);
    }
    d.settle();
    d.capture(None)?;
    assert!(d.gpu.order.len() > 5);
    for id in ids {
        d.input(Input::Command(HostCommand::End(id)));
    }
    d.settle();
    d.capture(None)?;
    assert_eq!(d.gpu.order.len(), 1);
    assert!(d.gpu.pool.len() - d.gpu.order.len() <= 1);
    for (index, surface) in d.gpu.pool.iter().enumerate() {
        if !d.gpu.order.contains(&index) {
            assert!(surface.size.0 * surface.size.1 <= 256 * 1024);
        }
        assert!(
            surface
                .buffers
                .as_ref()
                .unwrap()
                .content_layers()
                .scratch
                .get()
                .is_none()
        );
    }
    Ok(())
}

#[test]
fn expanded_stats_stay_inside_the_safe_margin_around_the_bottom_corners() -> Result<()> {
    for detached in [false, true] {
        let mut d = Desktop::new(1.5, false)?;
        d.activity("first", 1, ActivityViews::default());
        let anchor = if detached {
            let id = d.activity("second", 2, ActivityViews::default());
            d.restore(vec![id.clone()], 0.65, 0.48);
            d.stage.anchor_for(&id).unwrap()
        } else {
            Anchor::Dock
        };
        d.settle();
        let center = d.blob(BlobId::Anchor(anchor)).contour.center;
        d.input(Input::Down(center, Gesture::Left));
        d.input(Input::Up(center));
        d.settle();
        let rect = d.blob(BlobId::Expanded(anchor)).contour.rect();
        let plain = d.capture(None)?;
        let overlay = d.capture(Some(&Stats {
            frame: 42,
            interval_ms: 6.9,
            fps: 144.,
            dropped: 8,
            ..Default::default()
        }))?;
        let glyph_width = |c: char| {
            d.gpu
                .layouts
                .measure(c.encode_utf8(&mut [0; 4]), TextStyle::Caption, f32::MAX, 1)
                .width
        };
        let start = rect.x + 24.;
        let last = start
            + "#42  6.9ms  144fps  est. miss "
                .chars()
                .map(glyph_width)
                .sum::<f32>();
        let first_end = start + glyph_width('#');
        let last_end = last + glyph_width('8');
        let (mut first_ink, mut last_ink) = (0, 0);
        for y in plain.top..plain.top + plain.height as i32 {
            for x in plain.left..plain.left + plain.width as i32 {
                if pixel(&plain, x, y) != pixel(&overlay, x, y) {
                    let p = Point::new((x as f32 + 0.5) / d.scale, (y as f32 + 0.5) / d.scale);
                    assert!(
                        p.x >= start - 1.
                            && p.x <= rect.right() - 24. + 1.
                            && p.y
                                >= rect.bottom()
                                    - 6.
                                    - TextStyle::Caption.metrics().line_height
                                    - 1.
                            && p.y <= rect.bottom() - 6. + 1.,
                        "stats escaped the Expanded insets at {p:?}, detached={detached}"
                    );
                    first_ink += usize::from(p.x < first_end);
                    last_ink += usize::from(p.x >= last && p.x <= last_end);
                }
            }
        }
        assert!(
            first_ink > 5 && last_ink > 5,
            "missing caption prefix/suffix: {first_ink}/{last_ink}, detached={detached}"
        );
    }
    Ok(())
}

#[test]
fn shaped_numeric_width_tolerates_padding_round_trip_and_icons_use_their_glyph_baseline()
-> Result<()> {
    let _com = Apartment::init()?;
    let layouts = TextLayouts::new()?;
    let run = "07:59";
    let style = TextStyle::Kpi;
    let natural = layouts.measure(run, style, f32::MAX, 1).width;
    assert!(
        layouts
            .measure_cells(run, style, natural - 0.0005)
            .is_some()
    );
    assert!(layouts.measure_cells(run, style, natural - 0.02).is_none());
    let (close, _) = layouts.layout(run, text::Face::text(style), natural - 0.0005, 1)?;
    let mut lines = [DWRITE_LINE_METRICS::default(); 3];
    let mut count = 0;
    let (zh, size) = layouts.layout("字形换行测试", text::Face::text(TextStyle::Label), 29., 3)?;
    let timer = SymbolId::parse("Timer").unwrap().glyph();
    let glyph = timer.encode_utf16(&mut [0; 2]).to_vec();
    let (icon, _) = layouts.layout(&timer.to_string(), text::Face::Icon(18.), f32::MAX, 1)?;
    // SAFETY: 用当前系统的图标字体和实际码位独立排版，核对 18 DIP 内的居中基线。
    unsafe {
        close.GetLineMetrics(Some(&mut lines), &mut count)?;
        assert!(!lines[0].isTrimmed.as_bool());
        zh.GetLineMetrics(Some(&mut lines), &mut count)?;
        assert_eq!(count, 3);
        assert_eq!(size.height, 3. * TextStyle::Label.metrics().line_height);
        assert!(lines.iter().all(|l| l.length > 0 && !l.isTrimmed.as_bool()));
        let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let format = factory.CreateTextFormat(
            &windows::core::HSTRING::from(crate::native::FONTS.symbol),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            18.,
            w!("en-US"),
        )?;
        let reference = factory.CreateTextLayout(&glyph, &format, 100., 100.)?;
        reference.GetLineMetrics(Some(&mut lines), &mut count)?;
        let expected = lines[0].baseline + (18. - lines[0].height) * 0.5;
        icon.GetLineMetrics(Some(&mut lines), &mut count)?;
        assert!(
            (lines[0].baseline - expected).abs() < 0.01,
            "icon baseline {} vs {expected}",
            lines[0].baseline
        );
    }
    Ok(())
}

#[test]
fn chinese_fallback_has_the_same_glyph_ink_as_explicit_yahei_ui() -> Result<()> {
    let mut d = Desktop::new(2., false)?;
    d.activity(
        "first",
        1,
        ActivityViews {
            compact_leading: Some(View::text("窗形", TextStyle::Subtitle)),
            ..Default::default()
        },
    );
    d.settle();
    d.capture(None)?;
    let natural = paint_first_layer(&mut d, |c| matches!(c.paint, Paint::Text(_)))?;
    let mut width = None;
    d.stage.draw_commands(|c| {
        if matches!(c.paint, Paint::Text(_)) {
            width = Some(c.layout_size.width);
        }
    });
    let (layout, _) = d.gpu.layouts.layout(
        "窗形",
        text::Face::text(TextStyle::Subtitle),
        width.unwrap(),
        1,
    )?;
    // SAFETY: Both Chinese characters are single UTF-16 units in this cached layout.
    unsafe {
        layout.SetFontFamilyName(
            w!("Microsoft YaHei UI"),
            DWRITE_TEXT_RANGE {
                startPosition: 0,
                length: 2,
            },
        )?;
    }
    let reference = paint_first_layer(&mut d, |c| matches!(c.paint, Paint::Text(_)))?;
    assert!(
        reference
            .bgra
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] > 120)
            .count()
            > 20
    );
    assert!(
        natural.bgra == reference.bgra,
        "fallback ink differs from Microsoft YaHei UI"
    );
    Ok(())
}

#[test]
fn canvas_scroll_wraps_and_clips_both_axes() -> std::result::Result<(), crate::Error> {
    use island_core::view::{Canvas, CanvasScroll, ViewKind};
    let blue = Color::rgb(0x0a84ff);
    let tile = |vertical| {
        View::new(ViewKind::Canvas(Canvas {
            width: 48.,
            height: 16.,
            ops: [
                CanvasOp::Rect {
                    rect: Rect::new(0., 0., 48., 16.),
                    corner: 0.,
                    color: blue.into(),
                },
                CanvasOp::Rect {
                    rect: Rect::new(2., 1., 8., 4.),
                    corner: 0.,
                    color: Color::TEXT_PRIMARY.into(),
                },
            ]
            .into(),
            scroll: Some(CanvasScroll {
                vertical,
                period_ms: 2000_u16.try_into().unwrap(),
            }),
            instant: false,
            hover: false,
            generation: 0,
        }))
    };
    for scale in SCALES {
        let mut d = Desktop::new(scale, true)?;
        d.activity(
            "scroll",
            1,
            ActivityViews {
                compact_leading: Some(tile(false)),
                compact_trailing: Some(tile(true)),
                ..Default::default()
            },
        );
        d.settle();
        let before = d.capture(None)?;
        let mut bounds = [Rect::default(); 2];
        d.stage.draw_commands(|c| {
            if let Paint::Canvas(canvas) = c.paint {
                bounds[usize::from(canvas.scroll.unwrap().vertical)] = c.rect;
            }
        });
        d.input(Input::ReducedMotion(false));
        d.advance(Duration::from_millis(625));
        let during = d.capture(None)?;
        for (vertical, r) in [(false, bounds[0]), (true, bounds[1])] {
            let at = |img, x, y| d.pixel(img, Point::new(r.x + x, r.y + y));
            assert_eq!(at(&before, 6., 3.), bgra(Color::TEXT_PRIMARY));
            assert_eq!(at(&during, 6., 3.), bgra(blue));
            let (x, y) = if vertical { (6., 8.) } else { (21., 3.) };
            assert_eq!(at(&during, x, y), bgra(Color::TEXT_PRIMARY));
            let (x, y) = if vertical { (24., 5.) } else { (15., 8.) };
            assert_eq!(at(&during, x, y), bgra(blue), "{scale} {vertical}");
            let (x, y) = if vertical { (24., -2.) } else { (-2., 8.) };
            assert_eq!(at(&during, x, y), bgra(Color::ISLAND_BG));
        }
        d.advance(Duration::from_millis(1375));
        let after = d.capture(None)?;
        assert!(before.bgra == after.bgra, "画布回卷后须逐像素复原");
        if let Some(dir) = std::env::var_os("ISLAND_EXPORT_CANVAS_FRAMES") {
            crate::export_frames(
                std::path::Path::new(&dir).join(format!("{}dpi", (96. * scale) as u32)),
                vec![
                    ("canvas-static", before),
                    ("canvas-scroll", during),
                    ("canvas-wrap", after),
                ],
            )?;
        }
    }
    Ok(())
}

#[test]
fn dead_image_and_path_sources_are_collected_without_uploading_another_asset() -> Result<()> {
    use island_core::view::Canvas;
    let mut d = Desktop::new(1., false)?;
    d.activity("source", 1, blank_anchor());
    d.settle();
    d.capture(None)?;
    {
        let source = Arc::new(DecodedImage {
            source_hash: 119,
            natural: (1, 1),
            width: 1,
            height: 1,
            opaque: true,
            bgra: Box::new([0, 0, 255, 255]),
        });
        let points: Arc<[(f32, f32)]> = Arc::from([(0., 0.), (3., 0.), (3., 3.)]);
        let paints = [
            Paint::Image(source, ImageFit::Stretch),
            Paint::Canvas(Canvas {
                width: 4.,
                height: 4.,
                scroll: None,
                instant: false,
                hover: false,
                generation: 0,
                ops: Arc::from([CanvasOp::Path {
                    points,
                    width: 1.,
                    closed: true,
                    fill: true,
                    color: Color::TEXT_PRIMARY.into(),
                }]),
            }),
        ];
        let s = &d.gpu.pool[d.gpu.order[0]];
        let layers = s.buffers.as_ref().unwrap().content_layers();
        let painter = &mut d.gpu.pipeline.painter;
        let origin = s.offset.unwrap();
        // SAFETY: Both test sources stay live during a balanced D2D draw.
        unsafe {
            painter.dc.SetTarget(layers.target(0));
            painter.dc.BeginDraw();
            let mut result = Ok(());
            for paint in &paints {
                d.stage.draw_commands(|cmd| {
                    if result.is_ok() {
                        result = painter.command(
                            island_core::DrawCommand { paint, ..cmd },
                            origin,
                            layers,
                            0,
                        );
                    }
                });
            }
            painter.dc.EndDraw(None, None)?;
            painter.dc.SetTarget(None);
            result?;
        }
        assert_eq!(painter.cache_counts(), (1, 1));
    }
    for _ in 0..1024 {
        d.gpu.draw(&d.stage, None)?;
    }
    assert_eq!(d.gpu.pipeline.painter.cache_counts(), (0, 0));
    assert!(!d.gpu.pipeline.painter.has_image_binding());
    Ok(())
}
