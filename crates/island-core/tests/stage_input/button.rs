use super::*;
use island_core::{
    stage::NavigationKey as Key,
    view::{Button, ButtonHold, Color, ViewKind},
};
use std::num::NonZeroU16;

#[test]
fn only_explicit_activation_of_the_current_alert_runs_its_main_action() {
    let mut h = Host::new(true);
    let show = |h: &mut Host, revision| {
        let mut alert = AlertSnapshot::new(id("mail"), snapshot("mail", 0).views);
        alert.clickable = true;
        alert.revision = revision;
        alert.views.expanded.bottom = Some(View::slider(0.5, None));
        h.input(Input::Command(HostCommand::Alert(Box::new(alert))));
    };
    show(&mut h, 1);
    h.ticks(80);
    let p = h.blob(&BlobId::Expanded(Anchor::Dock)).contour.center;
    h.input(left_down(p));
    show(&mut h, 2);
    h.input(Input::Up(p));
    assert!(h.stage.drain_events().next().is_none());
    h.input(left_down(p));
    assert!(h.stage.pointer_captured());
    h.input(Input::OutsideDown);
    assert!(!h.stage.pointer_captured());
    h.input(Input::Up(p));
    assert!(h.stage.drain_events().next().is_none());
    h.input(Input::BeginNavigation);
    h.input(Input::Key(Key::Escape));
    assert!(h.stage.drain_events().eq([StageEvent::AlertEnded(
        id("mail"),
        2,
        AlertEndReason::User
    )]));
    h.ticks(80);
    show(&mut h, 3);
    h.input(Input::BeginNavigation);
    h.input(Input::Key(Key::Tab));
    // 焦点可以先到位，首帧的不可见提醒还不能打开。
    assert!(h.stage.focused_button().is_some());
    h.input(Input::Key(Key::Enter));
    assert!(h.stage.drain_events().next().is_none());
    h.ticks(80);
    h.input(Input::Key(Key::Tab));
    h.input(Input::Key(Key::Enter));
    assert!(h.stage.drain_events().next().is_none());
    h.input(Input::Key(Key::Tab));
    assert!(h.stage.focused_button().is_some());
    h.input(Input::Key(Key::Enter));
    let events = h.stage.drain_events().collect::<Vec<_>>();
    assert!(matches!(events.as_slice(),
        [StageEvent::AlertEnded(a, 3, AlertEndReason::Activated(1..))] if *a == id("mail")));
}

fn action(name: &str, options: Button) -> View {
    View::new(ViewKind::Button {
        child: Box::new(View::text(name, TextStyle::Label)),
        options,
        generation: 1,
    })
    .key(name)
}

fn repeat() -> Button {
    Button {
        accessible_name: Some("调高音量".into()),
        hold: Some(ButtonHold {
            long_press: false,
            repeat_ms: NonZeroU16::new(100),
        }),
        ..Default::default()
    }
}

fn panel(bottom: View) -> ActivitySnapshot {
    let mut s = snapshot("music", 1);
    s.views.expanded.bottom = Some(bottom);
    s
}

fn open(reduced: bool, bottom: View) -> Host {
    let mut h = Host::new(reduced);
    h.upsert(panel(bottom));
    h.ticks(180);
    h.click(h.center(Anchor::Dock));
    h.ticks(180);
    h
}

pub(super) fn center(h: &Host) -> Point {
    let mut at = None;
    h.stage.draw_commands(|c| {
        if c.interactive && matches!(c.paint, Paint::Button(_)) {
            at = Some(c.rect.midpoint());
        }
    });
    at.unwrap()
}

#[test]
fn replacing_an_alert_button_never_passes_the_click_to_the_alert() {
    for reduced in [false, true] {
        let mut h = Host::new(reduced);
        let show = |name| {
            let mut a = AlertSnapshot::new(id("mail"), snapshot("mail", 0).views);
            a.clickable = true;
            a.views.expanded.trailing =
                Some(action(name, Button::default()).frame(Some(64.), Some(36.)));
            Input::Command(HostCommand::Alert(Box::new(a)))
        };
        h.input(show("旧"));
        // 展开轮廓可能先容纳标题，再容纳按钮。按钮能接管前，中心也不能落到提醒本体。
        for _ in 0..144 {
            h.tick();
            h.stage.draw_commands(|cmd| {
                if matches!(cmd.paint, Paint::Button(_))
                    && let Some(hit) = h.stage.hit_test(cmd.rect.midpoint())
                    && hit.owner.as_ref() == Some(cmd.owner)
                {
                    assert!(hit.blocked || hit.button.is_some(), "展开时穿透：{cmd:?}");
                }
            });
        }
        let p = center(&h);
        let edge = Point::new(p.x + 30., p.y);
        h.input(show("新"));
        // 标题已可交互，但新按钮尚未接管，原热区的中心和边缘都不能穿透。
        h.click(p);
        h.tick();
        h.click(edge);
        assert!(h.stage.drain_events().next().is_none());
        for frame in 2..=100 {
            h.tick();
            let hit = h.stage.hit_test(edge).unwrap();
            assert!(hit.blocked || hit.button.is_some(), "换入第 {frame} 帧穿透");
        }
        h.click(p);
        let mut events = h.stage.drain_events();
        assert!(matches!(events.next(), Some(StageEvent::Click { .. })));
        assert!(matches!(
            events.next(),
            Some(StageEvent::AlertEnded(_, _, AlertEndReason::User))
        ));
    }
}

fn expire(h: &mut Host, ms: u64) -> Vec<StageEvent> {
    h.now += Duration::from_millis(ms);
    h.stage.expire(h.now);
    h.stage.drain_events().collect()
}

#[test]
fn cancelling_a_compact_hold_does_not_start_hover_expansion() {
    let mut h = Host::new(false);
    let mut a = snapshot("music", 1);
    a.views.compact_leading = Some(action("+", repeat()).frame(Some(40.), Some(22.)));
    h.upsert(a);
    h.ticks(180);
    h.input(Input::ExpandOnHover(true));
    let c = center(&h);
    let edge = Point::new(c.x + 19., c.y);
    let outside = Point::new(c.x + 21., c.y);
    assert!(h.stage.hit_test(edge).unwrap().button.is_some());
    assert_eq!(
        h.stage.hit_test(outside).unwrap().owner,
        Some(Owner::Activity(id("music")))
    );
    h.input(left_down(edge));
    h.input(Input::Move(outside));
    assert!(!h.stage.pointer_captured());
    assert!(expire(&mut h, 500).is_empty());
    assert!(!h.stage.arbiter().decision().any_expanded());
}

#[test]
fn a_stationary_edge_press_survives_the_visual_shrink() {
    let mut h = open(false, action("+", repeat()).frame(Some(106.), Some(38.)));
    let c = center(&h);
    let p = Point::new(c.x + 51., c.y);
    h.input(left_down(p));
    h.ticks(7);
    h.stage.draw_commands(|cmd| {
        if matches!(cmd.paint, Paint::Button(_)) {
            assert!(cmd.rect.right() < p.x);
        }
    });
    assert!(h.stage.pointer_captured());
    h.ticks(65);
    assert!(matches!(
        expire(&mut h, 1).as_slice(),
        [StageEvent::ButtonHold { repeat: None, .. }]
    ));
    h.input(Input::Up(p));
    assert!(expire(&mut h, 100).is_empty());
}

#[test]
fn extreme_press_scale_keeps_the_button_and_its_label_finite() {
    let mut h = open(
        false,
        action("+", Button::default()).frame(Some(106.), Some(38.)),
    );
    let mut theme = island_core::theme::Theme {
        press_scale: Some(f32::MAX),
        ..Default::default()
    };
    theme.transitions.max_speed_normalized = 0.;
    h.input(Input::Theme(Some(theme.into())));
    h.ticks(180);
    let p = center(&h);
    h.input(left_down(p));
    let mut grew = false;
    for _ in 0..120 {
        h.tick();
        h.stage.draw_commands(|c| {
            assert!(c.rect.right().is_finite() && c.rect.bottom().is_finite());
            assert!(c.scale.is_finite() && c.radius.is_finite());
            grew |= matches!(c.paint, Paint::Button(_)) && c.button_scale > 1.;
        });
    }
    assert!(grew);
    h.input(Input::Up(p));
    h.ticks(180);
    assert!(h.stage.is_settled());
    assert_eq!(center(&h), p);
}

#[test]
fn an_inert_replacement_blocks_compact_and_lower_buttons_before_its_first_frame() {
    for stacked in [false, true] {
        let snapshot = |top: View| {
            let mut a = snapshot("music", 1);
            let top = top.frame(Some(64.), Some(22.));
            a.views.compact_leading = Some(if stacked {
                let lower = action("下层", Button::default()).frame(Some(64.), Some(22.));
                View::zstack(Align::Center, vec![lower, top])
            } else {
                top
            });
            a
        };
        for top in [
            action(
                "新键",
                Button {
                    disabled: true,
                    ..Default::default()
                },
            ),
            action(
                "原键",
                Button {
                    loading: true,
                    accent: Some(Color::SEMANTIC_WARNING),
                    ..Default::default()
                },
            ),
        ] {
            let mut h = Host::new(false);
            h.upsert(snapshot(action("原键", Button::default())));
            h.ticks(144);
            let c = center(&h);
            h.upsert(snapshot(top));
            h.click(c);
            h.tick();
            h.click(Point::new(c.x + 30., c.y));
            assert!(!h.stage.arbiter().decision().any_expanded());
            assert!(h.stage.drain_events().next().is_none());
        }
    }
}

#[test]
fn a_loading_overlay_revokes_keyboard_focus_and_the_held_action() {
    let lower = action("增加", repeat()).frame(Some(64.), Some(38.));
    let overlay = action(
        "忙",
        Button {
            loading: true,
            ..Default::default()
        },
    )
    .frame(Some(64.), Some(38.));
    for reduced in [false, true] {
        let mut h = open(reduced, lower.clone());
        let p = center(&h);
        h.input(Input::BeginNavigation);
        h.input(Input::Key(Key::Space));
        assert!(expire(&mut h, 250).is_empty());
        h.upsert(panel(View::zstack(
            Align::Center,
            vec![lower.clone(), overlay.clone()],
        )));
        assert!(h.stage.hit_test(p).unwrap().blocked);
        assert!(h.stage.focused_button().is_none());
        assert!(expire(&mut h, 500).is_empty());
        h.input(Input::KeyUp(Key::Space));
        h.click(p);
        assert!(h.stage.drain_events().next().is_none());
        let top = action("忙", Button::default()).frame(Some(64.), Some(38.));
        h.upsert(panel(View::zstack(Align::Center, vec![lower.clone(), top])));
        h.ticks(180);
        assert_eq!(
            h.stage.focused_button().unwrap().accessible_name.as_deref(),
            Some("忙")
        );
        h.input(Input::Key(Key::Enter));
        assert!(matches!(
            h.stage.drain_events().next(),
            Some(StageEvent::Click { .. })
        ));
    }
}

#[test]
fn pointer_times_only_the_gesture_survives_reflow_and_never_catches_up() {
    for reduced in [false, true] {
        let mut h = open(reduced, action("+", repeat()));
        let p = center(&h);
        h.input(left_down(p));
        assert!(h.stage.needs_escape());
        assert!(expire(&mut h, 499).is_empty());
        assert_eq!(
            h.stage.next_deadline(),
            Some(h.now + Duration::from_millis(1))
        );
        h.input(Input::Up(p));
        assert!(matches!(
            expire(&mut h, 1).as_slice(),
            [StageEvent::Click { .. }]
        ));

        h.input(left_down(p));
        h.ticks(65);
        let mut selected = repeat();
        selected.selected = true;
        h.upsert(panel(View::hstack(0., vec![action("+", selected)])));
        let first = expire(&mut h, 50);
        assert!(
            matches!(first.as_slice(), [StageEvent::ButtonHold { path, repeat: None, .. }]
            if path.children.as_ref() == [0])
        );
        assert!(expire(&mut h, 99).is_empty());
        let burst = expire(&mut h, 5000);
        let [
            StageEvent::ButtonHold {
                repeat: Some(token),
                ..
            },
        ] = burst.as_slice()
        else {
            panic!("迟到只触发一次");
        };
        assert!(token.active());
        assert_eq!(
            h.stage.next_deadline(),
            Some(h.now + Duration::from_millis(100))
        );
        h.input(Input::Up(p));
        assert!(!token.active());
        assert!(expire(&mut h, 1000).is_empty());
        h.ticks(180);
        assert_eq!(h.stage.next_deadline(), None);
        assert_eq!(h.ticks(144), 0);
    }
}

#[test]
fn cancellation_wins_even_when_a_repeat_is_due() {
    let mut newer = action("+", repeat());
    if let ViewKind::Button { generation, .. } = &mut newer.kind {
        *generation += 1;
    }
    for cancel in [
        Input::CaptureLost,
        Input::CancelInteraction,
        Input::Leave,
        Input::OutsideDown,
        Input::Key(Key::Escape),
        Input::Reload("test".into()),
        Input::Unload("test".into()),
        Input::Hidden(true),
        Input::Command(HostCommand::Upsert(Box::new(panel(newer)))),
        Input::Command(HostCommand::Upsert(Box::new(panel(action(
            "+",
            Button {
                loading: true,
                ..repeat()
            },
        ))))),
        Input::Command(HostCommand::Upsert(Box::new(panel(action(
            "+",
            Button {
                disabled: true,
                ..repeat()
            },
        ))))),
    ] {
        let mut h = open(false, action("+", repeat()));
        let p = center(&h);
        h.input(left_down(p));
        assert_eq!(expire(&mut h, 500).len(), 1);
        h.now += Duration::from_millis(100);
        h.input(cancel);
        assert!(!h.stage.pointer_captured());
        h.input(Input::Up(p));
        assert!(expire(&mut h, 1000).is_empty());
    }
}

#[test]
fn a_queued_short_release_stays_short_when_other_input_has_advanced_the_clock() {
    for keyboard in [false, true] {
        let mut h = open(false, action("+", repeat()));
        let p = center(&h);
        let up = if keyboard {
            h.input(Input::BeginNavigation);
            h.input(Input::Key(Key::Space));
            Input::KeyUp(Key::Space)
        } else {
            h.input(left_down(p));
            Input::Up(p)
        };
        let released_at = h.now + Duration::from_millis(499);
        h.now += Duration::from_millis(650);
        h.input(Input::Move(p));
        h.stage.set_input_through(Duration::ZERO);
        h.tick();
        assert!(h.stage.drain_events().next().is_none());
        h.stage.handle(up, released_at);
        h.stage.set_input_through(h.now);
        assert!(matches!(
            expire(&mut h, 0).as_slice(),
            [StageEvent::Click { .. }]
        ));
    }
}

#[test]
fn drawing_after_the_message_pump_was_preempted_does_not_steal_a_short_press() {
    let mut h = open(false, action("+", repeat()));
    let p = center(&h);
    h.input(left_down(p));
    h.stage
        .set_input_through(h.now + Duration::from_millis(440));
    let up = h.now + Duration::from_millis(450);
    h.now += Duration::from_millis(500);
    h.tick();
    assert!(h.stage.drain_events().next().is_none());
    h.stage.handle(Input::Up(p), up);
    assert!(matches!(
        expire(&mut h, 0).as_slice(),
        [StageEvent::Click { .. }]
    ));
}

#[test]
fn queued_down_and_up_measure_the_physical_hold_not_the_dispatch_gap() {
    for keyboard in [false, true] {
        let mut h = open(false, action("+", repeat()));
        let p = center(&h);
        let (down, up) = if keyboard {
            h.input(Input::BeginNavigation);
            (Input::Key(Key::Space), Input::KeyUp(Key::Space))
        } else {
            (left_down(p), Input::Up(p))
        };
        let pressed = h.now;
        // 宿主在读取输入前已处理了新快照，不能让场景时钟抹掉队列中的按压时长。
        h.now += Duration::from_millis(700);
        h.upsert(panel(action("+", repeat())));
        h.stage.handle(down, pressed);
        h.stage.handle(up, pressed + Duration::from_millis(620));
        assert!(matches!(
            expire(&mut h, 0).as_slice(),
            [StageEvent::ButtonHold { repeat: None, .. }]
        ));
        assert!(expire(&mut h, 1000).is_empty());
    }
}

#[test]
fn alert_release_exactly_at_threshold_commits_once_before_ending() {
    let mut h = Host::new(false);
    let mut banner = alert("timer", "alert");
    if let Input::Command(HostCommand::Alert(a)) = &mut banner {
        a.views.expanded.bottom = Some(action("暂停", repeat()));
    }
    h.input(banner);
    h.ticks(144);
    let p = center(&h);
    h.input(left_down(p));
    h.now += Duration::from_millis(500);
    h.input(Input::Up(p));
    assert!(matches!(expire(&mut h, 0).as_slice(), [
        StageEvent::ButtonHold { owner: Owner::Alert(clicked), repeat: None, .. },
        StageEvent::AlertEnded(ended, _, AlertEndReason::User)
    ] if *clicked == id("timer") && clicked == ended));
    assert!(!h.stage.pointer_captured());
    assert!(expire(&mut h, 1000).is_empty());
}

#[test]
fn selected_state_reverses_in_place_and_restores_idle_at_high_refresh_rates() {
    let state = |h: &Host| {
        let mut sample = None;
        h.stage.draw_commands(|c| {
            if matches!(c.paint, Paint::Button(_)) {
                assert!(sample.replace((c.rect, c.button_state)).is_none());
            }
        });
        sample.unwrap()
    };
    let selected = Button {
        selected: true,
        ..Default::default()
    };
    for (hz, reduced) in [(144, false), (240, false), (144, true)] {
        let mut h = open(reduced, action("置顶", Button::default()));
        let dt = Duration::from_secs_f32(1. / hz as f32);
        let step = |h: &mut Host| {
            h.now += dt;
            h.stage.advance(dt.as_secs_f32(), h.now)
        };
        let (rect, start) = state(&h);
        assert_eq!(start, 0.);
        h.upsert(panel(action("置顶", selected.clone())));
        for _ in 0..6 {
            assert!(step(&mut h));
        }
        let (_, mid) = state(&h);
        assert!(mid > 0. && mid < 1.);
        h.upsert(panel(action("置顶", Button::default())));
        assert_eq!(state(&h), (rect, mid));
        assert!(step(&mut h));
        assert!(state(&h).1 > mid, "反向的第一帧应保留速度");
        let moving = (0..hz).filter(|_| step(&mut h)).count();
        assert!(moving > 0 && moving < hz);
        assert_eq!(state(&h), (rect, start));
        assert_eq!((0..hz).filter(|_| step(&mut h)).count(), 0);
        assert_eq!(h.stage.next_deadline(), None);
    }
}

#[test]
fn focus_skips_inert_buttons_and_distinguishes_click_from_long_press() {
    let long = Button {
        hold: Some(ButtonHold {
            long_press: true,
            repeat_ms: None,
        }),
        selected: true,
        ..repeat()
    };
    let mut h = open(
        false,
        View::hstack(
            10.,
            vec![
                action(
                    "停",
                    Button {
                        disabled: true,
                        ..repeat()
                    },
                ),
                action(
                    "忙",
                    Button {
                        loading: true,
                        ..repeat()
                    },
                ),
                action("+", long),
                action("完成", Button::default()),
            ],
        ),
    );
    let mut inert = Vec::new();
    h.stage.draw_commands(|c| {
        if c.blocks_input {
            assert!(!c.interactive);
            inert.push(c.rect.midpoint());
        } else if matches!(c.paint, Paint::Button(b) if b.selected) {
            assert_eq!(c.button_state, 1.);
        }
    });
    assert_eq!(inert.len(), 2);
    for p in inert {
        assert!(h.stage.hit_test(p).unwrap().button.is_none());
        h.click(p);
    }
    h.input(Input::BeginNavigation);
    assert_eq!(
        h.stage.focused_button().unwrap().accessible_name.as_deref(),
        Some("调高音量")
    );
    h.input(Input::Key(Key::Space));
    h.input(Input::Key(Key::Space));
    assert!(expire(&mut h, 499).is_empty());
    h.input(Input::KeyUp(Key::Enter));
    assert!(
        matches!(expire(&mut h, 1).as_slice(), [StageEvent::ButtonHold { hold, .. }] if hold.long_press)
    );
    h.ticks(180);
    assert_eq!(h.stage.next_deadline(), None);
    // 长按不再有截止时间，但可见的加载圆弧仍在旋转；降低动态效果后两者都应休眠。
    assert_eq!(h.ticks(144), 144);
    h.input(Input::ReducedMotion(true));
    h.ticks(180);
    assert_eq!(h.ticks(144), 0);
    h.input(Input::KeyUp(Key::Space));
    h.input(Input::Key(Key::Enter));
    h.input(Input::Key(Key::Tab));
    h.input(Input::KeyUp(Key::Enter));
    assert!(expire(&mut h, 1000).is_empty());
    assert_eq!(
        h.stage.focused_button().unwrap().accessible_name.as_deref(),
        Some("完成")
    );
    h.input(Input::Key(Key::Enter));
    assert!(matches!(
        expire(&mut h, 0).as_slice(),
        [StageEvent::Click { .. }]
    ));
}

#[test]
fn turning_a_page_by_keyboard_wheel_or_drag_drops_the_hold() {
    for input in 0..3 {
        let mut h = open(
            false,
            View::pager(vec![action("+", repeat()), action("-", repeat())]),
        );
        let p = center(&h);
        if input == 0 {
            h.input(Input::BeginNavigation);
            h.input(Input::Key(Key::Space));
        } else {
            h.input(left_down(p));
        }
        assert_eq!(expire(&mut h, 500).len(), 1);
        match input {
            0 => h.input(Input::Key(Key::PageDown)),
            1 => h.input(Input::Wheel {
                point: p,
                delta: -120,
            }),
            _ => {
                let to = Point::new(p.x, p.y - 25.);
                h.input(Input::Move(to));
                h.input(Input::Up(to));
            }
        }
        h.ticks(180);
        h.input(Input::KeyUp(Key::Space));
        h.input(Input::Up(p));
        assert!(expire(&mut h, 1000).is_empty());
        assert_eq!(
            h.stage
                .hit_test(center(&h))
                .unwrap()
                .button
                .unwrap()
                .1
                .children
                .as_ref(),
            &[1]
        );
    }
}
