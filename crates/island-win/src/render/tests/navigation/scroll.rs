use super::*;
use island_core::{activity::ExpandedSize, view::ViewKind};

const STYLE: TextStyle = TextStyle::Subtitle;

fn reader(text: &str, key: &str) -> ActivityViews {
    let body = View::new(ViewKind::ScrollText {
        content: text.into(),
        style: STYLE,
        color: None,
        generation: 1,
    });
    ActivityViews {
        compact_leading: Some(View::text("阅读", TextStyle::Label)),
        expanded: ExpandedViews {
            size: ExpandedSize::Xl,
            center: Some(View::text("海边的早晨", TextStyle::Title)),
            bottom: Some(body.key(key)),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn body(d: &Desktop) -> (Rect, f32, usize, usize) {
    let mut result = None;
    d.stage.draw_commands(|c| {
        if let Paint::ScrollText(run) = c.paint
            && c.interactive
        {
            let rows = d.gpu.layouts.scroll_rows(run).unwrap();
            let h = run.style.line_height();
            let first = (c.scroll_y / h) as usize;
            let last = ((c.scroll_y + c.layout_size.height) / h).ceil() as usize;
            assert!(rows.len() <= 32);
            for i in first..last.min(run.lines.len()) {
                assert!(rows.iter().any(|&(index, _)| index == i), "missing row {i}");
            }
            result = Some((c.rect, c.scroll_y, run.lines.len(), run.lines[first]));
        }
    });
    result.unwrap()
}

#[test]
fn transient_theme_reflows_live_text_and_restores_the_original_pixels() -> TestResult {
    let mut d = Desktop::new(1.5, false)?;
    let mut t = TransientSnapshot::new(
        ActivityId::new("test", "reader"),
        reader(&"一行正文 Long text ".repeat(20), "body"),
    );
    t.initial = TransientStart::Expanded(1);
    let origin = Rect::new(476., 60., 0., 0.);
    let mut main = publish_transient(&mut d, t, origin);
    d.settle();
    let before = d.capture(None)?;
    let original = body(&d);
    let theme = island_core::theme::Theme {
        font: Some("Segoe UI".into()),
        font_scale: Some(1.5),
        font_weight: Some(700),
        expanded_radius: Some(12.),
        ..Default::default()
    };
    main.handle(Input::Theme(Some(theme.into())), d.now);
    assert!(main.sync_transient(&mut d.stage, origin, d.now));
    d.settle();
    assert_eq!(d.stage.frame().blobs[0].contour.blob.radius, 12.);
    assert!(body(&d).2 > original.2);
    assert!(d.capture(None)?.bgra != before.bgra);
    main.handle(Input::Theme(None), d.now);
    assert!(main.sync_transient(&mut d.stage, origin, d.now));
    d.settle();
    assert_eq!(body(&d), original);
    assert!(d.capture(None)?.bgra == before.bgra);
    assert_idle(&mut d)?;
    Ok(())
}

#[test]
fn editor_hides_cached_reading_text_only_while_the_native_window_is_active() -> TestResult {
    let mut d = Desktop::new(1., false)?;
    let mut note = reader("", "note");
    let view = note.expanded.bottom.as_mut().unwrap();
    view.common.opacity = 0.3;
    view.kind = ViewKind::TextEditor {
        content: "原文".into(),
        placeholder: "输入".into(),
        options: Default::default(),
        generation: 1,
    };
    d.activity("note", 1, note);
    d.settle();
    d.open();
    d.settle();
    // 只回读宿主层。原生子窗半透明时，下面不能再有阅读态的字形或占位提示。
    let r = body(&d).0;
    let brightest = |d: &mut Desktop| -> Result<u8> {
        let image = d.capture(None)?;
        let mut peak = 0;
        for y in r.y.ceil() as i32..r.bottom().floor() as i32 {
            for x in r.x.ceil() as i32..r.right().floor() as i32 {
                peak = peak.max(pixel(&image, x, y)[0]);
            }
        }
        Ok(peak)
    };
    let reading = brightest(&mut d)?;
    assert!(reading > 0);
    d.input(Input::Down(r.midpoint(), Gesture::Left));
    d.input(Input::Up(r.midpoint()));
    d.settle();
    assert!(d.stage.editing());
    assert_eq!(brightest(&mut d)?, 0);
    d.input(Input::CancelInteraction);
    d.settle();
    assert_eq!(brightest(&mut d)?, reading);
    Ok(())
}

#[test]
fn transient_root_scroll_text_fades_in_above_the_anchor_before_settling() -> TestResult {
    let mut d = Desktop::new(1.5, false)?;
    let mut t = TransientSnapshot::new(ActivityId::new("test", "reader"), ActivityViews::default());
    t.initial = TransientStart::Expanded(1);
    let text = "海边的早晨\n沿着海岸线向北，灯塔的白墙刚刚被晨光照亮。\n海浪漫过礁石，远处的渔船正缓缓入港。\n\n";
    t.root = Some(Box::new(TransientRoot {
        view: reader(&text.repeat(5), "body").expanded.bottom.unwrap(),
        width: Extent::Dip(480.),
        height: Extent::Fit,
        min: Size::default(),
        max: Size::new(VIEWPORT.work.width, VIEWPORT.work.height),
    }));
    let origin = Rect::new(476., 280., 0., 0.);
    publish_transient(&mut d, t, origin);
    // 形变时正文已实际写入像素，不能等最后一帧才跳出。
    let mut visible = false;
    while d.advance(Duration::from_millis(7)) {
        d.stage.draw_commands(|c| {
            visible |= matches!(c.paint, Paint::ScrollText(_)) && (0.5..0.95).contains(&c.opacity);
        });
        if visible {
            break;
        }
    }
    assert!(visible && !d.stage.is_settled());
    let during = d.capture(None)?;
    let pixels = during.bgra.as_chunks::<4>().0;
    assert!(pixels.iter().filter(|p| p[1] > 50).count() > 100);
    d.settle();
    let settled = d.capture(None)?;
    let card = d.blob(BlobId::Expanded(Anchor::Dock)).contour.rect();
    assert_eq!((card.y, card.bottom()), (8., origin.y - 12.));
    assert_eq!(body(&d).0.y, card.y + 20.);
    export_dpi(
        "ISLAND_EXPORT_TRANSIENT_FRAMES",
        d.scale,
        vec![("scroll-entering", during), ("scroll", settled)],
    )
}

#[test]
fn scroll_text_transient_keeps_static_pixels_during_hover_and_wheel() -> TestResult {
    let mut d = Desktop::new(1.25, false)?;
    let mut views = reader(&"沿海岸线前行\n".repeat(24), "article");
    views.expanded.trailing = Some(View::button(View::symbol("Copy")));
    let article = TransientSnapshot::new(ActivityId::new("test", "reading"), views);
    // 故意传入半像素点，覆盖非整数缩放下取整与亚像素采样之间的跳变。
    let origin = Rect::new(600.5 / d.scale, 160.5 / d.scale, 0., 0.);
    publish_transient(&mut d, article, origin);
    d.settle();
    d.open();
    d.settle();
    let mut button = None;
    let mut title = None;
    d.stage.draw_commands(|c| match c.paint {
        Paint::Button(_) => button = Some(c.rect.midpoint()),
        Paint::Text(_) => title = Some(c.rect),
        _ => {}
    });
    let rect = body(&d).0;
    let before = d.capture(None)?;
    let commits = d.gpu.draw_commits;
    for (input, fixed) in [
        (Input::Move(button.unwrap()), rect),
        (
            Input::Wheel {
                point: rect.midpoint(),
                delta: -120,
            },
            title.unwrap(),
        ),
    ] {
        d.input(input);
        assert!(d.advance(Duration::from_millis(90)));
        assert!(!d.stage.is_settled());
        let moving = d.capture(None)?;
        for y in (fixed.y * d.scale).ceil() as i32..(fixed.bottom() * d.scale).floor() as i32 {
            for x in (fixed.x * d.scale).ceil() as i32..(fixed.right() * d.scale).floor() as i32 {
                assert_eq!(pixel(&moving, x, y), pixel(&before, x, y), "({x}, {y})");
            }
        }
        assert_eq!(d.gpu.draw_commits, commits);
        d.settle();
        d.gpu.draw(&d.stage, None)?;
    }
    assert!(body(&d).1 > 0.);
    assert_idle(&mut d)?;
    Ok(())
}

#[test]
fn scroll_text_narrow_paragraph_restores_its_byte_after_switch_and_rebuild() -> TestResult {
    let mut d = Desktop::new(1.5, false)?;
    let area = Rect::new(0., 0., 320., 512.);
    d.input(Input::Viewport(Viewport {
        monitor: area,
        work: area,
    }));
    let text = "English_中文标识符_cafe\u{301}👩‍💻🌊".repeat(160);
    d.activity("reading", 1, reader(&text, "a"));
    d.settle();
    d.open();
    d.settle();
    let (r, _, count, _) = body(&d);
    assert!(r.width < 250.);
    let point = r.midpoint();
    let down = Input::Wheel {
        point,
        delta: -i32::MAX,
    };
    d.input(down.clone());
    let pending = body(&d).2;
    d.stage.advance(0., d.now);
    assert_eq!(body(&d).2, pending, "帧采样不补排未读段落");
    let text = format!("{text}末段追加");
    d.activity("reading", 1, reader(&text, "a"));
    assert!(d.stage.next_deadline().is_some());
    d.settle();
    let (_, offset, lines, mark) = body(&d);
    assert!(lines > count && mark > text.len() / 2);
    assert_eq!(
        offset,
        lines as f32 * STYLE.metrics().line_height - r.height
    );
    d.activity("reading", 1, reader("另一篇正文", "b"));
    d.settle();
    d.activity("reading", 1, reader(&text, "a"));
    assert!(d.stage.next_deadline().is_some());
    d.activity("reading", 1, reader("另一篇正文", "b"));
    d.settle();
    d.activity("reading", 1, reader(&text, "a"));
    let mut refreshed = reader(&text, "a");
    refreshed.expanded.center = Some(View::text("状态更新", TextStyle::Title));
    d.activity("reading", 1, refreshed);
    d.settle();
    d.gpu.draw(&d.stage, None)?;
    let layouts = d.gpu.layouts.clone();
    drop(d.gpu);
    d.gpu = Renderer::new(d.window.0, d.scale, layouts, true)?;
    d.gpu.draw(&d.stage, None)?;
    assert_eq!(body(&d), (r, offset, lines, mark));
    assert_idle(&mut d)?;

    d.activity("reading", 1, reader(&format!("另一段{text}"), "b"));
    d.settle();
    d.input(down.clone());
    assert!(d.stage.next_deadline().is_some());
    d.input(Input::Wheel { point, delta: 120 });
    d.settle();
    assert_eq!(body(&d).3, 0);
    d.input(down);
    d.input(Input::Hidden(true));
    assert!(d.stage.next_deadline().is_none());
    Ok(())
}

#[test]
fn scroll_text_inserting_lines_above_the_view_keeps_the_wheel_distance() -> TestResult {
    let mut d = Desktop::new(1., true)?;
    let text = format!(
        "{}{}\n1\n2\n3\n4\n5\n6\n7",
        "a\n".repeat(32),
        "混".repeat(100)
    );
    let mut article = reader(&text, "a");
    article.expanded.size = ExpandedSize::M;
    d.activity("reading", 1, article);
    d.settle();
    d.open();
    d.settle();
    let point = body(&d).0.midpoint();
    d.input(Input::Wheel {
        point,
        delta: -i32::MAX,
    });
    d.settle();
    let (rect, _, count, _) = body(&d);
    d.input(Input::Wheel { point, delta: 120 });
    d.settle();
    let (_, y, rows, _) = body(&d);
    assert!(rows > count);
    assert_eq!(
        y + rect.height,
        (rows - 3) as f32 * STYLE.metrics().line_height
    );
    Ok(())
}
