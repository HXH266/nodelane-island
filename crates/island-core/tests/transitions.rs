use island_core::{
    DockPosition, Stage, TextMeasurer,
    activity::*,
    arbiter::Owner,
    geometry::{Point, Taskbar, Viewport},
    layout::{Identity, Monospace, NodeId, Paint},
    scene::{Anchor, BlobId},
    stage::{Gesture, Input},
    theme::{Theme, Typography},
    view::{Align, CanvasOp, Color, ContentTransition as Transition, Rect, Size, TextStyle, View},
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

struct Counting(Rc<Cell<usize>>, RefCell<Option<Arc<Theme>>>);

#[test]
fn theme_uniforms_keep_clock_metrics_and_live_feedback() {
    let mut h = Host::new(false);
    h.update("status", "42", Transition::Fade);
    let mut theme = island_core::theme::Theme {
        animated: true,
        shader: Some(vec![1].into()),
        uniforms: vec![[0.; 4]].into(),
        ..Default::default()
    };
    h.input(Input::Theme(Some(theme.clone().into())));
    h.settle();
    h.tick(20);
    let time = h.stage.theme_inputs().0;
    let measured = h.measured.get();
    theme.uniforms = vec![[1.; 4]].into();
    h.input(Input::Theme(Some(theme.into())));
    assert_eq!(time, h.stage.theme_inputs().0);
    assert!(h.tick(20));
    assert_eq!(h.measured.get(), measured);
    let id = h.stage.frame().blobs[0].id;
    h.input(Input::Down(h.dock_center(), Gesture::Left));
    assert!(h.stage.theme_motion(id).pressed);
    h.input(Input::CaptureLost);
    assert!(!h.stage.theme_motion(id).pressed);
}

#[test]
fn theme_motion_speed_scales_phase_after_frame_clamping() {
    let pressed_width = |speed, ticks| {
        let mut h = Host::new(false);
        h.update("scale", "42", Transition::Fade);
        h.input(Input::Theme(Some(
            island_core::theme::Theme {
                motion_scale: Some(speed),
                press_scale: Some(0.7),
                ..Default::default()
            }
            .into(),
        )));
        h.settle();
        h.input(Input::Down(h.dock_center(), Gesture::Left));
        for _ in 0..ticks {
            h.tick(10);
        }
        h.stage.frame().blobs[0].contour.blob.width
    };
    let normal = pressed_width(1., 8);
    assert!((normal - pressed_width(8., 1)).abs() < 0.001);
    assert!(normal < pressed_width(1., 5));
}

#[test]
fn themed_collapse_keeps_content_and_migration_continuous_after_a_stalled_frame() {
    let mut h = Host::new(false);
    let mut theme = island_core::theme::Theme {
        motion_scale: Some(2.),
        ..Default::default()
    };
    theme.springs.morph_expand = island_core::SpringPreset {
        response: 0.60,
        damping_fraction: 1.,
    };
    theme.springs.morph_anchor = theme.springs.morph_expand;
    theme.springs.content = island_core::SpringPreset::DRAG;
    theme.transitions.expanded_delay_ms = 120.;
    theme.transitions.expanded_scale = 0.72;
    theme.transitions.collapse_speed = 2.;
    h.input(Input::Theme(Some(theme.into())));
    h.update("test", "42", Transition::Fade);
    assert_eq!(h.stage.next_deadline(), Some(Duration::from_millis(30)));
    h.settle();
    let open = || Input::OpenActivity(ActivityId::new("sample", "test"), false);
    let sample = |h: &Host| {
        let card = h
            .stage
            .frame()
            .blobs
            .iter()
            .find(|b| b.id == BlobId::Expanded(Anchor::Dock))
            .unwrap();
        let value = h.single_value();
        let button = &h.samples("action")[0];
        [
            card.contour.blob.width,
            card.contour.center.y,
            value.rect.x,
            value.rect.y,
            value.font_size.unwrap(),
            button.alpha,
            button.scale,
        ]
    };
    h.input(open());
    assert_eq!(
        h.stage.next_deadline(),
        Some(Duration::from_millis(h.now + 60))
    );
    // 长帧只推进 50 × 2 ms，真实时间已越过入场期限，几何和正文仍必须同拍。
    h.tick(95);
    assert!(h.samples("action").is_empty());
    h.tick(20);
    let before = sample(&h);
    near(before[6], 0.72 + 0.28 * critical_step(0.10, 0.02));
    assert!(before[5] > 0. && before[5] < 0.30);
    h.tick(20);
    let after = sample(&h);
    h.input(Input::OutsideDown);
    assert_eq!(sample(&h), after);
    h.tick(10);
    let closing = sample(&h);
    assert!(closing[5] < after[5]);
    h.input(open());
    assert_eq!(sample(&h), closing);
    h.settle();
    let start = sample(&h);
    h.input(Input::OutsideDown);
    h.tick(10);
    // 10 ms × 主题速度 2 × 收起速度 2，正文直接按退场弹簧淡出。
    let first = sample(&h);
    assert!(first[0] < start[0] && first[1] < start[1]);
    near(first[5], 1. - critical_step(0.16, 0.04));
    h.settle();
    assert_eq!(h.stage.frame().blobs.len(), 1);
    assert_eq!(h.stage.next_deadline(), None);
    assert!(!h.tick(100));
}

#[test]
fn slow_collapse_preserves_entry_delay_and_finishes_if_the_phase_cannot_decrease() {
    let mut h = Host::new(false);
    let mut theme = Theme::default();
    theme.transitions.collapse_speed = 0.001;
    h.input(Input::Theme(Some(theme.clone().into())));
    h.update("test", "42", Transition::Fade);
    h.settle();
    let open = || Input::OpenActivity(ActivityId::new("sample", "test"), false);
    let id = BlobId::Expanded(Anchor::Dock);
    h.input(open());
    h.tick(40);
    h.input(Input::OutsideDown);
    h.tick(10);
    assert_eq!(h.stage.theme_motion(id).expansion_time, 0.04 - 0.01 * 0.001);
    h.input(open());
    h.tick(10);
    assert!(h.samples("action").is_empty());
    h.tick(10);
    assert!(!h.samples("action").is_empty());
    h.settle();

    theme.transitions.collapse_speed = 1e-8;
    h.input(Input::Theme(Some(theme.into())));
    h.input(Input::OutsideDown);
    h.tick(0);
    assert!(h.stage.theme_motion(id).expansion_time > 0.);
    h.settle();
    assert_eq!(h.stage.frame().blobs.len(), 1);
    assert_eq!(h.single_value().blob, BlobId::Anchor(Anchor::Dock));
    assert_eq!(h.stage.next_deadline(), None);
    assert!(!h.tick(100));
}

#[test]
fn collapse_speed_handles_short_frames_and_combined_overflow() {
    for (speed, scale) in [(1e-6, 1.), (f32::MAX, 1000.)] {
        let mut h = Host::new(false);
        h.update("test", "42", Transition::Fade);
        h.settle();
        h.open();
        h.settle();
        let mut theme = Theme {
            motion_scale: Some(scale),
            ..Default::default()
        };
        theme.transitions.collapse_speed = speed;
        h.input(Input::Theme(Some(theme.into())));
        h.input(Input::OutsideDown);
        h.tick(7);
        let motion = h.stage.theme_motion(BlobId::Expanded(Anchor::Dock));
        if speed < 1. {
            assert!(motion.retiring && motion.velocity[2].abs() < 0.01);
        } else {
            h.settle();
            assert_eq!(h.stage.frame().blobs.len(), 1);
            assert!(!h.tick(100));
        }
    }
}

#[test]
fn the_first_partial_frame_after_alert_handoff_cannot_finish_a_normal_collapse() {
    let mut h = Host::new(false);
    let mut theme = Theme::default();
    // 40 ms 这一帧只有最后几纳秒可用于收起。
    theme.transitions.blur_delay_ms = 40_f32.next_down();
    h.input(Input::Theme(Some(theme.into())));
    let mut alert =
        AlertSnapshot::new(ActivityId::new("sample", "alert"), ActivityViews::default());
    alert.views.expanded.center = Some(View::symbol("Clock").key("clock"));
    alert.clickable = true;
    h.input(Input::Command(HostCommand::Alert(Box::new(alert))));
    h.settle();
    let id = BlobId::Expanded(Anchor::Dock);
    let p = h.samples("clock")[0].rect.midpoint();
    h.input(Input::Down(p, Gesture::Left));
    h.input(Input::Up(p));
    assert!(h.stage.theme_motion(id).retiring);
    let start = h.stage.theme_motion(id).expansion_time;
    h.tick(40);
    assert_eq!(h.stage.theme_motion(id).expansion_time, start);
    h.tick(10);
    assert_eq!(h.stage.theme_motion(id).expansion_time, start - 0.01);
}

#[test]
fn unresolvable_spring_periods_and_speed_limits_release_the_frame_clock() {
    for (response, speed) in [(1e12, 0.), (0.22, 1e-8)] {
        let mut h = Host::new(false);
        let mut theme = Theme::default();
        theme.springs.micro.response = response;
        theme.transitions.max_speed_normalized = speed;
        theme.transitions.max_speed_dip = speed;
        h.input(Input::Theme(Some(theme.into())));
        h.update("test", "42", Transition::Fade);
        h.settle();
        h.input(Input::Move(h.dock_center()));
        h.settle();
        let dock = BlobId::Anchor(Anchor::Dock);
        assert_eq!(h.stage.theme_motion(dock).outline, 1.);
        assert_eq!(h.stage.next_deadline(), None);
        assert!(!h.tick(100));
    }
}

#[test]
fn combined_slow_clock_and_low_limit_do_not_leave_hover_running() {
    let mut h = Host::new(false);
    h.update("test", "42", Transition::Fade);
    h.settle();
    let mut theme = Theme {
        hover_scale: Some(1.01),
        motion_scale: Some(1e-8),
        ..Default::default()
    };
    theme.transitions.max_speed_normalized = 1e-8;
    h.input(Input::Theme(Some(theme.into())));
    h.input(Input::Move(h.dock_center()));
    h.settle();
    let motion = h.stage.theme_motion(BlobId::Anchor(Anchor::Dock));
    assert_eq!((motion.scale, motion.outline), (1.01, 1.));
    assert!(!h.tick(100));
}

#[test]
fn expanded_entry_can_wake_after_the_geometry_sleeps_and_close_without_replaying_the_wait() {
    for delay in [420, 2500] {
        let mut h = Host::new(false);
        let mut theme = Theme::default();
        theme.transitions.expanded_delay_ms = delay as f32;
        h.input(Input::Theme(Some(theme.into())));
        h.update("test", "42", Transition::Fade);
        h.settle();
        h.input(Input::OpenActivity(
            ActivityId::new("sample", "test"),
            false,
        ));
        let deadline = h.now + delay;
        assert_eq!(
            h.stage.next_deadline(),
            Some(Duration::from_millis(deadline))
        );
        if delay > 420 {
            h.settle();
            assert!(!h.tick(deadline - h.now - 1));
        } else {
            for _ in 0..41 {
                h.tick(10);
            }
            h.tick(9);
        }
        assert!(h.samples("action").is_empty());
        h.tick(21);
        near(h.samples("action")[0].alpha, critical_step(0.28, 0.02));
        h.settle();
        near(h.samples("action")[0].alpha, 1.);
        h.input(Input::OutsideDown);
        h.tick(20);
        let fading = h.samples("action")[0].alpha;
        assert!(fading > 0. && fading < 1.);
        for _ in 0..40 {
            h.tick(10);
        }
        assert_eq!(h.stage.frame().blobs.len(), 1);
        h.settle();
        assert_eq!(h.stage.next_deadline(), None);
        assert!(!h.tick(100));
    }
}

#[test]
fn late_entry_retimes_while_asleep_and_closing_cancels_the_wakeup() {
    let mut h = Host::new(false);
    let mut theme = Theme::default();
    theme.transitions.expanded_delay_ms = 5000.;
    h.input(Input::Theme(Some(theme.clone().into())));
    h.update("test", "42", Transition::Fade);
    h.settle();
    h.input(Input::OpenActivity(
        ActivityId::new("sample", "test"),
        false,
    ));
    h.settle();
    theme.motion_scale = Some(2.);
    h.input(Input::Theme(Some(theme.into())));
    assert_eq!(
        h.stage.next_deadline(),
        Some(Duration::from_millis(h.now + 1750))
    );
    h.input(Input::OutsideDown);
    h.settle();
    assert_eq!(h.stage.frame().blobs.len(), 1);
    assert_eq!(h.stage.next_deadline(), None);
    assert!(!h.tick(5000));
}

#[test]
fn themed_speed_limits_are_independent_during_interrupted_expansion() {
    for (dip, normalized) in [(1000., 4.), (0., 4.), (1000., 0.), (0., 0.)] {
        let mut h = Host::new(false);
        h.update("test", "42", Transition::Fade);
        h.settle();
        let mut theme = Theme::default();
        theme.springs.content.response = 0.06;
        theme.springs.morph_expand = theme.springs.content;
        theme.transitions.max_speed_dip = dip;
        theme.transitions.max_speed_normalized = normalized;
        theme.transitions.expanded_delay_ms = 0.;
        theme.transitions.expand_tail = 0.;
        h.input(Input::Theme(Some(theme.into())));
        h.input(Input::OpenActivity(
            ActivityId::new("sample", "test"),
            false,
        ));
        let id = BlobId::Expanded(Anchor::Dock);
        let width = |h: &Host| {
            h.stage
                .frame()
                .blobs
                .iter()
                .find(|b| b.id == id)
                .unwrap()
                .contour
                .blob
                .width
        };
        h.tick(10);
        let speed = h.stage.theme_motion(id).velocity[2];
        let alpha = h.samples("action")[0].alpha;
        if dip == 0. {
            assert!(speed > 4000.);
        } else {
            near(speed, dip);
        }
        if normalized == 0. {
            near(alpha, critical_step(0.06, 0.01));
        } else {
            assert!(alpha > 0. && alpha <= normalized * 0.01);
        }
        // 低限速时首轮形变超过固有周期，折返仍从当前速度续接并遵守两类限速。
        let steps = if dip > 0. || normalized > 0. { 8 } else { 1 };
        for _ in 0..steps {
            h.tick(10);
        }
        let before = width(&h);
        let opacity = h.samples("action")[0].alpha;
        let velocity = h.stage.theme_motion(id).velocity;
        h.input(Input::OutsideDown);
        assert_eq!(h.stage.theme_motion(id).velocity, velocity);
        h.tick(10);
        if dip > 0. {
            assert!((width(&h) - before).abs() <= dip * 0.01 + 0.001);
        }
        if normalized > 0. {
            assert!((h.samples("action")[0].alpha - opacity).abs() <= normalized * 0.01 + 0.001);
        }
        h.settle();
        assert_eq!(h.stage.frame().blobs.len(), 1);
        assert!(!h.tick(100));
    }
}

#[test]
fn themed_blur_reaches_draw_commands_beyond_the_builtin_radius() {
    let mut h = Host::new(false);
    let mut theme = Theme::default();
    theme.transitions.activity_delay_ms = 0.;
    theme.transitions.activity_blur = 12.;
    theme.transitions.max_speed_normalized = 0.;
    h.input(Input::Theme(Some(theme.into())));
    h.update("test", "42", Transition::Fade);
    h.tick(10);
    let mut blur = None;
    h.stage.draw_commands(|c| {
        if matches!(c.paint, Paint::Symbol(_)) {
            blur = Some(c.blur);
        }
    });
    near(blur.unwrap(), 12. * (1. - critical_step(0.28, 0.01)));
    h.settle();
}

#[test]
fn pending_entry_retimes_on_theme_change_and_reduced_motion_skips_the_wait() {
    let mut h = Host::new(false);
    h.update("test", "42", Transition::Fade);
    h.tick(20);
    let mut theme = island_core::theme::Theme {
        motion_scale: Some(2.),
        ..Default::default()
    };
    theme.transitions.activity_delay_ms = 100.;
    theme.springs.reduced_content.response = 0.20;
    h.input(Input::Theme(Some(theme.into())));
    assert_eq!(h.stage.next_deadline(), Some(Duration::from_millis(60)));
    h.tick(30);
    assert!(h.samples("value").is_empty());
    h.input(Input::ReducedMotion(true));
    assert_eq!(h.stage.next_deadline(), None);
    h.tick(10);
    near(h.single_value().alpha, critical_step(0.20, 0.02));
    h.settle();
    assert!(!h.tick(100));
}

#[test]
fn theme_press_overshoot_pointer_resampling_and_slow_hide() {
    let mut h = Host::new(false);
    h.update("scale", "42", Transition::Fade);
    let theme = island_core::theme::Theme {
        pointer: true,
        press_scale: Some(0.25),
        press: Some(island_core::SpringPreset {
            response: 0.5,
            damping_fraction: 0.1,
        }),
        ..Default::default()
    };
    h.input(Input::Theme(Some(theme.into())));
    h.settle();
    let p = h.stage.frame().blobs[0].contour.center;
    h.stage
        .sample_pointer(Some(p), Duration::from_millis(h.now));
    h.settle();
    let q = Point::new(p.x + 1., p.y);
    h.stage
        .sample_pointer(Some(q), Duration::from_millis(h.now));
    assert!(h.tick(10));
    assert_eq!(h.stage.theme_inputs().1, Some(q));
    h.input(Input::Down(p, Gesture::Left));
    for _ in 0..30 {
        h.tick(10);
        let shape = h.stage.frame().blobs[0].contour.blob;
        assert!(shape.width > 0. && shape.height > 0.);
    }
    h.input(Input::CaptureLost);
    h.input(Input::Theme(Some(
        island_core::theme::Theme {
            motion_scale: Some(1e-10),
            ..Default::default()
        }
        .into(),
    )));
    h.input(Input::Hidden(true));
    h.settle();
    assert!(h.stage.frame().blobs.is_empty());
    assert!(!h.tick(10));
}

#[test]
fn theme_clock_only_advances_while_visible_and_allowed() {
    let mut h = Host::new(true);
    h.update("clock", "42", Transition::Fade);
    let theme = |ignore| {
        Input::Theme(Some(
            island_core::theme::Theme {
                animated: true,
                ignore_reduced_motion: ignore,
                exponent: Some(1.5),
                expanded_exponent: Some(24.),
                ..Default::default()
            }
            .into(),
        ))
    };
    h.input(theme(false));
    h.settle();
    assert!(!h.tick(20));
    assert_eq!(h.stage.theme_inputs().0, 0.);
    h.input(theme(true));
    h.settle();
    assert_eq!(h.stage.frame().blobs[0].contour.blob.exponent, 1.5);
    let measured = h.measured.get();
    let start = h.stage.theme_inputs().0;
    assert!(h.tick(20));
    assert!(h.stage.theme_inputs().0 > start);
    assert!(h.stage.theme_inputs().2);
    assert_eq!(measured, h.measured.get());
    h.input(Input::Hidden(true));
    h.settle();
    let stopped = h.stage.theme_inputs().0;
    assert!(!h.tick(1000));
    assert_eq!(stopped, h.stage.theme_inputs().0);
    h.input(Input::Hidden(false));
    h.settle();
    assert!(h.stage.theme_animated());
    h.input(Input::Theme(None));
    h.settle();
    assert!(!h.tick(20));
    assert_eq!(h.stage.frame().blobs[0].contour.blob.exponent, 2.);
}

impl TextMeasurer for Counting {
    fn set_theme(&self, theme: Option<&Arc<Theme>>) {
        self.1.replace(theme.cloned());
    }

    fn theme(&self) -> Option<Arc<Theme>> {
        self.1.borrow().clone()
    }

    fn measure(&self, t: &str, s: TextStyle, w: f32, l: u8) -> Size {
        self.0.set(self.0.get() + 1);
        Monospace.measure(t, s, w, l)
    }
    fn measure_cells(&self, text: &str, style: TextStyle, width: f32) -> Option<Vec<(f32, f32)>> {
        self.0.set(self.0.get() + 1);
        Monospace.measure_cells(text, style, width)
    }
}
struct Host {
    stage: Stage<Counting>,
    measured: Rc<Cell<usize>>,
    now: u64,
}
#[derive(Debug)]
struct Sample {
    blob: BlobId,
    owner: Owner,
    text: String,
    rect: Rect,
    alpha: f32,
    scale: f32,
    font_size: Option<f32>,
    blur: f32,
    glyph: Option<char>,
    window: Option<Rect>,
    button: f32,
    accent: Color,
}

impl Host {
    fn new(reduced: bool) -> Self {
        let screen = Rect::new(0., 0., 1280., 720.);
        let measured = Rc::new(Cell::new(0));
        Self {
            stage: Stage::new(
                Viewport {
                    monitor: screen,
                    work: screen,
                },
                reduced,
                Counting(measured.clone(), RefCell::default()),
            ),
            measured,
            now: 0,
        }
    }
    fn input(&mut self, input: Input) {
        self.stage.handle(input, Duration::from_millis(self.now));
    }
    fn tick(&mut self, ms: u64) -> bool {
        self.now += ms;
        self.stage
            .advance(ms as f32 / 1000., Duration::from_millis(self.now))
    }
    fn settle(&mut self) {
        for _ in 0..150 {
            self.tick(10);
        }
        assert!(self.stage.is_settled());
    }
    fn update(&mut self, name: &str, value: &str, effect: Transition) {
        let keyed = |style| View::text_with(value, style, None, Some(effect)).key("value");
        self.input(Input::Command(HostCommand::Upsert(Box::new(
            ActivitySnapshot {
                id: ActivityId::new("sample", name),
                channel: "default".into(),
                active: false,
                prevent_auto_hide: false,
                accent: None,
                priority: 0,
                views: ActivityViews {
                    compact_leading: Some(keyed(TextStyle::Metric)),
                    compact_trailing: Some(View::symbol("Clock")),
                    expanded: ExpandedViews {
                        center: Some(keyed(TextStyle::Kpi)),
                        bottom: Some(View::button(View::symbol("Next")).key("action")),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            },
        ))));
    }
    fn samples(&self, key: &str) -> Vec<Sample> {
        let mut out = Vec::new();
        self.stage.draw_commands(|c| {
            if c.node == &NodeId::Stable(Identity::Key(key.into())) {
                out.push(Sample {
                    blob: *c.blob,
                    owner: c.owner.clone(),
                    rect: c.rect,
                    text: match c.paint {
                        Paint::Text(r) => r.text.content.to_string(),
                        _ => String::new(),
                    },
                    alpha: c.opacity,
                    scale: c.scale,
                    font_size: match c.paint {
                        Paint::Text(run) => Some(c.font_size.unwrap_or(run.metrics.size) * c.scale),
                        Paint::Symbol(_) => c.font_size.map(|size| size * c.scale),
                        _ => None,
                    },
                    blur: c.blur,
                    glyph: c.glyph,
                    window: c.digit_window,
                    button: c.button_feedback,
                    accent: c.accent,
                });
            }
        });
        out
    }
    fn single_value(&self) -> Sample {
        let [s]: [Sample; 1] = self.samples("value").try_into().unwrap();
        assert_eq!(s.blur, 0.);
        s
    }
    fn dock_center(&self) -> Point {
        self.stage
            .frame()
            .blobs
            .iter()
            .find(|b| b.id == BlobId::Anchor(Anchor::Dock))
            .unwrap()
            .contour
            .center
    }
    fn open(&mut self) {
        let p = self.dock_center();
        self.input(Input::Down(p, Gesture::Left));
        self.input(Input::Up(p));
    }
}
fn near(a: f32, b: f32) {
    assert!((a - b).abs() < 0.002, "{a} vs {b}");
}

// Unit step from rest, sampled before the velocity limit.
fn critical_step(response: f32, seconds: f32) -> f32 {
    let t = std::f32::consts::TAU * seconds / response;
    1. - (1. + t) * (-t).exp()
}

#[test]
fn ring_and_gauge_retarget_one_live_reading_and_return_to_idle() {
    for reduced in [false, true] {
        let mut h = Host::new(reduced);
        let publish = |h: &mut Host, value| {
            let mut gauge = View::ring(value, None).key("gauge");
            let island_core::view::ViewKind::Ring(r) = &mut gauge.kind else {
                unreachable!()
            };
            r.ring.gauge = true;
            r.ring.segments = 8;
            r.center = Some(Box::new(View::symbol("Timer")));
            h.input(Input::Command(HostCommand::Upsert(Box::new(
                ActivitySnapshot {
                    id: ActivityId::new("sample", "meters"),
                    channel: "default".into(),
                    priority: 1,
                    active: false,
                    prevent_auto_hide: false,
                    accent: None,
                    views: ActivityViews {
                        compact_leading: Some(View::ring(value, None).key("ring")),
                        compact_trailing: Some(gauge),
                        ..Default::default()
                    },
                },
            ))));
        };
        let check = |h: &Host, expected| {
            let mut count = 0;
            h.stage.draw_commands(|c| {
                if matches!(c.paint, Paint::Ring(_)) {
                    count += 1;
                    near(c.progress.unwrap(), expected);
                    assert_eq!((c.opacity, c.blur), (1., 0.));
                }
            });
            assert_eq!(count, 2);
        };
        publish(&mut h, 0.);
        h.settle();
        publish(&mut h, 1.);
        h.tick(4);
        let sample = critical_step(if reduced { 0.10 } else { 0.28 }, 0.004);
        check(&h, sample);
        publish(&mut h, 0.);
        check(&h, sample);
        h.settle();
        check(&h, 0.);
        assert!(h.stage.next_deadline().is_none() && !h.tick(1000));
    }
}

#[test]
fn instant_text_interrupts_rolls_and_replacements_with_one_frame() {
    for reduced in [false, true] {
        for effect in [Transition::Numeric, Transition::Fade] {
            let mut h = Host::new(reduced);
            h.update("a", "11", effect);
            h.settle();
            h.update("a", "22", effect);
            h.tick(12);
            for value in ["33", "44"] {
                let revision = h.stage.frame().blobs[0].content_revision;
                h.update("a", value, Transition::Instant);
                assert!(h.tick(0) && h.stage.frame().clusters[0].dirty);
                assert_ne!(h.stage.frame().blobs[0].content_revision, revision);
                let s = h.single_value();
                assert_eq!(s.text, value);
                assert_eq!((s.alpha, s.scale, s.glyph), (1., 1., None));
                assert!(h.stage.next_deadline().is_none() && !h.tick(1000));
            }
        }
    }
}

#[test]
fn instant_text_leaves_a_later_opacity_change_in_flight() {
    let mut h = Host::new(false);
    let text = |value: &str, effect, opacity| {
        snapshot(
            "a",
            0,
            None,
            ActivityViews {
                compact_leading: Some(
                    View::text_with(value, TextStyle::Metric, None, Some(effect))
                        .key("value")
                        .opacity(opacity),
                ),
                ..Default::default()
            },
        )
    };
    for value in ["1", "2"] {
        h.input(text(value, Transition::Fade, 0.2));
        h.settle();
    }
    h.input(text("2", Transition::Fade, 1.));
    h.tick(15);
    let alpha = h.samples("value")[0].alpha;
    assert!(alpha > 0.2 && alpha < 1.);
    h.input(text("3", Transition::Instant, 1.));
    near(h.samples("value")[0].alpha, alpha);
}

#[test]
fn instant_text_keeps_the_entry_fade_and_live_migration() {
    let mut h = Host::new(false);
    let views = ActivityViews {
        compact_trailing: Some(View::symbol("Clock")),
        ..Default::default()
    };
    h.input(snapshot("a", 0, None, views));
    h.settle();
    // 已有 Activity 新增的文字也用 Fade 入场，换字不能跳过余下的入场过程。
    h.update("a", "1", Transition::Numeric);
    h.tick(15);
    let entering = &h.samples("value")[0];
    assert!(entering.alpha > 0. && entering.alpha < 1.);
    h.update("a", "2", Transition::Instant);
    let updated = &h.samples("value")[0];
    assert_eq!(updated.text, "2");
    near(updated.alpha, entering.alpha);
    near(updated.scale, entering.scale);
    h.settle();
    h.open();
    h.tick(75);
    let before = &h.samples("value")[0];
    h.update("a", "3", Transition::Instant);
    let after = h.samples("value");
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].text, "3");
    assert_eq!(after[0].rect, before.rect);
    near(after[0].scale, before.scale);
    assert!(h.tick(10));
    assert_ne!(h.samples("value")[0].rect, before.rect);
}

#[test]
fn keyed_plain_text_reverses_size_in_one_layer_without_remeasuring_frames() {
    let mut h = Host::new(false);
    let publish = |h: &mut Host, style| {
        h.input(Input::Command(HostCommand::Upsert(Box::new(
            ActivitySnapshot {
                id: ActivityId::new("sample", "focus"),
                channel: "default".into(),
                priority: 0,
                active: false,
                prevent_auto_hide: false,
                accent: None,
                views: ActivityViews {
                    compact_leading: Some(View::text("A", style).key("line")),
                    ..Default::default()
                },
            },
        ))));
    };
    let size = |h: &Host| {
        let layers = h.samples("line");
        assert_eq!(layers.len(), 1);
        assert_eq!((layers[0].alpha, layers[0].blur), (1., 0.));
        layers[0].font_size.unwrap()
    };
    publish(&mut h, TextStyle::Caption);
    h.settle();
    publish(&mut h, TextStyle::Title);
    h.tick(60);
    let middle = size(&h);
    assert!(11. < middle && middle < 15.);
    publish(&mut h, TextStyle::Caption);
    near(size(&h), middle);
    let measured = h.measured.get();
    h.settle();
    near(size(&h), 11.);
    assert_eq!(h.measured.get(), measured);
}

#[test]
fn local_color_changes_transition_as_one_run_without_remeasuring_animation_frames() {
    use island_core::view::{TextSpan, Truncate, ViewKind};
    for reduced in [false, true] {
        let mut h = Host::new(reduced);
        for color in [Color::SEMANTIC_WARNING, Color::SEMANTIC_POSITIVE] {
            let mut value =
                View::text_with("90%", TextStyle::Metric, None, Some(Transition::Numeric));
            let ViewKind::Text(t) = &mut value.kind else {
                unreachable!()
            };
            t.truncate = Truncate::Middle;
            t.spans = [TextSpan {
                range: 0..2,
                color: Some(color),
                highlight: true,
                progress: None,
            }]
            .into();
            h.input(Input::Command(HostCommand::Upsert(Box::new(
                ActivitySnapshot {
                    id: ActivityId::new("sample", "rich"),
                    channel: "default".into(),
                    priority: 0,
                    active: false,
                    prevent_auto_hide: false,
                    accent: None,
                    views: ActivityViews {
                        compact_leading: Some(value.key("value")),
                        ..Default::default()
                    },
                },
            ))));
            let measured = h.measured.get();
            if color == Color::SEMANTIC_POSITIVE {
                h.tick(if reduced { 5 } else { 50 });
                let s = h.single_value();
                assert_eq!((s.glyph, s.window), (None, None));
                assert_eq!((s.alpha, s.scale), (1., 1.));
                assert!(h.stage.is_settled(), "只改颜色不应启动换字动画");
            }
            h.settle();
            assert_eq!(h.samples("value").len(), 1);
            assert_eq!(h.measured.get(), measured);
            assert!(!h.tick(1000));
        }
    }
}

#[test]
fn reduced_replacements_sample_only_the_content_alpha_spring() {
    for effect in [Transition::Numeric, Transition::Fade] {
        let mut h = Host::new(true);
        h.update("a", "11", effect);
        h.settle();
        let rect = h.samples("value")[0].rect;
        h.update("a", "22", effect);
        h.tick(2);
        let s = h.single_value();
        assert_eq!(s.text, "22");
        assert_eq!(s.rect, rect);
        assert_eq!((s.scale, s.glyph, s.window), (1., None, None));
        near(s.alpha, 0.72 + 0.28 * critical_step(0.10, 0.002));
        h.settle();
        assert_eq!(h.samples("value")[0].text, "22");
        assert!(!h.tick(1000));
    }
}

#[test]
fn enabling_reduced_motion_during_a_digit_roll_never_stacks_two_digits() {
    let mut h = Host::new(false);
    h.update("a", "8", Transition::Numeric);
    h.settle();
    h.update("a", "9", Transition::Numeric);
    h.tick(24);
    let rolling = h.samples("value");
    assert_eq!(rolling.len(), 2);
    assert!(rolling.iter().all(|s| s.window.is_some() && s.blur == 0.));
    h.input(Input::ReducedMotion(true));
    let new = h.single_value();
    assert_eq!(new.text, "9");
    assert_eq!((new.scale, new.window, new.glyph), (1., None, None));
    h.tick(12);
    let moving = h.single_value();
    assert_eq!(moving.rect, new.rect);
    assert!(moving.alpha > new.alpha);
    h.settle();
    assert_eq!(h.samples("value")[0].glyph, None);
    h.input(Input::ReducedMotion(false));
    h.update("a", "7", Transition::Numeric);
    h.tick(8);
    let rolling = h.samples("value");
    assert_eq!(rolling.len(), 2);
    assert!(rolling.iter().all(|s| s.window.is_some() && s.blur == 0.));
}

#[test]
fn switching_motion_policy_during_a_replacement_keeps_one_clear_run() {
    let mut h = Host::new(false);
    h.update("a", "old", Transition::Fade);
    h.settle();
    h.update("a", "new", Transition::Fade);
    h.tick(45);
    let before = h.single_value();
    assert!(before.alpha < 1.);
    h.input(Input::ReducedMotion(true));
    near(h.single_value().alpha, before.alpha);
    h.tick(4);
    h.input(Input::ReducedMotion(false));
    h.tick(4);
    let after = h.single_value();
    assert_eq!(after.text, "new");
    assert!(after.alpha > before.alpha);
    assert_eq!(after.scale, 1.);
    h.settle();
    assert!(!h.tick(1000));
}

#[test]
fn reduced_button_press_uses_the_micro_spring_without_scaling_its_child() {
    let mut h = Host::new(true);
    h.update("a", "value", Transition::Fade);
    h.settle();
    h.open();
    h.settle();
    let button = h.samples("action")[0].rect;
    h.input(Input::Down(button.midpoint(), Gesture::Left));
    h.tick(1);
    let pressed = &h.samples("action")[0];
    assert_eq!(pressed.rect, button);
    near(pressed.button, 2. * critical_step(0.08, 0.001));
    h.stage
        .draw_commands(|c| assert_eq!((c.scale, c.blur), (1., 0.)));
    h.input(Input::ReducedMotion(false));
    h.tick(10);
    assert!(h.samples("action")[0].rect.width < button.width);
    h.input(Input::ReducedMotion(true));
    assert_eq!(h.samples("action")[0].rect, button);
}

#[test]
fn the_new_title_waits_for_the_migrating_mark_to_clear_its_slot() {
    for (compact, leading) in [
        (
            View::text("T", TextStyle::Title),
            View::text("T", TextStyle::Kpi),
        ),
        (View::canvas(22., 22., []), View::canvas(58., 58., [])),
    ] {
        let mut h = Host::new(false);
        let views = ActivityViews {
            compact_leading: Some(compact.key("mark")),
            expanded: ExpandedViews {
                size: ExpandedSize::S,
                leading: Some(leading.key("mark")),
                center: Some(View::text("Translating…", TextStyle::Title).key("title")),
                ..Default::default()
            },
            ..Default::default()
        };
        h.input(snapshot("a", 0, None, views));
        h.settle();
        h.open();
        for _ in 0..42 {
            h.tick(10);
            let mark = h.samples("mark")[0].rect;
            if let Some(title) = h.samples("title").first() {
                assert!(title.rect.x >= mark.right() + 4., "t={}", h.now);
            }
        }
        assert!(h.samples("title")[0].alpha > 0.99);
        h.input(Input::OutsideDown);
        let mut previous = 1.;
        for _ in 0..42 {
            h.tick(10);
            let title = h.samples("title");
            if let Some(title) = title.first() {
                assert!(title.rect.x >= h.samples("mark")[0].rect.right() + 4.);
                assert!(title.alpha <= previous);
                previous = title.alpha;
            }
        }
        assert!(h.samples("title").is_empty());
    }
}

#[test]
fn expanded_labels_fit_the_moving_contour_before_becoming_visible_or_clickable() {
    let mut h = Host::new(false);
    let label = View::text("Show all messages in this conversation", TextStyle::Label).key("label");
    let mut views = ActivityViews {
        compact_leading: Some(View::symbol("Clock")),
        ..Default::default()
    };
    views.expanded.bottom = Some(View::button(label));
    h.input(snapshot("a", 0, None, views));
    h.settle();
    h.open();
    for opening in [true, false] {
        if !opening {
            h.input(Input::OutsideDown);
        }
        for _ in 0..50 {
            h.tick(8);
            let blobs = &h.stage.frame().blobs;
            h.stage.draw_commands(|c| {
                if matches!(c.paint, Paint::Text(_))
                    || c.interactive && matches!(c.paint, Paint::Button(_))
                {
                    let contour = blobs.iter().find(|b| &b.id == c.blob).unwrap().contour;
                    for x in [c.rect.x, c.rect.right()] {
                        for y in [c.rect.y, c.rect.bottom()] {
                            assert!(contour.sdf(Point::new(x, y)) <= 0., "t={}", h.now);
                        }
                    }
                }
            });
        }
        h.settle();
        assert_eq!(h.samples("label").len(), usize::from(opening));
    }
}

#[test]
fn activity_and_expanded_delays_are_one_shot_and_do_not_measure_on_frames() {
    let mut h = Host::new(false);
    h.update("a", "12", Transition::Fade);
    assert_eq!(h.stage.next_deadline(), Some(Duration::from_millis(60)));
    h.tick(50);
    h.tick(10);
    assert!(h.samples("value").is_empty());
    let count = h.measured.get();
    h.tick(1);
    let first = h.single_value();
    assert!(first.alpha > 0. && first.alpha < 0.01);
    assert_eq!(first.scale, 1.);
    h.settle();
    assert_eq!(h.measured.get(), count);
    h.open();
    let count = h.measured.get();
    h.tick(49);
    assert!(h.samples("action").is_empty());
    h.tick(2);
    assert!(h.samples("action")[0].alpha > 0.);
    h.settle();
    assert_eq!(h.measured.get(), count);
    h.input(Input::OutsideDown);
    h.tick(10);
    let fading = h.samples("action")[0].alpha;
    assert!(fading > 0. && fading < 1.);
    h.settle();
    assert!(h.samples("action").is_empty());
    h.input(Input::Command(HostCommand::End(ActivityId::new(
        "sample", "a",
    ))));
    h.tick(10);
    let exiting = h.single_value();
    assert!(exiting.alpha < 1.);
    assert_eq!(exiting.scale, 1.);
    h.settle();
    assert!(!h.tick(600_000));
    assert_eq!(h.stage.next_deadline(), None);
}

#[test]
fn themed_digit_roll_and_migration_use_resolved_line_height_and_size() {
    let mut h = Host::new(false);
    let mut theme = Theme {
        font_scale: Some(1.25),
        ..Default::default()
    };
    std::sync::Arc::make_mut(&mut theme.typography).insert(
        TextStyle::Metric,
        Typography {
            font_size: Some(12.),
            line_height: Some(16.),
            ..Default::default()
        },
    );
    h.input(Input::Theme(Some(theme.into())));
    h.update("a", "8", Transition::Numeric);
    h.settle();
    near(h.single_value().font_size.unwrap(), 15.);
    h.update("a", "9", Transition::Numeric);
    h.tick(16);
    let [a, b]: [Sample; 2] = h.samples("value").try_into().unwrap();
    near((b.rect.y - a.rect.y).abs(), 20.);
    near(a.alpha + b.alpha, 1.);
    h.settle();

    // 迁移首帧延续原字号，随后落到只继承全局倍率的 kpi 字号。
    h.open();
    near(h.single_value().font_size.unwrap(), 15.);
    h.settle();
    near(h.single_value().font_size.unwrap(), 30.);
    h.input(Input::Theme(None));
    h.settle();
    near(h.single_value().font_size.unwrap(), 24.);
}

#[test]
fn numeric_rolls_only_changed_columns_in_the_direction_of_the_whole_value() {
    let mut h = Host::new(false);
    h.update("a", "109", Transition::Numeric);
    h.settle();
    h.update("a", "110", Transition::Numeric);
    let samples = h.samples("value");
    assert_eq!(samples.len(), 3, "全透明的入场数字不用绘制");
    let old = samples.iter().find(|s| s.glyph == Some('9')).unwrap();
    near(old.rect.y, old.window.unwrap().y);
    h.tick(16);
    let samples = h.samples("value");
    assert_eq!(samples.len(), 5);
    let old = samples.iter().find(|s| s.glyph == Some('9')).unwrap();
    let new = samples.iter().find(|s| s.glyph == Some('0')).unwrap();
    assert!(old.rect.y < old.window.unwrap().y && new.rect.y > new.window.unwrap().y);
    near(
        new.rect.y - old.rect.y,
        TextStyle::Metric.metrics().line_height,
    );
    assert!(samples.iter().all(|s| s.blur == 0.));
    assert_eq!(
        samples
            .iter()
            .filter(|s| s.glyph == Some('1') && s.window.is_none() && s.blur == 0.)
            .count(),
        1
    );
    // Reverse before the previous roll settles, then supersede it again. No third layer queues up.
    for value in ["108", "107", "106", "105"] {
        h.update("a", value, Transition::Numeric);
        assert!(h.samples("value").len() <= 6);
        h.tick(10);
    }
    let samples = h.samples("value");
    let latest = samples.iter().find(|s| s.glyph == Some('5')).unwrap();
    assert!(latest.rect.y < latest.window.unwrap().y);
    h.settle();
    assert_eq!(h.samples("value").len(), 3);
    assert!(h.samples("value").iter().all(|s| s.blur == 0.));
}

#[test]
fn interrupted_kpi_rolls_keep_the_visible_digits_a_line_apart() {
    let mut h = Host::new(false);
    h.update("a", "8", Transition::Numeric);
    h.settle();
    h.open();
    h.settle();
    let mut pairs = 0;
    for value in ["9", "8", "6", "7", "2", "4"] {
        h.update("a", value, Transition::Numeric);
        for _ in 0..8 {
            h.tick(8);
            let digits = h.samples("value");
            assert!((1..=2).contains(&digits.len()));
            assert!(digits.iter().all(|s| s.blur == 0. && s.alpha > 0.));
            if let [a, b] = digits.as_slice() {
                near(
                    (a.rect.y - b.rect.y).abs(),
                    TextStyle::Kpi.metrics().line_height,
                );
                pairs += 1;
            }
        }
    }
    assert!(pairs > 8);
    h.settle();
    assert_eq!(h.samples("value")[0].glyph, Some('4'));
    assert!(!h.tick(1000));
}

#[test]
fn fade_and_interrupted_font_migration_have_one_clear_screen_instance() {
    let mut h = Host::new(false);
    h.update("a", "old", Transition::Fade);
    h.settle();
    h.update("a", "new", Transition::Fade);
    assert!(h.stage.next_deadline().is_none());
    h.tick(50);
    let before = h.single_value();
    assert_eq!(before.text, "new");
    assert_eq!(before.scale, 1.);
    assert!(before.alpha > 0.72 && before.alpha < 1.);
    h.open();
    let after = h.single_value();
    near(after.rect.midpoint().x, before.rect.midpoint().x);
    near(after.rect.midpoint().y, before.rect.midpoint().y);
    near(after.scale, before.scale * 13. / 24.);
    for _ in 0..5 {
        h.tick(10);
        h.single_value();
    }
    let before = h.samples("value")[0].rect;
    h.input(Input::OutsideDown);
    let after = h.samples("value")[0].rect;
    near(after.midpoint().x, before.midpoint().x);
    near(after.midpoint().y, before.midpoint().y);
    for _ in 0..80 {
        h.tick(10);
        assert_eq!(h.samples("value").len(), 1);
    }
    assert!(h.stage.is_settled());
}

#[test]
fn reduced_migration_fades_at_two_stationary_positions_and_disables_digit_effects() {
    let mut h = Host::new(true);
    h.update("a", "123", Transition::Numeric);
    h.settle();
    let src = h.samples("value")[0].rect;
    h.open();
    let mut destination = None;
    for _ in 0..100 {
        h.tick(10);
        let samples = h.samples("value");
        assert!(samples.len() <= 1);
        if let Some(s) = samples.first() {
            assert!(s.glyph.is_none() && s.blur == 0. && s.scale == 1.);
            if matches!(s.blob, BlobId::Expanded(_)) {
                assert_eq!(*destination.get_or_insert(s.rect), s.rect);
            } else {
                assert_eq!(src, s.rect);
            }
        }
    }
    assert!(destination.unwrap().y > src.y);
    assert!(
        h.stage
            .frame()
            .clusters
            .iter()
            .all(|c| c.couplings().is_empty())
    );
    h.update("a", "120", Transition::Numeric);
    h.tick(10);
    let s = h.single_value();
    assert_eq!((s.glyph, s.scale), (None, 1.));
}

#[test]
fn replacing_an_activity_never_migrates_its_key_to_the_next_activity() {
    let mut h = Host::new(false);
    h.update("first", "same", Transition::Fade);
    h.settle();
    h.input(Input::Command(HostCommand::End(ActivityId::new(
        "sample", "first",
    ))));
    h.update("second", "same", Transition::Fade);
    h.tick(30);
    let second = Owner::Activity(ActivityId::new("sample", "second"));
    let s = h.single_value();
    assert_eq!(s.owner, second);
    assert!(s.alpha < 1.);
    h.tick(40);
    assert_eq!(h.single_value().owner, second);
    h.settle();
    assert_eq!(h.single_value().owner, second);
}

#[test]
fn fade_changes_text_opacity_and_button_feedback_keeps_its_geometry() {
    let mut h = Host::new(false);
    h.update("a", "one", Transition::Fade);
    h.settle();
    let before = h.samples("value")[0].rect;
    h.update("a", "two", Transition::Fade);
    h.tick(1);
    let s = h.single_value();
    assert_eq!(s.rect, before);
    assert_eq!(s.scale, 1.);
    assert!(s.alpha < 1.);
    h.open();
    h.settle();
    let button = h.samples("action")[0].rect;
    h.input(Input::Move(button.midpoint()));
    h.settle();
    near(h.samples("action")[0].button, 1.);
    h.input(Input::Down(button.midpoint(), Gesture::Left));
    h.settle();
    let hit = &h.samples("action")[0];
    near(hit.button, 2.);
    near(hit.rect.width, button.width * 0.94);
    assert_eq!(hit.rect.midpoint(), button.midpoint());
    h.input(Input::ReducedMotion(true));
    h.settle();
    near(h.samples("action")[0].rect.width, button.width);
}

#[test]
fn a_burst_of_replacements_preserves_opacity_and_never_accumulates_old_ink() {
    let mut h = Host::new(false);
    h.update("a", "AAA", Transition::Fade);
    h.settle();
    h.update("a", "BBB", Transition::Fade);
    h.tick(40);
    h.tick(40);
    for value in ["AAA", "CCC", "DDD", "AAA"] {
        let alpha = h.samples("value")[0].alpha;
        h.update("a", value, Transition::Fade);
        let s = h.single_value();
        assert_eq!(s.text, value);
        near(s.alpha, alpha);
        h.tick(10);
    }
    h.settle();
    assert_eq!(h.samples("value")[0].text, "AAA");
}

#[test]
fn fully_migrated_anchor_is_absorbed_only_in_full_motion_and_accepts_returning_content() {
    for reduced in [false, true] {
        let mut h = Host::new(reduced);
        let value = |style| Some(View::text("x", style).key("value"));
        h.input(Input::Command(HostCommand::Upsert(Box::new(
            ActivitySnapshot {
                id: ActivityId::new("sample", "a"),
                priority: 0,
                channel: "default".into(),
                active: false,
                prevent_auto_hide: false,
                accent: None,
                views: ActivityViews {
                    compact_leading: value(TextStyle::Label),
                    expanded: ExpandedViews {
                        center: value(TextStyle::Title),
                        bottom: Some(
                            View::text("only in Expanded", TextStyle::Caption).key("bottom"),
                        ),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            },
        ))));
        h.settle();
        h.open();
        // 锚点被吸收后不能因透明度回弹再次成为整簇的光栅参照。
        let mut absorbed = false;
        for _ in 0..150 {
            h.tick(7);
            let only_expansion = h.stage.frame().blobs.len() == 1;
            assert!(!absorbed || only_expansion);
            absorbed = only_expansion;
        }
        assert!(h.stage.is_settled());
        let blobs = &h.stage.frame().blobs;
        if reduced {
            let [anchor, expanded] = blobs.as_slice() else {
                panic!("reduced motion keeps the empty anchor");
            };
            near(
                expanded.contour.rect().y - anchor.contour.rect().bottom(),
                6.,
            );
        } else {
            assert_eq!(blobs.len(), 1);
        }
        let before = h.samples("value")[0].rect;
        let bottom = h.samples("bottom")[0].rect;
        h.input(Input::OutsideDown);
        let samples = h.samples("value");
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].alpha, 1.);
        near(before.midpoint().y, samples[0].rect.midpoint().y);
        if reduced {
            assert_eq!(h.samples("bottom")[0].rect, bottom);
            h.tick(10);
            assert_eq!(h.samples("value")[0].rect, before);
            assert_eq!(h.samples("bottom")[0].rect, bottom);
        }
        h.settle();
        assert_eq!(h.samples("value")[0].blob, BlobId::Anchor(Anchor::Dock));
    }
}

#[test]
fn expanded_text_follows_the_returning_anchor_without_blur() {
    let mut h = Host::new(false);
    let activity = |extra| {
        let title = || Some(View::text("今日活动", TextStyle::Title).key("title"));
        snapshot(
            "a",
            0,
            None,
            ActivityViews {
                compact_leading: title(),
                compact_trailing: extra,
                expanded: ExpandedViews {
                    center: title(),
                    ..Default::default()
                },
                ..Default::default()
            },
        )
    };
    h.input(activity(None));
    h.settle();
    h.open();
    h.settle();
    let before = &h.samples("title")[0];
    assert_eq!(before.blur, 0.);
    // 新增的符号留在锚点，展开体整体下移，标题自身的局部坐标不变。
    h.input(activity(Some(View::symbol("Clock"))));
    h.tick(32);
    let during = &h.samples("title")[0];
    assert!(during.rect.y > before.rect.y && during.blur == 0.);
    h.settle();
    let after = &h.samples("title")[0];
    assert!(after.rect.y > during.rect.y && after.blur == 0.);
}

#[test]
fn immediate_timeout_cannot_leave_a_stale_expanded_blob_after_pointer_reconciliation() {
    let mut h = Host::new(false);
    h.input(Input::Move(Point::new(10., 600.)));
    let mut alert = AlertSnapshot::new(ActivityId::new("sample", "zero"), ActivityViews::default());
    alert.duration = Some(Duration::ZERO);
    h.input(Input::Command(HostCommand::Alert(Box::new(alert))));
    h.settle();
    assert!(!h.stage.arbiter().decision().any_expanded());
    assert!(
        h.stage
            .frame()
            .blobs
            .iter()
            .all(|b| !matches!(b.id, BlobId::Expanded(_)))
    );
    assert_eq!(h.stage.next_deadline(), None);
}

#[test]
fn switching_segments_retargets_one_expansion_and_returns_each_key_to_its_activity() {
    let mut h = Host::new(false);
    let owner = |id: &str| Owner::Activity(ActivityId::new("sample", id));
    let dock = BlobId::Anchor(Anchor::Dock);
    let expanded = BlobId::Expanded(Anchor::Dock);
    let segment = |h: &Host, name: &str| {
        h.stage
            .segments(&dock)
            .find(|s| *s.owner == owner(name))
            .unwrap()
            .rect
    };
    let contour = |h: &Host| {
        h.stage
            .frame()
            .blobs
            .iter()
            .find(|b| b.id == expanded)
            .unwrap()
            .contour
    };
    let click = |h: &mut Host, p| {
        h.input(Input::Down(p, Gesture::Left));
        h.input(Input::Up(p));
    };
    h.update("a", "alpha", Transition::Fade);
    h.update("b", "beta", Transition::Fade);
    h.settle();
    let pressed = segment(&h, "a");
    click(&mut h, pressed.midpoint());
    assert_eq!(contour(&h).rect(), pressed);
    h.settle();
    assert_eq!(h.stage.frame().blobs.len(), 2);
    near(
        contour(&h).rect().y
            - h.stage
                .frame()
                .blobs
                .iter()
                .find(|b| b.id == dock)
                .unwrap()
                .contour
                .rect()
                .bottom(),
        6.,
    );
    near(contour(&h).center.x, segment(&h, "a").midpoint().x);
    // A newer sibling snapshot reaches its live Compact Slot while the first member stays expanded.
    h.update("b", "BETA", Transition::Fade);
    h.settle();
    let values = h.samples("value");
    assert_eq!(values.len(), 2);
    assert!(
        values
            .iter()
            .any(|v| v.owner == owner("b") && v.blob == dock && v.text == "BETA")
    );
    assert!(
        values
            .iter()
            .any(|v| v.owner == owner("a") && v.blob == expanded)
    );
    let old = contour(&h);
    let next = segment(&h, "b").midpoint();
    click(&mut h, next);
    assert_eq!(contour(&h), old);
    for v in &values {
        let current = h
            .samples("value")
            .into_iter()
            .find(|s| s.owner == v.owner)
            .unwrap();
        near(current.rect.midpoint().distance(v.rect.midpoint()), 0.);
    }
    h.tick(16);
    let first_step = contour(&h).center.x;
    h.settle();
    let dest = contour(&h).center.x;
    assert!(dest < first_step && first_step < old.center.x);
    near(dest, segment(&h, "b").midpoint().x);
    assert_eq!(h.stage.frame().blobs.len(), 2);
    let current = h.samples("value");
    assert_eq!(current.len(), 2);
    assert!(
        current
            .iter()
            .any(|s| s.owner == owner("a") && s.blob == dock && s.text == "alpha")
    );
    assert!(
        current
            .iter()
            .any(|s| s.owner == owner("b") && s.blob == expanded && s.text == "BETA")
    );
}

#[test]
fn narrow_work_area_constrains_the_xl_layout_before_positioning_it() {
    use island_core::arbiter::{ChannelOverride, PluginPolicy};
    let mut h = Host::new(false);
    h.input(Input::Viewport(Viewport {
        monitor: Rect::new(0., 0., 500., 800.),
        work: Rect::new(48., 0., 452., 800.),
    }));
    let mut policy = PluginPolicy::default();
    policy.overrides.insert(
        "alert".into(),
        ChannelOverride {
            level: Some(InterruptionLevel::Prominent),
            ..Default::default()
        },
    );
    h.input(Input::Configure("sample".into(), policy));
    h.input(Input::Command(HostCommand::Alert(Box::new(
        AlertSnapshot::new(ActivityId::new("sample", "x"), ActivityViews::default()),
    ))));
    h.settle();
    let rect = h
        .stage
        .frame()
        .blobs
        .iter()
        .find(|b| matches!(b.id, BlobId::Expanded(_)))
        .unwrap()
        .contour
        .rect();
    assert_eq!((rect.x, rect.right()), (56., 492.));
}

#[test]
fn disappearing_most_significant_digit_has_its_own_column() {
    for (from, to) in [("100", "99"), ("10%", "9%")] {
        let mut h = Host::new(false);
        h.update("a", from, Transition::Numeric);
        h.settle();
        h.update("a", to, Transition::Numeric);
        for _ in 0..4 {
            h.tick(5);
            let samples = h.samples("value");
            let removed = samples.iter().find(|s| s.glyph == Some('1')).unwrap();
            let leftmost = samples
                .iter()
                .filter(|s| s.glyph == Some('9'))
                .map(|s| s.rect.x)
                .reduce(f32::min)
                .unwrap();
            assert!(
                removed.rect.right() <= leftmost + 0.002,
                "{from} → {to}: {samples:?}"
            );
            assert!(removed.window.is_some());
        }
        h.settle();
        assert_eq!(h.samples("value").len(), to.chars().count());
    }
}

fn snapshot(id: &str, priority: u8, accent: Option<Color>, views: ActivityViews) -> Input {
    Input::Command(HostCommand::Upsert(Box::new(ActivitySnapshot {
        id: ActivityId::new("sample", id),
        channel: "default".into(),
        priority,
        active: false,
        prevent_auto_hide: false,
        accent,
        views,
    })))
}

fn busy(indicator: View) -> Input {
    snapshot(
        "work",
        1,
        Some(Color::SEMANTIC_POSITIVE),
        ActivityViews {
            compact_leading: Some(indicator.key("busy")),
            compact_trailing: Some(View::text("同步", TextStyle::Label)),
            expanded: ExpandedViews {
                leading: Some(View::spinner(Some(48.), None).key("busy")),
                ..Default::default()
            },
            ..Default::default()
        },
    )
}

fn spinner_phase(h: &Host) -> f32 {
    let mut phase = None;
    h.stage.draw_commands(|c| {
        if matches!(c.paint, Paint::Spinner(_)) {
            assert!(c.progress.is_none() && phase.replace(c.phase).is_none());
        }
    });
    phase.expect("仅有一个可见圆弧")
}

#[test]
fn transparent_parent_snaps_hidden_tracks_but_preserves_the_visible_fade() {
    let update = |size, opacity| {
        busy(
            View::hstack(
                0.,
                vec![
                    View::spinner(Some(size), None).key("spin"),
                    View::ring(size / 22., None),
                    View::text(if size == 22. { "A" } else { "B" }, TextStyle::Label),
                ],
            )
            .frame(Some(80.), Some(22.))
            .opacity(opacity),
        )
    };
    for reduced in [false, true] {
        let mut h = Host::new(reduced);
        h.input(update(22., 1.));
        for _ in 0..100 {
            h.tick(10);
        }
        h.input(update(22., 0.));
        h.tick(16);
        let alpha = h.samples("spin")[0].alpha;
        assert!(alpha > 0. && alpha < 1.);
        h.settle();
        h.input(update(14., 0.));
        h.tick(7);
        assert!(h.stage.is_settled() && h.stage.next_deadline().is_none());
        assert!(!h.tick(1000) && h.samples("spin").is_empty());
        h.input(update(14., 1.));
        h.tick(7);
        near(h.samples("spin")[0].rect.width, 14.);
        h.stage.draw_commands(|c| {
            if matches!(c.paint, Paint::Ring(_)) {
                near(c.progress.unwrap(), 14. / 22.);
            }
        });
    }
}

#[test]
fn spinner_sleeps_only_behind_fully_opaque_canvas_ink() {
    let fill = |width, color: Color| {
        View::canvas(
            22.,
            22.,
            [CanvasOp::Rect {
                rect: Rect::new(0., 0., width, 22.),
                corner: 0.,
                color: color.into(),
            }],
        )
    };
    let solid = fill(22., Color::TEXT_PRIMARY);
    let clipped = |width| {
        let island_core::view::ViewKind::Canvas(canvas) = &solid.kind else {
            unreachable!()
        };
        View::canvas(
            22.,
            22.,
            [CanvasOp::Clip {
                rect: Rect::new(1., 1., width, 20.),
                ops: [CanvasOp::Clip {
                    rect: Rect::new(2., 2., 18., 18.),
                    ops: canvas.ops.clone(),
                }]
                .into(),
            }],
        )
    };
    let spinner = View::spinner(Some(12.), None).key("spin");
    let covered = |layer| busy(View::zstack(Align::Center, vec![spinner.clone(), layer]));
    let mut h = Host::new(false);
    h.input(covered(solid.clone()));
    h.settle();
    let revision = h.stage.frame().blobs[0].content_revision;
    assert!((0..1440).all(|_| !h.tick(7)));
    assert_eq!(h.stage.frame().blobs[0].content_revision, revision);
    h.input(covered(clipped(20.)));
    h.settle();
    assert!(!h.tick(7));
    h.input(Input::Theme(Some(
        island_core::theme::Theme {
            colors: std::sync::Arc::new([(Color::TEXT_PRIMARY, Color::rgba(0))].into()),
            ..Default::default()
        }
        .into(),
    )));
    h.tick(7);
    let before = spinner_phase(&h);
    assert!(h.tick(7));
    assert_ne!(spinner_phase(&h), before);
    h.input(Input::Theme(None));
    h.settle();
    assert!(!h.tick(7));
    for input in [
        covered(clipped(10.)),
        covered(solid.clone().opacity(0.99)),
        covered(fill(22., Color::TEXT_SECONDARY)),
        covered(fill(15., Color::TEXT_PRIMARY)),
        covered(View::canvas(
            22.,
            22.,
            [CanvasOp::Path {
                points: [(0., 0.), (22., 0.), (22., 22.), (0., 22.)].into(),
                width: 1.,
                closed: true,
                fill: false,
                color: Color::TEXT_PRIMARY.into(),
            }],
        )),
        busy(View::zstack(Align::Center, vec![solid, spinner])),
    ] {
        h.input(input);
        for _ in 0..100 {
            h.tick(10);
        }
        let before = spinner_phase(&h);
        assert!(h.tick(7));
        assert_ne!(spinner_phase(&h), before);
    }
}

#[test]
fn changing_the_spinner_period_keeps_its_phase_without_starting_a_second_clock() {
    let mut h = Host::new(true);
    h.input(busy(View::spinner(None, None)));
    h.settle();
    h.input(Input::ReducedMotion(false));
    h.tick(300);
    near(spinner_phase(&h), 0.25);
    let mut theme = island_core::theme::Theme::default();
    theme.transitions.spinner_period_ms = 400.;
    h.input(Input::Theme(Some(theme.into())));
    near(spinner_phase(&h), 0.25);
    h.tick(100);
    near(spinner_phase(&h), 0.50);
    h.input(Input::ReducedMotion(true));
    h.settle();
    assert!(!h.tick(1000));
}

#[test]
fn spinner_uses_elapsed_frame_time_and_sleeps_under_reduced_motion() {
    for hz in [60, 120, 144, 240] {
        let mut h = Host::new(true);
        h.input(busy(View::spinner(None, None)));
        h.settle();
        assert_eq!(spinner_phase(&h), 0.);
        h.input(Input::ReducedMotion(false));
        let measurements = h.measured.get();
        let mut timing = Vec::with_capacity(hz * 2);
        let dt = 1. / hz as f32;
        let mut last = spinner_phase(&h);
        for tick in 1..=hz * 2 {
            let now =
                Duration::from_millis(h.now) + Duration::from_secs_f64(tick as f64 / hz as f64);
            let revision = h.stage.frame().blobs[0].content_revision;
            let start = std::time::Instant::now();
            assert!(h.stage.advance(dt, now));
            let phase = spinner_phase(&h);
            timing.push(start.elapsed());
            assert_ne!(h.stage.frame().blobs[0].content_revision, revision);
            assert!(h.stage.frame().clusters[0].dirty);
            assert_eq!(h.stage.next_deadline(), None);
            assert!(((phase - last).rem_euclid(1.) - dt / 1.2).abs() < 1e-6);
            last = phase;
        }
        h.now += 2000;
        near(last, 2. / 3.);
        assert_eq!(h.measured.get(), measurements);
        h.input(Input::ReducedMotion(true));
        h.settle();
        assert_eq!(spinner_phase(&h), last);
        assert_eq!(h.stage.next_deadline(), None);
        let idle = (0..600).filter(|_| h.tick(1000)).count();
        assert_eq!(idle, 0);
        timing.sort_unstable();
        let p99 = timing[(timing.len() * 99).div_ceil(100) - 1];
        eprintln!(
            "spinner {hz} Hz: 2s={} frames, advance+commands p99={p99:?}, reduced 600s={idle} frames",
            timing.len()
        );
    }
}

#[test]
fn spinner_migrates_once_and_invisible_or_replaced_ink_does_not_request_frames() {
    let mut h = Host::new(false);
    let spinner = View::spinner(None, None);
    h.input(busy(spinner.clone()));
    h.tick(60);
    assert!(h.samples("busy").is_empty());
    h.tick(20);
    let entry = &h.samples("busy")[0];
    assert!(entry.alpha > 0. && entry.alpha < 1. && entry.scale < 1.);
    for _ in 0..100 {
        h.tick(10);
    }
    let before = spinner_phase(&h);
    h.open();
    assert_eq!(spinner_phase(&h), before);
    h.tick(40);
    near((spinner_phase(&h) - before).rem_euclid(1.), 0.04 / 1.2);
    for _ in 0..100 {
        h.tick(10);
    }
    let expanded = &h.samples("busy")[0];
    assert_eq!(expanded.rect.width, 48.);
    assert_eq!(expanded.accent, Color::SEMANTIC_POSITIVE);
    h.input(Input::Hidden(true));
    h.stage.settle_occluded_hidden();
    assert!(h.stage.is_settled() && h.stage.next_deadline().is_none());
    assert!(!h.tick(600_000));
    h.input(Input::Hidden(false));
    for _ in 0..100 {
        h.tick(10);
    }
    assert!(!h.stage.is_settled());
    h.input(busy(View::ring(0.6, None)));
    h.tick(40);
    assert_eq!(h.samples("busy").len(), 2);
    h.settle();
    for invisible in [
        spinner.clone().opacity(0.),
        View::spinner(None, Some(Color::rgba(0x00ff0000))),
        View::spinner(Some(2.), None),
        spinner.clone().frame(Some(0.), None),
    ] {
        h.input(busy(invisible));
        h.settle();
        assert!(!h.tick(1000) && h.stage.next_deadline().is_none());
    }
    h.input(busy(spinner));
    h.tick(100);
    h.input(Input::Command(HostCommand::End(ActivityId::new(
        "sample", "work",
    ))));
    h.settle();
    assert!(!h.tick(1000) && h.stage.next_deadline().is_none());
}

#[test]
fn spinner_repaints_only_its_own_cluster_and_sleeps_behind_an_expansion() {
    let mut h = Host::new(false);
    h.update("dock", "42", Transition::Fade);
    h.input(Input::Restore(DetachedGroup {
        members: vec![ActivityId::new("sample", "work")],
        placement: Placement::clamped(0.5, 0.16),
    }));
    h.input(busy(View::spinner(None, None)));
    for _ in 0..150 {
        h.tick(10);
    }
    let frame = h.stage.frame();
    assert_eq!(frame.clusters.len(), 2);
    for cluster in &frame.clusters {
        let blob = &frame.blobs[cluster.blobs()[0]];
        assert_eq!(
            cluster.dirty,
            matches!(blob.id, BlobId::Anchor(Anchor::Detached(_)))
        );
    }
    h.open();
    h.settle();
    assert!(!h.tick(1000) && h.stage.next_deadline().is_none());
    let frozen = spinner_phase(&h);
    h.input(Input::OutsideDown);
    for _ in 0..100 {
        h.tick(10);
    }
    assert_ne!(spinner_phase(&h), frozen);
    assert!(!h.stage.is_settled());
}

#[test]
fn unchanged_ink_follows_the_live_slot_when_the_capsule_grows_and_shrinks() {
    for hot_switch in [false, true] {
        let mut h = Host::new(!hot_switch);
        let dock = BlobId::Anchor(Anchor::Dock);
        let owner = Owner::Activity(ActivityId::new("sample", "stay"));
        h.input(snapshot(
            "stay",
            1,
            None,
            ActivityViews {
                compact_leading: Some(View::symbol("Clock").key("stay")),
                ..Default::default()
            },
        ));
        h.settle();
        for growing in [true, false] {
            let start = h.samples("stay")[0].rect.midpoint();
            if growing {
                h.input(snapshot(
                    "wide",
                    2,
                    None,
                    ActivityViews {
                        compact_leading: Some(View::progress(0.5, None)),
                        compact_trailing: Some(View::progress(0.8, None)),
                        ..Default::default()
                    },
                ));
            } else {
                h.input(Input::Command(HostCommand::End(ActivityId::new(
                    "sample", "wide",
                ))));
            }
            assert_eq!(h.samples("stay")[0].rect.midpoint(), start);
            if hot_switch && growing {
                h.tick(16);
                let before = h.samples("stay")[0].rect;
                h.input(Input::ReducedMotion(true));
                assert_eq!(h.samples("stay")[0].rect, before);
            }
            h.tick(2);
            let first = h.samples("stay")[0].rect.midpoint();
            for _ in 0..80 {
                let s = &h.samples("stay")[0];
                let body = h.stage.frame().blobs.iter().find(|b| b.id == dock).unwrap();
                let slot = h.stage.segments(&dock).find(|s| s.owner == &owner).unwrap();
                let at = s.rect.midpoint();
                assert!(body.contour.sdf(at) < 0.);
                assert!(slot.rect.contains(at.x, at.y));
                assert_eq!((s.alpha, s.scale, s.blur), (1., 1., 0.));
                h.tick(4);
            }
            h.settle();
            let end = h.samples("stay")[0].rect.midpoint();
            assert!((end.x - start.x).abs() > 40.);
            if !hot_switch || !growing {
                near(
                    first.x,
                    start.x + (end.x - start.x) * critical_step(0.12, 0.002),
                );
            }
        }
    }
}

#[test]
fn reduced_expanded_opens_and_collapses_on_the_shape_spring_at_the_gap() {
    let mut h = Host::new(true);
    h.input(snapshot(
        "stay",
        1,
        None,
        ActivityViews {
            compact_leading: Some(View::symbol("Clock")),
            ..Default::default()
        },
    ));
    h.settle();
    let expansion = |h: &Host| {
        let b = h
            .stage
            .frame()
            .blobs
            .iter()
            .find(|b| b.id == BlobId::Expanded(Anchor::Dock))
            .unwrap();
        (b.contour.rect(), b.opacity, b.z)
    };
    let anchor = |h: &Host| {
        let b = h
            .stage
            .frame()
            .blobs
            .iter()
            .find(|b| b.id == BlobId::Anchor(Anchor::Dock))
            .unwrap();
        (b.contour.rect(), b.z)
    };
    h.open();
    let (small, _, _) = expansion(&h);
    near(small.y, anchor(&h).0.bottom() + 6.);
    h.tick(2);
    let opening = expansion(&h).0;
    h.settle();
    let large = expansion(&h).0;
    let step = critical_step(0.12, 0.002);
    near(
        opening.height,
        small.height + (large.height - small.height) * step,
    );
    near(
        opening.width,
        small.width + (large.width - small.width) * step,
    );
    h.input(Input::OutsideDown);
    h.tick(2);
    let (closing, alpha, z) = expansion(&h);
    assert!(z > anchor(&h).1);
    near(
        closing.height,
        large.height + (small.height - large.height) * step,
    );
    near(
        closing.width,
        large.width + (small.width - large.width) * step,
    );
    near(closing.y, anchor(&h).0.bottom() + 6.);
    near(alpha, 1. - step);
    h.open();
    let resumed = expansion(&h).0;
    near(resumed.height, closing.height);
    h.settle();
    assert_eq!(expansion(&h).0, large);
    h.input(Input::OutsideDown);
    h.settle();
    assert!(!h.tick(1000));
}

#[test]
fn reduced_detached_retires_in_place_with_a_shape_fade_and_a_content_fade() {
    let mut h = Host::new(true);
    let id = ActivityId::new("sample", "parked");
    h.input(Input::Restore(DetachedGroup {
        members: vec![id.clone()],
        placement: Placement::clamped(0.3, 0.4),
    }));
    h.input(snapshot(
        "parked",
        1,
        None,
        ActivityViews {
            compact_leading: Some(View::symbol("Clock").key("ink")),
            ..Default::default()
        },
    ));
    h.settle();
    let id_blob = BlobId::Anchor(h.stage.anchor_for(&id).unwrap());
    let blob = |h: &Host| {
        h.stage
            .frame()
            .blobs
            .iter()
            .find(|b| b.id == id_blob)
            .cloned()
            .unwrap()
    };
    let silhouette = blob(&h).contour;
    let ink = h.samples("ink")[0].rect;
    h.input(Input::Command(HostCommand::End(id)));
    h.tick(2);
    let b = blob(&h);
    assert_eq!(b.contour, silhouette);
    near(b.opacity, 1. - critical_step(0.12, 0.002));
    let s = &h.samples("ink")[0];
    assert_eq!((s.rect, s.scale, s.blur), (ink, 1., 0.));
    near(s.alpha, b.opacity * (1. - critical_step(0.10, 0.002)));
    h.settle();
    assert!(h.stage.frame().blobs.iter().all(|b| b.id != id_blob));
    assert!(!h.tick(1000));
}

#[test]
fn reducing_motion_clears_full_motion_entry_and_collapse_delays() {
    for delay in [60, 50, 20] {
        let mut h = Host::new(false);
        h.update("a", "old", Transition::Fade);
        if delay != 60 {
            h.settle();
            match delay {
                50 => h.open(),
                20 => h.input(Input::Command(HostCommand::End(ActivityId::new(
                    "sample", "a",
                )))),
                _ => unreachable!(),
            }
        }
        assert_eq!(
            h.stage.next_deadline(),
            Some(Duration::from_millis(h.now + delay))
        );
        h.tick(1);
        h.input(Input::ReducedMotion(true));
        assert_eq!(h.stage.next_deadline(), None);
        assert!(h.tick(1));
        h.settle();
        assert!(!h.tick(1000));
    }
}

#[test]
fn reduced_ordinary_content_follows_the_live_blob_during_hiding_and_work_area_changes() {
    let mut h = Host::new(true);
    let views = ActivityViews {
        compact_leading: Some(View::symbol("Clock").key("pin")),
        ..Default::default()
    };
    h.input(snapshot("primary", 90, None, views));
    h.settle();
    let pin = h.samples("pin")[0].rect.midpoint();
    let initial = h.dock_center();
    for input in [
        Input::Hidden(true),
        Input::Hidden(false),
        Input::Viewport(Viewport {
            monitor: Rect::new(0., 0., 1280., 720.),
            work: Rect::new(48., 0., 1232., 720.),
        }),
    ] {
        let starting = h
            .stage
            .frame()
            .blobs
            .iter()
            .find(|b| b.id == BlobId::Anchor(Anchor::Dock))
            .map(|b| b.contour.center);
        h.input(input);
        let mut centers = Vec::new();
        for _ in 0..40 {
            h.tick(5);
            for s in h.samples("pin") {
                let actual = s.rect.midpoint();
                let center = h.dock_center();
                near(actual.x - center.x, pin.x - initial.x);
                near(actual.y - center.y, pin.y - initial.y);
                assert_eq!(s.scale, 1.);
                centers.push(center);
            }
        }
        assert!(
            centers.len() > 1 && centers.windows(2).any(|w| w[0] != w[1]),
            "{starting:?}: {centers:?}"
        );
        h.settle();
    }
}

#[test]
fn reduced_same_key_replacement_tracks_the_moving_blob_in_one_layer() {
    let mut h = Host::new(true);
    let replace = |value| {
        snapshot(
            "primary",
            90,
            None,
            ActivityViews {
                compact_leading: Some(View::text(value, TextStyle::Metric).key("value")),
                ..Default::default()
            },
        )
    };
    h.input(replace("old"));
    h.settle();
    let start = h.dock_center();
    let text = h.samples("value")[0].rect.midpoint();
    h.input(Input::Viewport(Viewport {
        monitor: Rect::new(0., 0., 1280., 720.),
        work: Rect::new(48., 0., 1232., 720.),
    }));
    h.tick(8);
    h.input(replace("new"));
    let mut moving = false;
    let mut hiding = false;
    for frame in 0..10 {
        if frame == 4 {
            h.input(Input::Hidden(true));
        }
        h.tick(4);
        let layer = h.single_value();
        assert_eq!(layer.text, "new");
        let center = h.dock_center();
        moving |= center.x != start.x;
        hiding |= center.y < start.y;
        let p = layer.rect.midpoint();
        near(p.x - center.x, text.x - start.x);
        near(p.y - center.y, text.y - start.y);
        assert_eq!(layer.scale, 1.);
    }
    assert!(moving && hiding);
}

#[test]
fn enabling_reduced_motion_mid_migration_fades_at_interruption_and_destination() {
    let mut h = Host::new(false);
    h.update("a", "value", Transition::Fade);
    h.settle();
    let anchor = h.samples("value")[0].rect.midpoint();
    h.open();
    h.tick(65);
    let before = h.samples("value");
    let interrupted = before[0].rect.midpoint();
    let font_size = before[0].font_size.unwrap();
    assert!(font_size < TextStyle::Kpi.metrics().size);
    assert!(interrupted.distance(anchor) > 1.);
    h.input(Input::ReducedMotion(true));
    let immediate = h.samples("value");
    assert_eq!(immediate.len(), 1);
    near(immediate[0].rect.midpoint().distance(interrupted), 0.);
    let mut samples = Vec::new();
    for _ in 0..160 {
        h.tick(4);
        let layers = h.samples("value");
        assert!(layers.len() <= 1);
        if let Some(s) = layers.first() {
            assert_eq!((s.scale, s.blur), (1., 0.));
            if s.rect.midpoint().distance(interrupted) < 0.002 {
                near(s.font_size.unwrap(), font_size);
            } else {
                assert_eq!(s.font_size, Some(TextStyle::Kpi.metrics().size));
            }
            samples.push((s.rect.midpoint(), s.alpha));
        }
    }
    h.settle();
    let destination = h.samples("value")[0].rect.midpoint();
    assert!(destination.distance(interrupted) > 1.);
    let mut faded_out = false;
    let mut faded_in = false;
    for (point, alpha) in samples {
        if point.distance(interrupted) < 0.002 {
            assert!(!faded_in);
            faded_out |= alpha < 1.;
        } else {
            near(point.distance(destination), 0.);
            faded_in |= alpha < 1.;
        }
    }
    assert!(faded_out && faded_in);
}

#[test]
fn a_full_collapse_switched_to_reduced_finishes_its_source_fade_before_releasing_the_blob() {
    for interrupted_at in [20, 60, 100, 140, 260, 300] {
        let mut h = Host::new(false);
        h.update("a", "value", Transition::Fade);
        h.settle();
        h.open();
        h.settle();
        h.input(Input::OutsideDown);
        for _ in 0..interrupted_at / 4 {
            h.tick(4);
        }
        let before = h.samples("value").pop().unwrap();
        h.input(Input::ReducedMotion(true));
        let mut previous_alpha = before.alpha;
        for _ in 0..180 {
            let samples = h.samples("value");
            if let Some(s) = samples.first()
                && s.rect.midpoint().distance(before.rect.midpoint()) < 0.002
            {
                previous_alpha = s.alpha;
            } else {
                assert!(
                    previous_alpha < 0.001,
                    "source vanished at alpha={previous_alpha}, interrupted at {interrupted_at} ms"
                );
                break;
            }
            h.tick(2);
        }
        h.settle();
        assert_eq!(h.samples("value")[0].blob, BlobId::Anchor(Anchor::Dock));
    }
}

#[test]
fn reopening_during_an_interrupted_collapse_keeps_the_fading_text_at_its_presented_size() {
    let mut h = Host::new(false);
    h.update("a", "clock", Transition::Fade);
    h.settle();
    h.open();
    h.settle();
    h.input(Input::OutsideDown);
    h.tick(44);
    h.input(Input::ReducedMotion(true));
    h.tick(16);
    let source = h.samples("value").pop().unwrap();
    assert_eq!(source.blob, BlobId::Expanded(Anchor::Dock));
    assert!(source.font_size.unwrap() > TextStyle::Metric.metrics().size);
    h.open();
    let now = h.samples("value");
    assert_eq!(now.len(), 1);
    assert_eq!(
        (now[0].rect, now[0].font_size, now[0].alpha),
        (source.rect, source.font_size, source.alpha)
    );
    h.tick(4);
    let fading = h.samples("value");
    assert_eq!(fading.len(), 1);
    assert_eq!(fading[0].rect, source.rect);
    assert!(fading[0].alpha < source.alpha);
    h.settle();
    let end = h.samples("value").pop().unwrap();
    assert_eq!(
        (end.blob, end.font_size, end.alpha),
        (source.blob, Some(TextStyle::Kpi.metrics().size), 1.)
    );
}

#[test]
fn reversing_the_motion_policy_during_either_half_of_a_handoff_keeps_one_live_element() {
    for interrupt_arrival in [false, true] {
        let mut h = Host::new(true);
        h.update("a", "value", Transition::Fade);
        h.settle();
        h.open();
        let before = (0..100)
            .find_map(|_| {
                h.tick(4);
                let layer = h.samples("value").pop()?;
                let arriving = matches!(layer.blob, BlobId::Expanded(_));
                (arriving == interrupt_arrival && (0.2..0.8).contains(&layer.alpha))
                    .then_some(layer)
            })
            .expect("both the source and destination have visible fade samples");
        h.input(Input::ReducedMotion(false));
        let full = h.samples("value");
        assert_eq!(full.len(), 1);
        near(full[0].rect.midpoint().distance(before.rect.midpoint()), 0.);
        near(full[0].alpha, before.alpha);
        h.tick(8);
        let full = h.samples("value");
        h.input(Input::ReducedMotion(true));
        let reduced = h.samples("value");
        assert_eq!(reduced.len(), 1);
        near(
            reduced[0].rect.midpoint().distance(full[0].rect.midpoint()),
            0.,
        );
        near(reduced[0].alpha, full[0].alpha);
        h.input(Input::OutsideDown);
        h.settle();
        let end = h.samples("value");
        assert_eq!(end.len(), 1);
        assert_eq!(
            (end[0].blob, end[0].alpha),
            (BlobId::Anchor(Anchor::Dock), 1.)
        );
        assert!(!h.tick(1000));
    }
}

#[test]
fn a_formerly_migrating_element_uses_the_retiring_detached_blobs_opacity_and_accent() {
    let mut h = Host::new(false);
    let id = ActivityId::new("sample", "parked");
    let accent = Color::rgb(0x102870);
    let views = ActivityViews {
        compact_leading: Some(View::symbol("Clock").key("migrated")),
        compact_trailing: Some(View::symbol("Play").key("stayed")),
        expanded: ExpandedViews {
            center: Some(View::symbol("Clock").key("migrated")),
            ..Default::default()
        },
        ..Default::default()
    };
    h.input(Input::Restore(DetachedGroup {
        members: vec![id.clone()],
        placement: Placement::clamped(0.3, 0.4),
    }));
    h.input(snapshot("parked", 1, Some(accent), views));
    h.settle();
    let blob = BlobId::Anchor(h.stage.anchor_for(&id).unwrap());
    let hit = h
        .stage
        .frame()
        .blobs
        .iter()
        .find(|b| b.id == blob)
        .unwrap()
        .contour
        .center;
    h.input(Input::Down(hit, Gesture::Left));
    h.input(Input::Up(hit));
    h.settle();
    assert!(matches!(h.samples("migrated")[0].blob, BlobId::Expanded(_)));
    h.input(Input::OutsideDown);
    h.settle();
    assert_eq!(h.samples("migrated")[0].blob, blob);
    h.input(Input::Command(HostCommand::End(id)));
    for _ in 0..5 {
        h.tick(10);
        let fill = h
            .stage
            .frame()
            .blobs
            .iter()
            .find(|b| b.id == blob)
            .unwrap()
            .opacity;
        let moved = &h.samples("migrated")[0];
        let stayed = &h.samples("stayed")[0];
        assert!(fill < 1. && moved.alpha <= fill);
        near(moved.alpha, stayed.alpha);
        assert_eq!(moved.accent, accent);
        assert_eq!(stayed.accent, moved.accent);
    }
}

#[test]
fn migrating_to_a_tiny_glyph_settles_and_stops_drawing() {
    let mut h = Host::new(false);
    h.input(snapshot(
        "a",
        1,
        None,
        ActivityViews {
            compact_leading: Some(View::symbol("Timer").key("icon")),
            expanded: ExpandedViews {
                leading: Some(View::symbol_with("Timer", Some(1e-7), None).key("icon")),
                ..Default::default()
            },
            ..Default::default()
        },
    ));
    h.settle();
    h.open();
    near(h.samples("icon")[0].font_size.unwrap(), 16.);
    h.settle();
    assert_eq!(h.samples("icon")[0].font_size, Some(1e-7));
    assert!(!h.tick(10));
}

#[test]
fn badge_glyph_continues_independently_of_its_cover_when_reversed() {
    use island_core::view::ViewKind;
    let mut h = Host::new(false);
    let icon = View::symbol("Timer").key("icon");
    let mut badge = icon.clone();
    let ViewKind::Symbol(s) = &mut badge.kind else {
        unreachable!()
    };
    s.badge = Some(Color::SEMANTIC_WARNING);
    h.input(snapshot(
        "a",
        1,
        None,
        ActivityViews {
            compact_leading: Some(icon),
            expanded: ExpandedViews {
                leading: Some(badge),
                ..Default::default()
            },
            ..Default::default()
        },
    ));
    h.settle();
    let size = |h: &Host| h.samples("icon")[0].font_size.unwrap();
    h.open();
    near(size(&h), 16.);
    h.tick(40);
    let current = size(&h);
    assert!((16. ..24.).contains(&current));
    h.input(Input::OutsideDown);
    near(size(&h), current);
    h.settle();
    h.open();
    h.settle();
    near(size(&h), 24.);
    h.input(Input::OutsideDown);
    near(size(&h), 24.);
}

#[test]
fn avatar_reorder_and_interrupted_migration_keep_one_track_per_member() {
    use island_core::view::{DecodedImage, Image, ImageFit, ViewKind};
    use std::sync::Arc;

    let people = |keys: [&str; 2], side: f32, anna: u8| {
        let px = (side * 2.5) as u32;
        let members = keys.map(|key| {
            let blue = if key == "anna" { anna } else { 128 };
            View::new(ViewKind::Image(Image {
                source: Arc::new(DecodedImage {
                    natural: (512, 512),
                    width: px,
                    height: px,
                    source_hash: u64::from(blue),
                    opaque: true,
                    bgra: [blue, 0, 0, 255].repeat((px * px) as usize).into(),
                }),
                size: Some(Size::new(side, side)),
                corner: Some(side * 0.5),
                fit: ImageFit::Avatar,
            }))
            .key(key)
        });
        View::new(ViewKind::AvatarGroup(members.into())).key("team")
    };
    let publish = |keys, side, anna| {
        snapshot(
            "a",
            1,
            None,
            ActivityViews {
                compact_leading: Some(people(keys, side, anna)),
                expanded: ExpandedViews {
                    center: Some(people(keys, 44., anna)),
                    ..Default::default()
                },
                ..Default::default()
            },
        )
    };
    let rect = |h: &Host| {
        let a = h.samples("anna");
        assert_eq!((a.len(), h.samples("bo").len()), (1, 1));
        a[0].rect
    };
    let mut h = Host::new(false);
    h.input(publish(["anna", "bo"], 16., 255));
    h.settle();
    let start = rect(&h);
    // 同源从 40 px 换到 55 px 纹理，重排与尺寸应在同一条轨道上续接。
    h.input(publish(["bo", "anna"], 22., 255));
    near(rect(&h).x, start.x);
    h.tick(40);
    let moving = rect(&h);
    assert!(moving.x > start.x && moving.x < start.x + 16.);
    assert!(moving.width > 16. && moving.width < 22.);
    near(h.samples("anna")[0].alpha, 1.);
    h.stage.draw_commands(|c| {
        if let Paint::Image(src, ImageFit::Avatar) = c.paint {
            assert_eq!(src.width, 55);
        }
    });
    h.open();
    near(rect(&h).x, moving.x);
    h.tick(40);
    let opening = rect(&h);
    h.input(Input::OutsideDown);
    near(rect(&h).width, opening.width);
    h.settle();
    near(rect(&h).x, start.x + 16.);
    near(rect(&h).width, 22.);
    // 同 Key 真正换图仍保留旧图淡出、新图淡入。
    h.input(publish(["bo", "anna"], 22., 64));
    h.tick(40);
    let layers = h.samples("anna");
    assert_eq!(layers.len(), 2);
    assert!(layers.iter().all(|s| s.alpha > 0. && s.alpha < 1.));
    assert_eq!(h.samples("bo").len(), 1);
    h.settle();
    near(rect(&h).width, 22.);
    assert!(!h.tick(1000));
}

#[test]
fn an_external_migration_starts_at_the_sibling_outside_the_migrating_container() {
    use island_core::{layout::Slot, view::DecodedImage};
    use std::sync::Arc;
    let mut h = Host::new(false);
    let pixels = Arc::new(DecodedImage {
        natural: (1, 1),
        width: 1,
        height: 1,
        source_hash: 42,
        opaque: false,
        bgra: vec![0; 4].into_boxed_slice(),
    });
    let image = |side| View::image(pixels.clone(), Some(Size::new(side, side)), Some(6.));
    let group = View::hstack(6., vec![image(20.), View::symbol("Play")]).key("group");
    h.input(snapshot(
        "a",
        1,
        None,
        ActivityViews {
            compact_leading: Some(group),
            compact_trailing: Some(View::hstack(
                6.,
                vec![image(20.).key("cover"), View::symbol("Play").key("play")],
            )),
            expanded: ExpandedViews {
                leading: Some(
                    View::hstack(2., vec![View::text("new", TextStyle::Title)]).key("group"),
                ),
                center: Some(image(40.).key("cover")),
                trailing: Some(View::symbol("Play").key("play")),
                ..Default::default()
            },
            ..Default::default()
        },
    ));
    h.settle();
    let positions = |stage: &Stage<Counting>, slots: &[Slot]| {
        let mut positions = [None; 2];
        stage.draw_commands(|cmd| {
            if slots.contains(&cmd.path.slot) {
                match cmd.paint {
                    Paint::Image(..) => positions[0] = Some(cmd.rect.midpoint()),
                    Paint::Symbol(_) => positions[1] = Some(cmd.rect.midpoint()),
                    _ => {}
                }
            }
        });
        positions.map(Option::unwrap)
    };
    assert_eq!(h.measured.get(), 0, "Compact 不应预先测量 Expanded 文本");
    let external = positions(&h.stage, &[Slot::CompactTrailing]);
    h.open();
    let destination = positions(&h.stage, &[Slot::Center, Slot::Trailing]);
    for (from, to) in external.into_iter().zip(destination) {
        near(from.x, to.x);
        near(from.y, to.y);
    }
    h.settle();
    let expanded = positions(&h.stage, &[Slot::Center, Slot::Trailing]);
    h.input(Input::OutsideDown);
    let returning = positions(&h.stage, &[Slot::CompactTrailing]);
    for (from, to) in expanded.into_iter().zip(returning) {
        near(from.x, to.x);
        near(from.y, to.y);
    }
}

#[test]
fn replacing_a_banner_keeps_each_outgoing_and_incoming_layers_accent() {
    let mut h = Host::new(false);
    let a = ActivityId::new("sample", "first");
    let b = ActivityId::new("sample", "next");
    let first = Color::rgba(0x1630_2380);
    let next = Color::SEMANTIC_WARNING;
    let alert = |id: &ActivityId, accent| {
        let mut snap = AlertSnapshot::new(
            id.clone(),
            ActivityViews {
                expanded: ExpandedViews {
                    center: Some(View::ring(0.5, None).key("badge")),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        snap.accent = Some(accent);
        Input::Command(HostCommand::Alert(Box::new(snap)))
    };
    h.input(alert(&a, first));
    h.settle();
    h.input(alert(&b, next));
    h.input(Input::Command(HostCommand::Dismiss(a.clone())));
    for _ in 0..8 {
        h.tick(10);
    }
    let layers = h.samples("badge");
    assert_eq!(layers.len(), 2);
    for (owner, accent) in [(Owner::Alert(a), first), (Owner::Alert(b), next)] {
        assert_eq!(
            layers
                .iter()
                .find(|sample| sample.owner == owner)
                .unwrap()
                .accent,
            accent
        );
    }
}

#[test]
fn opening_and_closing_a_far_slot_keeps_the_docked_end_and_its_ink_still() {
    let dock = BlobId::Anchor(Anchor::Dock);
    for (position, stay) in [
        (DockPosition::BottomLeft, 0),
        (DockPosition::TaskbarRight, 1),
    ] {
        let mut h = Host::new(false);
        h.input(Input::Viewport(Viewport {
            monitor: Rect::new(0., 0., 1280., 768.),
            work: Rect::new(0., 0., 1280., 720.),
        }));
        // 右端 711 DIP 在 150% 下正好落在半像素，中心和宽度的舍入误差不能改变取整方向。
        h.stage.set_taskbars(vec![Taskbar {
            bounds: Rect::new(0., 720., 1280., 48.),
            left: 0.0..200.,
            right: 220.0..719.,
        }]);
        h.input(Input::DockPosition(position));
        let tile = |w, key: &str| View::canvas(w, 22., vec![]).key(key);
        h.input(snapshot(
            "stay",
            2 - stay,
            None,
            ActivityViews {
                compact_leading: Some(tile(80.2, "fixed")),
                ..Default::default()
            },
        ));
        let publish = |w| {
            snapshot(
                "open",
                1 + stay,
                None,
                ActivityViews {
                    compact_leading: Some(tile(w, "moving")),
                    expanded: ExpandedViews {
                        center: Some(tile(98., "moving")),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            )
        };
        h.input(publish(121.));
        h.settle();
        let slot = |h: &Host, i| h.stage.segments(&dock).nth(i).unwrap().rect.midpoint();
        let stay = usize::from(stay);
        let width = |h: &Host| h.stage.frame().blobs[0].contour.blob.width;
        let fixed = slot(&h, stay);
        let ink = h.samples("fixed")[0].rect.x;
        let start = width(&h);
        let open = |h: &mut Host| {
            let p = slot(h, 1 - stay);
            h.input(Input::Down(p, Gesture::Left));
            h.input(Input::Up(p));
        };
        let advance = |h: &mut Host, frames| {
            let mut narrowest = width(h);
            for _ in 0..frames {
                h.tick(7);
                assert_eq!(h.stage.frame().blobs[0].raster_x, [8., 711.][stay]);
                assert!((slot(h, stay).x - fixed.x).abs() < 0.05);
                assert!((h.samples("fixed")[0].rect.x - ink).abs() < 0.05);
                narrowest = narrowest.min(width(h));
            }
            narrowest
        };
        open(&mut h);
        advance(&mut h, 24);
        assert!(width(&h) < start - 50.);
        h.input(Input::OutsideDown);
        advance(&mut h, 150);
        near(width(&h), start);
        // 插件刷新让外框中心正在移动，此时展开也应在迁移后无回弹地收窄。
        h.input(publish(126.));
        h.tick(7);
        open(&mut h);
        let narrowest = advance(&mut h, 150);
        near(narrowest, width(&h));
        assert!(width(&h) < start - 100.);
        assert!(h.stage.is_settled());
    }
}

#[test]
fn migrating_ink_clears_the_anchor_before_siblings_fill_its_slot() {
    for above in [false, true] {
        for reduced in [false, true] {
            for frame_ms in [4, 8, 16] {
                let mut h = Host::new(reduced);
                let source = ActivityId::new("sample", "source");
                let neighbour = ActivityId::new("sample", "neighbour");
                if above {
                    h.input(Input::Restore(DetachedGroup {
                        members: vec![source.clone(), neighbour.clone()],
                        placement: Placement::clamped(0.65, 0.95),
                    }));
                }
                let tile = |width, name: &str| View::canvas(width, 22., vec![]).key(name);
                let moving = tile(26., "moving");
                for (id, priority, views) in [
                    (
                        source.clone(),
                        2,
                        ActivityViews {
                            compact_leading: Some(tile(96., "leading")),
                            compact_trailing: Some(moving.clone()),
                            expanded: ExpandedViews {
                                leading: Some(tile(40., "leading")),
                                trailing: Some(moving),
                                ..Default::default()
                            },
                            ..Default::default()
                        },
                    ),
                    (
                        neighbour,
                        1,
                        ActivityViews {
                            compact_leading: Some(tile(22., "staying")),
                            compact_trailing: Some(tile(42., "label")),
                            ..Default::default()
                        },
                    ),
                ] {
                    h.input(Input::Command(HostCommand::Upsert(Box::new(
                        ActivitySnapshot {
                            id,
                            channel: "default".into(),
                            priority,
                            active: false,
                            prevent_auto_hide: false,
                            accent: None,
                            views,
                        },
                    ))));
                }
                h.settle();
                let anchor = BlobId::Anchor(h.stage.anchor_for(&source).unwrap());
                let slot = |h: &Host| h.stage.segments(&anchor).next().unwrap().rect;
                let row = slot(&h);
                let at = row.midpoint();
                h.input(Input::Down(at, Gesture::Left));
                h.input(Input::Up(at));
                let mut samples = 0;
                let mut clear = false;
                while h.tick(frame_ms) {
                    if clear && !reduced {
                        assert!(slot(&h).width < row.width, "离开单元行后下一帧即应合拢");
                    }
                    clear = true;
                    let residents = [h.samples("staying")[0].rect, h.samples("label")[0].rect];
                    for ink in h.samples("moving").into_iter().chain(h.samples("leading")) {
                        let r = ink.rect;
                        clear &= r.bottom() <= row.y || r.y >= row.bottom();
                        for staying in residents {
                            assert!(
                                r.right() <= staying.x
                                    || r.x >= staying.right()
                                    || r.bottom() <= staying.y
                                    || r.y >= staying.bottom(),
                                "above={above} reduced={reduced} sample={samples}: {r:?} crosses {staying:?}"
                            );
                        }
                    }
                    samples += 1;
                    assert!(samples < 2000 / frame_ms, "migration must settle");
                }
                assert!(samples > 1);
                let end = &h.samples("moving")[0];
                let row = &h.samples("staying")[0].rect;
                assert_eq!(end.blob, BlobId::Expanded(*anchor.anchor()));
                assert!(if above {
                    end.rect.bottom() < row.y
                } else {
                    end.rect.y > row.bottom()
                });
                assert!(h.stage.is_settled());
                assert!(!h.tick(1000));
            }
        }
    }
}
