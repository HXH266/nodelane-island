use super::*;
use island_core::{
    activity::ExpandedSize,
    clock::{Clock, ProgressBinding},
    view::{DecodedImage, TextReveal, TextScroll, TextSpan, Truncate, ViewKind},
};

#[test]
fn spinner_uses_the_visible_theme_fill_for_drawing_and_frame_requests() -> TestResult {
    let mut d = Desktop::new(1.5, false)?;
    let transparent = Color::rgba(0);
    let views = ActivityViews {
        compact_leading: Some(View::spinner(None, Some(transparent))),
        ..Default::default()
    };
    d.activity("spinner", 1, views);
    d.settle();
    let blank = d.capture(None)?;
    assert_idle(&mut d)?;
    let theme = |color: Color| {
        let mut controls = Controls::default();
        controls.spinner.fill = Some(canvas_surface(color));
        control_theme(controls)
    };
    d.input(theme(Color::rgb(0x49D8FE)));
    d.advance(Duration::from_millis(500));
    let first = d.capture(None)?;
    assert!(first.bgra != blank.bgra);
    assert!(d.advance(Duration::from_millis(50)));
    assert!(d.capture(None)?.bgra != first.bgra);
    d.input(theme(transparent));
    d.settle();
    assert!(d.capture(None)?.bgra == blank.bgra);
    assert_idle(&mut d)?;
    Ok(())
}

#[test]
fn theme_maps_round_spinner_rgba_once_before_layer_opacity() -> TestResult {
    let red = Color::rgba(0xff000080);
    let green = Color::rgb(0x00ff00);
    let spinner = |color| ActivityViews {
        compact_leading: Some(View::spinner(None, Some(color))),
        ..Default::default()
    };
    // 降低动态效果将弧线固定在初始相位，换色后应与直接指定目标色逐像素相同。
    let mut d = Desktop::new(1.5, true)?;
    d.activity("spinner", 1, spinner(green));
    d.settle();
    let expected = d.capture(None)?;
    d.activity("spinner", 1, spinner(red));
    d.settle();
    assert!(d.capture(None)?.bgra != expected.bgra);
    d.input(Input::Theme(Some(
        island_core::theme::Theme {
            colors: Arc::new([(red, green), (green, Color::rgb(0x0000ff))].into()),
            ..Default::default()
        }
        .into(),
    )));
    d.settle();
    assert!(d.capture(None)?.bgra == expected.bgra);
    Ok(())
}

#[test]
fn timed_transparent_tail_wakes_at_the_bound_position() -> TestResult {
    for reveal in [TextReveal::Sweep, TextReveal::Step] {
        let mut d = Desktop::new(1.25, false)?;
        let mut label = View::text(&"M".repeat(96), TextStyle::Label).frame(Some(80.), None);
        let ViewKind::Text(t) = &mut label.kind else {
            unreachable!()
        };
        t.color = Some(Color::rgba(0));
        t.fill_color = Some(Color::rgb(0x33ff55));
        t.scroll = Some(TextScroll::Progress(ProgressBinding::fixed(1.)));
        t.reveal = reveal;
        t.spans = [TextSpan {
            range: 93..96,
            color: None,
            highlight: false,
            progress: Clock::new(d.now, 0., 1.).unwrap().progress(5000., 6000.),
        }]
        .into();
        d.activity(
            "exercise",
            1,
            ActivityViews {
                compact_leading: Some(label),
                ..Default::default()
            },
        );
        for _ in 0..200 {
            d.advance(Duration::from_millis(10));
        }
        assert_eq!(d.stage.next_deadline(), Some(Duration::from_secs(5)));
        assert!(!d.advance(Duration::from_secs(2)));
        let blank = d.capture(None)?;
        assert!(d.advance(Duration::from_millis(1500)));
        let colored = d.capture(None)?;
        assert!(blank.bgra != colored.bgra);
        d.advance(Duration::from_secs(1));
        d.capture(None)?;
        assert_idle(&mut d)?;
    }
    Ok(())
}

#[test]
fn timed_sweep_sleeps_before_entering_and_after_leaving_a_fixed_viewport() -> TestResult {
    for (ch, start) in [("M", 0.), ("א", 1.)] {
        let mut d = Desktop::new(1.25, false)?;
        let mut label = View::text(&ch.repeat(96), TextStyle::Label).frame(Some(80.), None);
        let ViewKind::Text(t) = &mut label.kind else {
            unreachable!()
        };
        t.scroll = Some(TextScroll::Progress(ProgressBinding::fixed(start)));
        t.spans = [TextSpan {
            range: 0..96,
            color: None,
            highlight: false,
            progress: Clock::new(d.now, 0., 1.).unwrap().progress(0., 6000.),
        }]
        .into();
        let views = |label| ActivityViews {
            compact_leading: Some(label),
            ..Default::default()
        };
        d.activity("exercise", 1, views(label.clone()));
        for _ in 0..300 {
            d.advance(Duration::from_millis(10));
        }
        d.capture(None)?;
        assert_idle(&mut d)?;
        let ViewKind::Text(t) = &mut label.kind else {
            unreachable!()
        };
        t.scroll = Some(TextScroll::Progress(ProgressBinding::fixed(1. - start)));
        d.activity("exercise", 1, views(label));
        d.advance(Duration::from_millis(10));
        let before = d.capture(None)?;
        let wake = d.stage.next_deadline().unwrap();
        assert!(wake > Duration::from_secs(5) && wake < Duration::from_secs(6));
        assert!(!d.advance(Duration::from_millis(500)));
        assert!(d.advance(Duration::from_secs(6) - d.now));
        assert!(d.capture(None)?.bgra != before.bgra);
        assert_idle(&mut d)?;
    }
    Ok(())
}

#[test]
fn timed_span_sleeps_when_elided_or_outside_the_scroll_viewport() -> TestResult {
    let mut d = Desktop::new(1.25, false)?;
    let binding = Clock::new(d.now, 0., 1.).unwrap().progress(0., 12000.);
    let views = |progress: Option<f32>| {
        let mut label = View::text("向上伸展双臂，保持呼吸平稳，再慢慢放下", TextStyle::Title)
            .frame(Some(85.), None);
        let ViewKind::Text(t) = &mut label.kind else {
            unreachable!()
        };
        t.truncate = Truncate::Head;
        t.scroll = progress.map(|n| TextScroll::Progress(ProgressBinding::fixed(n)));
        t.spans = [TextSpan {
            range: 0..4,
            color: None,
            highlight: false,
            progress: binding,
        }]
        .into();
        ActivityViews {
            compact_leading: Some(label),
            ..Default::default()
        }
    };
    for position in [None, Some(1.)] {
        d.activity("exercise", 1, views(position));
        d.settle();
        d.capture(None)?;
        assert_idle(&mut d)?;
    }
    d.activity("exercise", 1, views(Some(0.)));
    assert!(d.advance(Duration::from_millis(70)));
    let before = d.capture(None)?;
    assert!(d.advance(Duration::from_secs(2)));
    assert_ne!(before.bgra, d.capture(None)?.bgra);
    d.input(Input::ReducedMotion(true));
    d.settle();
    d.capture(None)?;
    assert_idle(&mut d)?;
    Ok(())
}

#[test]
fn timed_readback() -> TestResult {
    let scale = 2.;
    let mut d = Desktop::new(scale, false)?;
    let mut label = View::text("向上伸展双臂，保持呼吸平稳，再慢慢放下", TextStyle::Title)
        .key("instruction")
        .frame(Some(164.), None);
    let tint = Color::rgb(0x65efc9);
    let views = |label, ring: View, progress, background| ActivityViews {
        compact_leading: Some(View::symbol("Timer")),
        expanded: ExpandedViews {
            size: ExpandedSize::M,
            center: Some(View::vstack(
                3.,
                vec![label, View::text("肩颈拉伸 · 第 2 组", TextStyle::Caption)],
            )),
            trailing: Some(ring.frame(Some(40.), Some(40.))),
            bottom: Some(progress),
            background,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut ring = View::ring(0., Some(tint));
    let mut bar = View::progress(0., Some(tint));
    d.activity(
        "exercise",
        1,
        views(label.clone(), ring.clone(), bar.clone(), None),
    );
    d.settle();
    d.open();
    d.settle();
    let before = d.capture(None)?;
    assert_idle(&mut d)?;
    let binding = Clock::new(d.now, 0., 1.).unwrap().progress(0., 6000.);
    let ViewKind::Text(t) = &mut label.kind else {
        unreachable!()
    };
    t.scroll = binding.map(TextScroll::Progress);
    t.fill_color = Some(tint);
    t.spans = [TextSpan {
        range: 0..t.content.encode_utf16().count() as u32,
        color: None,
        highlight: false,
        progress: binding,
    }]
    .into();
    let ViewKind::Ring(r) = &mut ring.kind else {
        unreachable!()
    };
    r.ring.binding = binding;
    let ViewKind::Progress(p) = &mut bar.kind else {
        unreachable!()
    };
    p.binding = binding;
    let backdrop = View::image(
        DecodedImage {
            natural: (2, 1),
            width: 2,
            height: 1,
            source_hash: 42,
            opaque: true,
            bgra: Box::new([40, 38, 9, 255, 44, 19, 30, 255]),
        }
        .into(),
        None,
        None,
    );
    d.activity("exercise", 1, views(label, ring, bar, Some(backdrop)));
    for _ in 0..300 {
        d.advance(Duration::from_millis(10));
    }
    let after = d.capture(None)?;
    // 只计算标题视口内的强调色，避免把底部进度条计入着色。
    let mut colored = 0;
    d.stage.draw_commands(|cmd| {
        if cmd.text_offset.is_some() {
            let r = cmd.rect;
            for y in (r.y * scale) as i32..(r.bottom() * scale) as i32 {
                for x in (r.x * scale) as i32..(r.right() * scale) as i32 {
                    let [_, g, red, _] = pixel(&after, x, y);
                    if g.saturating_sub(red) > 90 {
                        assert!((x as f32) < r.midpoint().x * scale + 1.);
                        colored += 1;
                    }
                }
            }
        }
    });
    assert!(colored > 40);
    assert!(d.advance(Duration::from_secs(3)));
    let end = d.capture(None)?;
    assert_ne!(after.bgra, end.bgra);
    assert_idle(&mut d)?;
    export_dpi(
        "ISLAND_TIMED_SHOTS",
        scale,
        vec![("before", before), ("half", after), ("end", end)],
    )
}
