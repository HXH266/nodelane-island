use super::*;
use island_core::{
    clock::{Clock, ProgressBinding},
    view::{Color, ScrollMode, TextReveal, TextScroll, TextSpan, ViewKind},
};

fn label(text: &str, scroll: TextScroll) -> View {
    let mut view = View::text(text, TextStyle::Title)
        .key("note")
        .frame(Some(80.), None);
    let ViewKind::Text(t) = &mut view.kind else {
        unreachable!()
    };
    t.scroll = Some(scroll);
    view
}

fn offset(h: &Host) -> Option<f32> {
    let mut value = None;
    h.stage
        .draw_commands(|cmd| value = value.or(cmd.text_offset));
    value
}

fn jump(h: &mut Host, at: Duration) -> bool {
    h.now = at;
    // 消息泵从休眠唤醒时没有上一帧；时间绑定和停留期限仍须生效。
    h.stage.advance(0., at)
}

fn static_shader() -> Input {
    Input::Theme(Some(
        island_core::theme::Theme {
            shader: Some(vec![1].into()),
            ..Default::default()
        }
        .into(),
    ))
}

#[test]
fn shader_fallback_and_recovery_recheck_cycles_behind_an_expansion() {
    for background in [false, true] {
        let mut h = Host::new(false);
        h.input(static_shader());
        h.upsert(snapshot("front", 1));
        h.input(restore(id("busy"), Placement::clamped(0.5, 0.12)));
        let mut busy = snapshot("busy", 1);
        if background {
            busy.views.background = Some(progress::scrolling(false, 1200));
        } else {
            busy.views.compact_leading = Some(View::spinner(None, None));
        }
        h.upsert(busy);
        h.ticks(180);
        h.input(Input::OpenActivity(id("front"), false));
        h.ticks(180);
        assert!(h.tick());

        h.stage.set_theme_shader_active(false);
        assert!(h.stage.is_settled());
        assert_eq!(h.stage.next_deadline(), None);
        assert_eq!(h.ticks(144), 0);
        h.stage.set_theme_shader_active(true);
        assert!(!h.stage.is_settled());
        assert_eq!(h.ticks(144), 144);
    }
}

#[test]
fn palette_pauses_scrolling_background_until_a_shader_can_sample_it() {
    use island_core::theme::{Theme, palette::Palette};

    let mut h = Host::new(false);
    let mut a = snapshot("card", 1);
    a.views.expanded.background = Some(progress::scrolling(false, 1200));
    let mut theme = Theme {
        palette: Some(
            Palette {
                dark: Some(Default::default()),
                ..Default::default()
            }
            .into(),
        ),
        ..Default::default()
    };
    h.input(Input::Theme(Some(theme.clone().into())));
    h.upsert(a);
    h.input(Input::OpenActivity(id("card"), false));
    h.ticks(180);
    assert_eq!(h.ticks(144), 0);
    assert_eq!(h.stage.next_deadline(), None);

    theme.shader = Some([1].into());
    h.input(Input::Theme(Some(theme.into())));
    assert_eq!(h.ticks(144), 144);
    h.stage.set_theme_shader_active(false);
    assert!(h.stage.is_settled());
    assert_eq!(h.stage.next_deadline(), None);
    assert_eq!(h.ticks(144), 0);
    h.stage.set_theme_shader_active(true);
    assert_eq!(h.ticks(144), 144);
    h.stage.set_theme_shader_active(false);
    h.input(Input::Theme(None));
    assert_eq!(h.ticks(144), 144);
}

#[test]
fn only_an_active_shader_wakes_once_for_hover_on_blank_expanded_space() {
    for shader in [None, Some(false), Some(true)] {
        let mut h = Host::new(false);
        if shader.is_some() {
            h.input(static_shader());
        }
        h.upsert(snapshot("card", 1));
        h.input(Input::OpenActivity(id("card"), false));
        h.ticks(180);
        if let Some(active) = shader {
            h.stage.set_theme_shader_active(active);
        }
        h.input(Input::Move(h.blob(&CARD).contour.center));
        let due = h.now + Duration::from_millis(80);
        let active = shader == Some(true);
        assert_eq!(h.stage.next_deadline(), active.then_some(due));
        assert!(!jump(&mut h, due - Duration::from_millis(1)));
        assert!(!h.stage.theme_motion(CARD).hovered);
        assert_eq!(jump(&mut h, due), active);
        assert!(h.stage.theme_motion(CARD).hovered);
        assert_eq!(h.stage.next_deadline(), None);
        assert_eq!(h.ticks(144), 0);
    }
}

#[test]
fn autonomous_text_waits_without_frames_resumes_and_only_restarts_on_change() {
    let mut h = Host::new(false);
    let mut a = snapshot("notes", 1);
    let text = |s| {
        label(
            s,
            TextScroll::Auto {
                mode: ScrollMode::Once,
                speed: 32.,
                duration_ms: None,
                delay_ms: 2500,
                end_delay_ms: 0,
                gap: 0.,
            },
        )
    };
    a.views.compact_leading = Some(text("0123456789abcdef"));
    h.upsert(a.clone());
    h.ticks(200);
    let start = h.stage.next_deadline().unwrap();
    assert_eq!(h.ticks(100), 0);
    assert_eq!(offset(&h), Some(0.));
    assert!(jump(&mut h, start + Duration::from_millis(500)));
    assert!((offset(&h).unwrap() - 16.).abs() < 0.01);
    a.views.compact_trailing = Some(View::text("1", TextStyle::Metric));
    h.upsert(a.clone());
    assert!((offset(&h).unwrap() - 16.).abs() < 0.01);
    h.stage.suspend_sampling();
    let resume = h.now + Duration::from_secs(60);
    jump(&mut h, resume);
    assert!((offset(&h).unwrap() - 16.).abs() < 0.01);
    h.input(Input::Hidden(true));
    h.ticks(200);
    assert!(h.stage.is_settled() && h.stage.next_deadline().is_none());
    h.now += Duration::from_secs(300);
    h.input(Input::Hidden(false));
    h.ticks(10);
    assert!((15.9..19.).contains(&offset(&h).unwrap()));
    h.ticks(900);
    assert!(offset(&h).unwrap() > 100.);
    assert_eq!(h.ticks(144), 0);
    a.views.compact_leading = Some(text("updated instruction"));
    h.upsert(a.clone());
    assert_eq!(offset(&h), Some(0.));
    h.input(Input::ReducedMotion(true));
    h.ticks(200);
    assert_eq!(offset(&h), None);
    assert!(h.stage.is_settled() && h.stage.next_deadline().is_none());
    a.views.compact_leading = Some(text("ok"));
    h.upsert(a);
    h.input(Input::ReducedMotion(false));
    h.ticks(200);
    assert!(h.stage.is_settled() && h.stage.next_deadline().is_none());
}

fn readout(binding: ProgressBinding) -> ActivitySnapshot {
    let mut a = snapshot("workout", 1);
    a.views.compact_leading = Some(label(
        "move slowly and breathe",
        TextScroll::Progress(binding),
    ));
    let mut ring = View::ring(0., None).key("ring");
    let ViewKind::Ring(r) = &mut ring.kind else {
        unreachable!()
    };
    r.ring.binding = Some(binding);
    a.views.compact_trailing = Some(ring);
    a
}

fn assert_synced(h: &Host, expected: f32) {
    let mut seen = 0;
    h.stage.draw_commands(|cmd| {
        let value = match cmd.paint {
            Paint::Ring(_) => cmd.progress.unwrap(),
            Paint::Text(t) => cmd.text_offset.unwrap() / (t.natural_width - cmd.layout_size.width),
            _ => return,
        };
        assert!((value - expected).abs() < 0.0001, "{value} vs {expected}");
        seen += 1;
    });
    assert_eq!(seen, 2);
}

#[test]
fn a_shared_clock_tracks_absolute_time_across_visibility_seek_and_pause() {
    let mut h = Host::new(false);
    let clock = Clock::new(h.now, 0., 2.).unwrap();
    let binding = clock.progress(6000., 26000.).unwrap();
    h.upsert(readout(binding));
    h.ticks(200);
    assert_eq!(h.ticks(144), 0);
    assert_eq!(h.stage.next_deadline(), Some(Duration::from_secs(3)));
    assert!(jump(&mut h, Duration::from_secs(5)));
    assert_synced(&h, 0.2);
    let mut times = Vec::with_capacity(144);
    for _ in 0..144 {
        let start = Instant::now();
        assert!(h.tick());
        assert_synced(&h, binding.sample(h.now));
        times.push(start.elapsed());
    }
    times.sort_unstable();
    h.input(Input::Hidden(true));
    h.ticks(200);
    assert!(h.stage.next_deadline().is_none());
    assert_eq!(h.ticks(144), 0);
    h.now = Duration::from_secs(10);
    h.input(Input::Hidden(false));
    h.ticks(200);
    assert_synced(&h, binding.sample(h.now));
    h.upsert(readout(ProgressBinding::fixed(0.1)));
    assert_synced(&h, 0.1);
    h.tick();
    assert_eq!(h.ticks(144), 0);
    assert!(h.stage.next_deadline().is_none());
    h.upsert(readout(binding));
    assert!(jump(&mut h, Duration::from_secs(15)));
    assert_synced(&h, 1.);
    assert_eq!(h.ticks(144), 0);
    assert!(h.stage.next_deadline().is_none());
    eprintln!(
        "clock 144 Hz: 144 frames, advance+commands p99={:?}; waiting, hidden, paused, complete: 0 frames/s",
        times[142]
    );
}

#[test]
fn bounce_holds_both_ends_and_loop_includes_the_gap() {
    for mode in [ScrollMode::Bounce, ScrollMode::Loop] {
        let mut h = Host::new(false);
        let mut a = snapshot("messages", 1);
        a.views.compact_leading = Some(label(
            "0123456789abcdef",
            TextScroll::Auto {
                mode,
                speed: 32.,
                duration_ms: Some(1000),
                delay_ms: 3000,
                end_delay_ms: 500,
                gap: 24.,
            },
        ));
        h.upsert(a);
        h.ticks(200);
        let start = h.stage.next_deadline().unwrap();
        let mut natural = 0.;
        h.stage.draw_commands(|c| {
            if let Paint::Text(t) = c.paint {
                natural = t.natural_width;
            }
        });
        jump(&mut h, start + Duration::from_millis(500));
        let half = offset(&h).unwrap();
        if mode == ScrollMode::Loop {
            assert!((2. * half - natural - 24.).abs() < 0.001);
            jump(&mut h, start + Duration::from_millis(1200));
            assert_eq!(offset(&h), Some(0.));
            assert_eq!(
                h.stage.next_deadline(),
                Some(start + Duration::from_secs(4))
            );
        } else {
            assert!((2. * half - natural + 80.).abs() < 0.001);
            jump(&mut h, start + Duration::from_millis(1200));
            assert_eq!(offset(&h), Some(2. * half));
            assert_eq!(
                h.stage.next_deadline(),
                Some(start + Duration::from_millis(1500))
            );
            jump(&mut h, start + Duration::from_secs(2));
            assert_eq!(offset(&h), Some(half));
            jump(&mut h, start + Duration::from_secs(3));
            assert_eq!(offset(&h), Some(0.));
        }
        assert_eq!(h.ticks(144), 0);
    }
}

#[test]
fn loop_sleeps_across_empty_gap_then_continues_at_the_same_speed() {
    let mut h = Host::new(false);
    let mut a = snapshot("messages", 1);
    a.views.compact_leading = Some(label(
        "0123456789abcdef",
        TextScroll::Auto {
            mode: ScrollMode::Loop,
            speed: 32.,
            duration_ms: None,
            delay_ms: 3000,
            end_delay_ms: 0,
            gap: 32000.,
        },
    ));
    h.upsert(a);
    h.ticks(200);
    let start = h.stage.next_deadline().unwrap();
    jump(&mut h, start + Duration::from_secs(60));
    let mut natural = 0.;
    h.stage.draw_commands(|c| {
        if let Paint::Text(t) = c.paint {
            natural = t.natural_width;
        }
    });
    let enter = start + Duration::from_secs_f32((natural + 32000. - 80.) / 32.);
    assert_eq!(h.stage.next_deadline(), Some(enter));
    assert_eq!(h.ticks(144), 0);
    assert!(jump(&mut h, enter + Duration::from_millis(250)));
    assert!((offset(&h).unwrap() - (natural + 32000. - 72.)).abs() < 0.01);
    assert_eq!(h.ticks(144), 144);
}

#[test]
fn hiding_between_frames_preserves_the_remaining_delay_and_loop_gap() {
    for mode in [ScrollMode::Once, ScrollMode::Loop] {
        for suspend in [false, true] {
            let mut h = Host::new(false);
            let mut a = snapshot("messages", 1);
            a.views.compact_leading = Some(label(
                "0123456789abcdef",
                TextScroll::Auto {
                    mode,
                    speed: 32.,
                    duration_ms: None,
                    delay_ms: 10000,
                    end_delay_ms: 0,
                    gap: 400.,
                },
            ));
            h.upsert(a.clone());
            h.ticks(180);
            if mode == ScrollMode::Loop {
                let start = h.stage.next_deadline().unwrap();
                jump(&mut h, start + Duration::from_secs(12));
            }
            // 在无帧的等待中途隐藏，既不能丢掉已经等过的时间，也不能补算隐藏时间。
            let hide = h.stage.next_deadline().unwrap() - Duration::from_secs(2);
            assert!(hide > h.now && !jump(&mut h, hide));
            if suspend {
                h.stage.suspend_sampling();
            } else {
                h.input(Input::Hidden(true));
                h.ticks(180);
                h.upsert(a);
            }
            assert_eq!(h.stage.next_deadline(), None);
            let resume = hide + Duration::from_secs(300);
            if suspend {
                jump(&mut h, resume);
            } else {
                h.now = resume;
                h.input(Input::Hidden(false));
            }
            h.ticks(180);
            let wake = h.stage.next_deadline().unwrap();
            // 新建轨道可能先有 60 ms 的入场延迟。
            assert!(
                (2.0..2.08).contains(&(wake - resume).as_secs_f64()),
                "{mode:?}: {wake:?} vs {resume:?}"
            );
            assert!(jump(&mut h, wake + FRAME));
            assert_eq!(h.ticks(30), 30);
        }
    }
}

#[test]
fn long_readouts_and_step_spans_use_sparse_deadlines() {
    let clock = Clock::new(Duration::ZERO, 0., 1.).unwrap();
    let mut h = Host::new(false);
    let mut a = readout(clock.progress(0., 1_500_000.).unwrap());
    let mut short = View::text("go", TextStyle::Label);
    let ViewKind::Text(t) = &mut short.kind else {
        unreachable!()
    };
    t.reveal = TextReveal::Step;
    t.spans = [TextSpan {
        range: 0..2,
        color: None,
        highlight: false,
        progress: clock.progress(3000., 8000.),
    }]
    .into();
    a.views.compact_leading = Some(short);
    h.upsert(a.clone());
    h.ticks(200);
    assert_eq!(h.ticks(144), 0);
    assert_eq!(h.stage.next_deadline(), Some(Duration::from_secs(3)));
    let revision = h.blob(&DOCK).content_revision;
    assert!(jump(&mut h, Duration::from_millis(3001)));
    assert_ne!(h.blob(&DOCK).content_revision, revision);
    assert!(h.stage.next_deadline().unwrap() > Duration::from_secs(7));
    a.views.compact_trailing = None;
    h.upsert(a.clone());
    h.ticks(200);
    assert!(h.stage.is_settled() && h.stage.next_deadline().is_none());

    // 有限的 Lua 区间可能长到整个单调时间轴都采不到非零的 f32 进度。
    let ViewKind::Text(t) = &mut a.views.compact_leading.as_mut().unwrap().kind else {
        unreachable!()
    };
    std::sync::Arc::make_mut(&mut t.spans)[0].progress = clock.progress(0., 1e100);
    h.upsert(a);
    h.ticks(180);
    assert_eq!(h.ticks(144), 0);
    assert!(h.stage.next_deadline().is_none());
}

#[test]
fn sparse_clock_resumes_at_current_value_and_hands_it_to_a_number_without_jumping() {
    let mut h = Host::new(false);
    let binding = Clock::new(h.now, 0., 1.)
        .unwrap()
        .progress(0., 120_000.)
        .unwrap();
    let mut a = readout(binding);
    a.views.compact_leading = None;
    h.upsert(a.clone());
    h.ticks(180);
    assert!(h.stage.is_settled() && h.stage.next_deadline().is_some());
    h.stage.suspend_sampling();
    assert_eq!(h.stage.next_deadline(), None);
    let rev = h.blob(&DOCK).content_revision;
    assert!(jump(&mut h, Duration::from_secs(60)));
    assert_ne!(h.blob(&DOCK).content_revision, rev);
    let value = |h: &Host| {
        let mut p = None;
        h.stage.draw_commands(|c| p = p.or(c.progress));
        p.unwrap()
    };
    assert_eq!(value(&h), 0.5);
    a.views.compact_trailing = Some(View::ring(0.8, None).key("ring"));
    h.upsert(a);
    assert_eq!(value(&h), 0.5);
    h.tick();
    assert!((0.5..0.8).contains(&value(&h)));
    h.ticks(180);
    assert_eq!(value(&h), 0.8);
    assert!(h.stage.is_settled() && h.stage.next_deadline().is_none());
}

#[test]
fn transparent_or_identical_ink_never_requests_a_frame() {
    let mut h = Host::new(false);
    let binding = Clock::new(h.now, 0., 1.)
        .unwrap()
        .progress(0., 8000.)
        .unwrap();
    let mut a = readout(binding);
    let ViewKind::Ring(r) = &mut a.views.compact_trailing.as_mut().unwrap().kind else {
        unreachable!()
    };
    r.ring.color = Some(Color::rgba(0));
    let mut label = View::text("ok", TextStyle::Label);
    let ViewKind::Text(t) = &mut label.kind else {
        unreachable!()
    };
    t.fill_color = Some(Color::TEXT_PRIMARY);
    t.spans = [TextSpan {
        range: 0..2,
        color: None,
        highlight: false,
        progress: Some(binding),
    }]
    .into();
    a.views.compact_leading = Some(label);
    h.upsert(a);
    h.ticks(180);
    assert_eq!(h.ticks(144), 0);
    assert_eq!(h.stage.next_deadline(), None);
    // 透明前景被主题点亮后要重新采样绑定；撤销后不留下一次性唤醒。
    h.input(Input::Theme(Some(
        island_core::theme::Theme {
            colors: std::sync::Arc::new([(Color::rgba(0), Color::rgb(0xff0000))].into()),
            ..Default::default()
        }
        .into(),
    )));
    h.ticks(144);
    assert!(h.stage.next_deadline().is_some());
    h.input(Input::Theme(None));
    h.ticks(144);
    assert!(h.stage.is_settled() && h.stage.next_deadline().is_none());
}

#[test]
fn fully_transparent_spans_do_not_run_the_loop() {
    let mut h = Host::new(false);
    // 片段覆盖了全部文字，不能把默认白色误判为仍然可见。
    let mut a = snapshot("transparent", 1);
    let mut line = label(
        "invisible label",
        TextScroll::Auto {
            mode: ScrollMode::Loop,
            speed: 40.,
            duration_ms: None,
            delay_ms: 0,
            end_delay_ms: 0,
            gap: 24.,
        },
    );
    let ViewKind::Text(t) = &mut line.kind else {
        unreachable!()
    };
    t.spans = [TextSpan {
        range: 0..15,
        color: Some(Color::rgba(0)),
        highlight: false,
        progress: None,
    }]
    .into();
    a.views.compact_leading = Some(line);
    h.upsert(a);
    h.ticks(180);
    assert_eq!(h.ticks(144), 0);
    assert_eq!(h.stage.next_deadline(), None);
    h.input(Input::Theme(Some(
        island_core::theme::Theme {
            colors: std::sync::Arc::new([(Color::rgba(0), Color::TEXT_PRIMARY)].into()),
            ..Default::default()
        }
        .into(),
    )));
    h.ticks(180);
    assert_eq!(h.ticks(30), 30);
    h.input(Input::Theme(None));
    h.ticks(180);
    assert_eq!(h.ticks(30), 0);
}

#[test]
fn once_survives_hidden_updates_dock_folding_and_discarded_expansion() {
    for (bar, expanded, update) in [
        (false, false, true),
        (true, false, false),
        (false, true, false),
    ] {
        let mut h = Host::new(false);
        let mut a = snapshot("notes", 1);
        let line = label(
            "0123456789abcdefghijklmno",
            TextScroll::Auto {
                mode: ScrollMode::Once,
                speed: 32.,
                duration_ms: Some(1000),
                delay_ms: 0,
                end_delay_ms: 0,
                gap: 0.,
            },
        );
        a.views.compact_leading = Some(line.clone());
        a.views.expanded.center = Some(line);
        h.upsert(a.clone());
        h.ticks(240);
        if expanded {
            h.click(h.center(Anchor::Dock));
            h.ticks(200);
        }
        let end = offset(&h).unwrap();
        assert!(end > 0.);
        assert_eq!(h.ticks(144), 0);
        let toggle = if bar {
            Input::AutoHideDock
        } else {
            Input::Hidden
        };
        h.input(toggle(true));
        h.ticks(720);
        if update {
            h.upsert(a.clone());
            a.views.compact_trailing = Some(View::text("new", TextStyle::Label));
            h.upsert(a);
        }
        assert_eq!(h.ticks(144), 0);
        h.now += Duration::from_secs(300);
        h.input(toggle(false));
        h.ticks(55);
        assert_eq!(offset(&h), Some(end));
        h.ticks(120);
        assert_eq!(h.ticks(144), 0);
        assert!(h.stage.next_deadline().is_none());
    }
}

#[test]
fn updating_other_content_does_not_restart_a_hidden_page() {
    let mut h = Host::new(false);
    let mut a = snapshot("guide", 1);
    let line = label(
        "move slowly and breathe",
        TextScroll::Auto {
            mode: ScrollMode::Once,
            speed: 16.,
            duration_ms: None,
            delay_ms: 0,
            end_delay_ms: 0,
            gap: 0.,
        },
    );
    a.views.expanded.bottom =
        Some(View::pager(vec![line, View::text("ok", TextStyle::Title)]).key("pages"));
    h.upsert(a.clone());
    h.ticks(180);
    h.click(h.center(Anchor::Dock));
    h.ticks(360);
    let first = offset(&h).unwrap();
    let point = h.blob(&CARD).contour.center;
    h.input(Input::Wheel { point, delta: -120 });
    h.ticks(180);
    assert_eq!(offset(&h), None);
    a.views.expanded.center = Some(View::text("new", TextStyle::Label));
    h.upsert(a);
    h.ticks(180);
    assert_eq!(h.ticks(144), 0);
    h.now += Duration::from_secs(60);
    h.input(Input::Wheel { point, delta: 120 });
    h.ticks(100);
    let resumed = offset(&h).unwrap();
    assert!(
        (first..first + 32.).contains(&resumed),
        "{first} -> {resumed}"
    );
}
