use super::*;
use island_core::activity::ExpandedSize;

fn reminder(action: View) -> ActivityViews {
    ActivityViews {
        compact_leading: Some(View::symbol("Bell")),
        expanded: ExpandedViews {
            size: ExpandedSize::S,
            leading: Some(View::symbol_with(
                "Bell",
                Some(24.),
                Some(Color::ACCENT_DEFAULT),
            )),
            center: Some(View::vstack(
                2.,
                vec![
                    View::text("专注提醒", TextStyle::Title),
                    View::text("专注结束时提醒我", TextStyle::Subtitle),
                ],
            )),
            trailing: Some(action.key("remind")),
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn theme_canvas_tracks_toggle_feedback_and_focus_then_resets() -> TestResult {
    let mut d = Desktop::new(1.5, false)?;
    d.activity("focus", 1, reminder(View::toggle(false, None)));
    d.settle();
    d.open();
    d.settle();
    let base = Color::rgb(0x14579B);
    let hover = Color::rgb(0x25B690);
    let focus = Color::rgb(0xFFAD41);
    let mut controls = Controls::default();
    controls.toggle.states.background = Some(canvas_surface(base));
    controls.toggle.states.hover = Some(ControlSurface::Color(hover));
    controls.toggle.radius = Some(3.);
    controls.focus.color = Some(focus);
    controls.focus.width = Some(4.);
    controls.focus.offset = Some(1.);
    d.input(control_theme(controls));
    d.settle();
    let mut r = Rect::default();
    d.stage.draw_commands(|cmd| {
        if matches!(cmd.paint, Paint::Toggle(_)) {
            r = cmd.rect;
        }
    });
    let at = Point::new(r.center().0 + 9., r.center().1);
    let after = d.capture(None)?;
    near(d.pixel(&after, at), bgra(base));
    d.input(Input::Move(at));
    d.settle();
    let hovered = d.capture(None)?;
    near(d.pixel(&hovered, at), bgra(hover));
    d.input(Input::BeginNavigation);
    d.settle();
    let focused = d.capture(None)?;
    near(d.pixel(&focused, Point::new(r.x - 3., at.y)), bgra(focus));
    assert_idle(&mut d)?;
    d.input(Input::Theme(None));
    d.settle();
    assert_eq!(d.stage.focus_ring().unwrap().width, 2.);
    let reset = d.capture(None)?;
    assert_ne!(d.pixel(&reset, at), bgra(base));
    assert_ne!(d.pixel(&reset, at), bgra(hover));
    Ok(())
}

#[test]
fn toggle_readback_tracks_the_thumb_and_respects_reduced_motion() -> TestResult {
    for scale in SCALES {
        let mut d = Desktop::new(scale, false)?;
        d.activity("focus", 1, reminder(View::toggle(false, None)));
        d.settle();
        d.open();
        d.settle();
        let mut rect = None;
        d.stage.draw_commands(|c| {
            if matches!(c.paint, Paint::Toggle(_)) {
                rect = Some(c.rect);
            }
        });
        let r = rect.unwrap();
        let p = r.midpoint();
        let left = Point::new(p.x - 9., p.y);
        let right = Point::new(p.x + 9., p.y);
        let white = bgra(Color::TEXT_PRIMARY);
        let off = d.capture(None)?;
        assert_eq!(d.pixel(&off, left), white);
        near(
            d.pixel(&off, right),
            over(bgra(Color::ISLAND_BG), Color::SURFACE_SUBTLE, 1.),
        );
        d.input(Input::Move(p));
        d.settle();
        let hover = d.capture(None)?;
        d.input(Input::Down(p, Gesture::Left));
        d.settle();
        let press = d.capture(None)?;
        assert!(d.pixel(&off, right)[0] < d.pixel(&hover, right)[0]);
        assert!(d.pixel(&hover, right)[0] < d.pixel(&press, right)[0]);
        d.input(Input::Up(p));
        d.input(Input::Move(Point::new(p.x - 60., p.y)));
        d.settle();
        assert!(d.capture(None)?.bgra == off.bgra, "等待插件确认时仍显示关");
        d.activity("focus", 1, reminder(View::toggle(true, None)));
        d.advance(Duration::from_millis(50));
        let moving = d.capture(None)?;
        // 中途白色拨钮拉长，覆盖超过静止直径的水平跨度。
        for x in [p.x - 11., p.x + 10.] {
            assert_eq!(d.pixel(&moving, Point::new(x, p.y)), white);
        }
        d.settle();
        let on = d.capture(None)?;
        assert_eq!(d.pixel(&on, right), white);
        near(
            d.pixel(&on, left),
            over(d.pixel(&off, right), Color::ACCENT_DEFAULT, 0.8),
        );
        d.input(Input::BeginNavigation);
        d.settle();
        let focus = d.capture(None)?;
        assert_eq!(d.pixel(&focus, Point::new(r.x - 3., p.y)), white);
        d.input(Input::ReducedMotion(true));
        d.activity("focus", 1, reminder(View::toggle(false, None)));
        d.advance(Duration::from_millis(24));
        let reduced = d.capture(None)?;
        // 降低动态效果时只在两端淡换，不经轨道正中上方。
        let bridge = Point::new(p.x, p.y - 8.);
        assert_eq!(d.pixel(&moving, bridge), white);
        assert!(d.pixel(&reduced, bridge)[2] < 80);
        d.settle();
        d.capture(None)?;
        assert_idle(&mut d)?;
        if let Some(dir) = std::env::var_os("ISLAND_EXPORT_TOGGLE_FRAMES") {
            println!(
                "{}% D3D11: {}; idle presents / commits: 0 / 0",
                scale * 100.,
                d.gpu.adapter()?
            );
            crate::export_frames(
                Path::new(&dir).join(format!("{}dpi", (96. * scale) as u32)),
                vec![
                    ("after", off),
                    ("hover", hover),
                    ("press", press),
                    ("moving", moving),
                    ("on", on),
                    ("focus", focus),
                    ("reduced", reduced),
                ],
            )?;
        }
    }
    Ok(())
}
