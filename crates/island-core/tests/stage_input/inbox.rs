use super::*;
use island_core::{
    activity::{ExpandedSize, PREVIEW_ALERT_PREFIX},
    stage::NavigationKey,
    view::{SegmentedOption, ViewKind},
};

fn message(plugin: &str, title: &str) -> AlertSnapshot {
    let mut a = AlertSnapshot::new(
        ActivityId::new(plugin, "reused"),
        snapshot("sample", 0).views,
    );
    a.duration = Some(Duration::from_millis(750));
    a.views.expanded.center = Some(View::text(title, TextStyle::Title));
    a
}

fn publish(h: &mut Host, a: AlertSnapshot) {
    h.input(Input::Command(HostCommand::Alert(Box::new(a))));
}

fn timeout(h: &mut Host, plugin: &str, title: &str) {
    h.input(Input::Leave);
    publish(h, message(plugin, title));
    h.ticks(260);
}

fn entry(h: &Host) -> Option<Point> {
    h.stage
        .segments(&DOCK)
        .find(|s| s.owner == &Owner::Inbox)
        .map(|s| s.rect.midpoint())
}

fn labels(h: &Host) -> Vec<String> {
    let mut labels = Vec::new();
    h.stage.draw_commands(|c| {
        if *c.owner == Owner::Inbox
            && c.interactive
            && let Paint::Text(t) = c.paint
        {
            labels.push(t.text.content.to_string());
        }
    });
    labels
}

fn action(h: &Host, prefix: &str) -> Point {
    let mut point = None;
    h.stage.draw_commands(|c| {
        if point.is_none()
            && *c.owner == Owner::Inbox
            && c.interactive
            && let Paint::Button(button) = c.paint
            && button
                .accessible_name
                .as_deref()
                .is_some_and(|s| s.starts_with(prefix))
        {
            point = Some(c.rect.midpoint());
        }
    });
    point.unwrap_or_else(|| panic!("{prefix} not found in {:?}", labels(h)))
}

fn click(h: &mut Host, prefix: &str) {
    h.click(action(h, prefix));
    h.ticks(160);
}

#[test]
fn side_alerts_and_pending_stack_face_inward() {
    let mut h = Host::new(false);
    h.input(Input::DockPosition(island_core::DockPosition::RightCenter));
    h.upsert(snapshot("resident", 1));
    h.input(with_peek(PluginPolicy::default()));
    h.ticks(180);
    h.input(alert("peek", "brief"));
    h.ticks(180);
    let card = h.blob(&CARD).contour.rect();
    near(card.height, 34.);
    near(card.right(), h.blob(&DOCK).contour.rect().x - 6.);
    h.input(left_down(card.midpoint()));
    h.upsert(snapshot("resident", 1));
    h.input(Input::Up(card.midpoint()));
    assert!(
        !h.stage
            .arbiter()
            .decision()
            .dock
            .iter()
            .any(|o| matches!(o, Owner::Alert(_)))
    );
    h.ticks(180);
    timeout(&mut h, "one", "A");
    timeout(&mut h, "two", "B");
    h.click(entry(&h).unwrap());
    h.ticks(180);
    let card = h.blob(&CARD);
    assert!(card.stack_side && card.stack_reveal < 0.);
    assert_eq!(card.stack_depth, 1);
    near(
        card.contour.rect().right(),
        h.blob(&DOCK).contour.rect().x - 6.,
    );
}

#[test]
fn host_receives_one_receipt_only_after_visible_ink() {
    use island_core::activity::HOST_ALERT_CHANNEL;
    let mut h = Host::new(false);
    let mut a = message(HOST_ALERT_CHANNEL, "更新");
    a.channel = HOST_ALERT_CHANNEL.into();
    h.input(Input::Hidden(true));
    publish(&mut h, a.clone());
    h.ticks(60);
    h.input(Input::Hidden(false));
    publish(&mut h, a);
    assert!(
        !h.stage
            .drain_events()
            .any(|e| matches!(e, StageEvent::HostAlertShown(_)))
    );
    h.ticks(100);
    let mut receipts = h.stage.drain_events().filter_map(|e| match e {
        StageEvent::HostAlertShown(id) => Some(id),
        _ => None,
    });
    assert_eq!(receipts.next().as_deref(), Some("reused"));
    assert!(receipts.next().is_none());
}

#[test]
fn only_presented_unhandled_timeouts_are_collected_and_outcomes_are_unchanged() {
    let mut h = Host::new(false);
    h.input(Input::AutoHideDock(true));
    let mut policy = PluginPolicy::default();
    for (channel, level) in [
        ("brief", InterruptionLevel::Peek),
        ("urgent", InterruptionLevel::Prominent),
    ] {
        policy.channels.insert(
            channel.into(),
            ChannelPolicy::Alert {
                level,
                enabled: true,
            },
        );
    }
    h.input(Input::Configure("test".into(), policy));
    let mut a = message("test", "never rendered");
    publish(&mut h, a.clone());
    h.now += Duration::from_secs(1);
    h.stage.expire(h.now);
    h.ticks(120);
    assert!(entry(&h).is_none());
    a.channel = "brief".into();
    publish(&mut h, a);
    h.ticks(390);
    let mut trial = message("test", "trial");
    trial.id.id = format!("{PREVIEW_ALERT_PREFIX}1").into();
    publish(&mut h, trial);
    h.ticks(250);
    publish(&mut h, message("test", "dismissed"));
    h.ticks(75);
    h.input(Input::Command(HostCommand::Dismiss(id("reused"))));
    h.ticks(165);
    publish(&mut h, message("test", "closed"));
    h.ticks(75);
    h.input(Input::BeginNavigation);
    h.input(Input::Key(NavigationKey::Escape));
    h.input(Input::Hidden(true));
    publish(&mut h, message("test", "suppressed"));
    h.input(Input::Hidden(false));
    h.ticks(180);
    assert!(entry(&h).is_none());
    let mut high = message("test", "urgent");
    high.channel = "urgent".into();
    publish(&mut h, high);
    let mut queued = message("other", "expired");
    queued.ttl = Duration::from_millis(50);
    publish(&mut h, queued);
    h.ticks(20);
    h.input(Input::OutsideDown);
    h.ticks(300);
    assert_eq!(labels(&h), ["1"]);
    let reasons: Vec<_> = h
        .stage
        .drain_events()
        .filter_map(|e| match e {
            StageEvent::AlertEnded(_, _, why) => Some(why),
            _ => None,
        })
        .collect();
    use AlertEndReason::*;
    assert_eq!(
        reasons,
        [
            Timeout, Timeout, Timeout, User, Suppressed, Expired, Timeout
        ]
    );
    h.click(entry(&h).unwrap());
    h.ticks(175);
    assert!(labels(&h).iter().any(|s| s == "urgent"));
    assert_eq!(h.stage.next_deadline(), None);
    assert_eq!(h.ticks(145), 0);
}

#[test]
fn pending_alert_keeps_the_expiry_reading_without_replaying_text_or_progress() {
    use island_core::{
        clock::Clock,
        view::{TextScroll, TextSpan},
    };
    let mut h = Host::new(false);
    let mut a = message("coach", "stretch");
    let progress = Clock::new(h.now, 0., 1.).unwrap().progress(0., 3000.);
    let ViewKind::Text(t) = &mut a.views.expanded.center.as_mut().unwrap().kind else {
        unreachable!()
    };
    t.scroll = progress.map(TextScroll::Progress);
    t.spans = [TextSpan {
        range: 0..7,
        color: None,
        highlight: false,
        progress,
    }]
    .into();
    let mut bar = View::progress(0., None);
    let ViewKind::Progress(p) = &mut bar.kind else {
        unreachable!()
    };
    p.binding = progress;
    a.views.expanded.bottom = Some(bar);
    publish(&mut h, a);
    h.ticks(320);
    h.click(entry(&h).unwrap());
    h.ticks(180);
    click(&mut h, "查看stretch");
    let mut values = Vec::new();
    h.stage.draw_commands(|c| match c.paint {
        Paint::Text(t) if t.text.content.as_ref() == "stretch" => {
            assert!(t.text.scroll.is_none());
            values.push(t.text.spans[0].progress.unwrap().sample(Duration::MAX));
        }
        Paint::Progress(_) => values.push(c.progress.unwrap()),
        _ => {}
    });
    assert_eq!(values, [0.25, 0.25]);
    assert_eq!(h.ticks(144), 0);
    assert_eq!(h.stage.next_deadline(), None);
}

#[test]
fn control_commits_keep_the_alert_live_but_out_of_the_inbox() {
    for control in [
        View::toggle(false, None),
        View::slider(0.1, None),
        View::new(ViewKind::Segmented {
            value: "a".into(),
            options: ["a", "b"]
                .map(|key| SegmentedOption {
                    key: key.into(),
                    label: key.into(),
                    disabled: false,
                })
                .into(),
            color: None,
            generation: 1,
        }),
    ] {
        let mut h = Host::new(false);
        let mut a = message("test", "interactive");
        a.views.expanded.bottom = Some(control.key("adjust"));
        publish(&mut h, a.clone());
        h.ticks(75);
        let mut point = None;
        h.stage.draw_commands(|c| {
            if c.interactive
                && matches!(
                    c.paint,
                    Paint::Slider(_) | Paint::Toggle(_) | Paint::Choice(_)
                )
            {
                point = Some(c.rect.midpoint());
            }
        });
        h.click(point.unwrap());
        assert!(h.stage.drain_events().any(|e| matches!(
            e,
            StageEvent::SliderCommit { .. } | StageEvent::Click { .. }
        )));
        assert!(h.stage.arbiter().alert(&a.id).is_some());
        a.revision += 1;
        publish(&mut h, a);
        h.input(Input::Leave);
        h.ticks(320);
        assert!(entry(&h).is_none());
    }
}

#[test]
fn grouped_rows_expand_without_replaying_actions_and_only_explicit_clear_removes_a_row() {
    for reduced in [false, true] {
        let mut h = Host::new(reduced);
        timeout(&mut h, "alpha", "older");
        timeout(&mut h, "beta", "other");
        let mut a = message("alpha", "latest");
        a.views.expanded.size = ExpandedSize::M;
        a.views.expanded.leading = Some(View::spinner(Some(22.), None));
        a.views.expanded.trailing = Some(View::button(View::symbol("Play")).key("back"));
        a.views.expanded.bottom = Some(View::slider(0.4, None));
        publish(&mut h, a);
        h.ticks(320);
        h.stage.drain_events().for_each(drop);
        assert_eq!(labels(&h), ["3"]);
        h.click(entry(&h).unwrap());
        h.ticks(180);
        assert!(h.stage.inbox_open());
        assert!(h.stage.needs_escape());
        let point = h.blob(&CARD).contour.center;
        h.input(Input::Down(point, Gesture::Right));
        h.input(Input::Up(point));
        assert!(h.stage.menu_open() && !h.stage.needs_escape());
        h.input(Input::Key(NavigationKey::Escape));
        assert!(!h.stage.menu_open() && h.stage.needs_escape());
        assert_eq!(h.blob(&CARD).stack_depth, 2);
        let values = labels(&h);
        let pos = |s: &str| values.iter().position(|v| v == s).unwrap();
        assert!(pos("latest") < pos("older") && pos("older") < pos("other"));
        click(&mut h, "收起alpha");
        assert!(!labels(&h).iter().any(|s| s == "latest" || s == "older"));
        click(&mut h, "展开alpha");
        click(&mut h, "查看latest");
        let mut controls = 0;
        h.stage.draw_commands(|c| {
            if *c.owner == Owner::Inbox && c.interactive {
                assert!(!matches!(
                    c.paint,
                    Paint::Slider(_) | Paint::Toggle(_) | Paint::Choice(_)
                ));
                controls += usize::from(matches!(c.paint, Paint::Button(_)));
            }
        });
        assert_eq!(controls, 2);
        assert_eq!(h.ticks(144), 0);
        assert_eq!(h.stage.next_deadline(), None);
        click(&mut h, "返回");
        h.input(Input::OutsideDown);
        h.ticks(180);
        assert_eq!(labels(&h), ["3"]);
        h.click(entry(&h).unwrap());
        h.ticks(180);
        click(&mut h, "清除提醒，latest");
        assert_eq!(h.blob(&CARD).stack_depth, 1);
        assert!(labels(&h).iter().any(|s| s == "older"));
        h.input(Input::Key(NavigationKey::Escape));
        h.ticks(180);
        assert_eq!(labels(&h), ["2"]);
        assert_eq!(h.stage.drain_events().count(), 0);
        h.input(Input::Reload("beta".into()));
        h.ticks(180);
        assert_eq!(labels(&h), ["1"]);
        h.input(Input::Unload("alpha".into()));
        h.ticks(180);
        assert!(entry(&h).is_none());
    }
}

#[test]
fn keyboard_scroll_uses_stable_entries_and_disabled_channels_drop_pending_content() {
    let mut h = Host::new(true);
    for i in 0..34 {
        timeout(&mut h, "test", &format!("notice {i}"));
    }
    assert_eq!(labels(&h), ["32"]);
    h.input(Input::BeginNavigation);
    h.input(Input::Key(NavigationKey::Enter));
    h.ticks(160);
    assert!(h.stage.inbox_open());
    assert!(h.stage.navigating() && !h.stage.needs_escape());
    h.input(Input::Key(NavigationKey::Tab));
    h.input(Input::Key(NavigationKey::Enter));
    h.ticks(150);
    assert!(labels(&h).iter().any(|t| t == "只读"));
    h.input(Input::Key(NavigationKey::Enter));
    h.ticks(150);
    assert!(labels(&h).iter().any(|s| s == "notice 33"));
    for _ in 0..34 {
        h.input(Input::Key(NavigationKey::Down));
    }
    h.ticks(160);
    let end = labels(&h);
    assert!(end.iter().any(|s| s == "notice 2"));
    assert!(!end.iter().any(|s| s == "notice 1"));
    let point = h.blob(&CARD).contour.center;
    h.input(Input::Wheel { point, delta: 120 });
    h.ticks(145);
    assert!(!labels(&h).iter().any(|s| s == "notice 2"));
    let mut policy = PluginPolicy::default();
    policy.overrides.insert(
        "alert".into(),
        ChannelOverride {
            enabled: Some(false),
            ..Default::default()
        },
    );
    h.input(Input::Configure("test".into(), policy));
    h.ticks(180);
    assert!(!h.stage.inbox_open());
    assert!(entry(&h).is_none());
}

#[test]
fn closing_resumes_the_temporary_seat_after_the_reading_delay() {
    use island_core::activity::ON_DEMAND_LEAVE_DELAY;
    for outside in [true, false] {
        let mut h = Host::new(false);
        timeout(&mut h, "external", "missed");
        let mut policy = PluginPolicy::default();
        policy.channels.insert(
            "default".into(),
            ChannelPolicy::Activity {
                resident: Residency::OnDemand,
            },
        );
        h.input(Input::Configure("test".into(), policy));
        h.upsert(snapshot("temporary", 5));
        h.input(Input::AutoHideDock(true));
        h.ticks(900);
        h.input(Input::BeginNavigation);
        assert!(h.stage.arbiter().decision().dock.is_empty());
        h.input(Input::Key(NavigationKey::Enter));
        assert!(h.stage.inbox_open());
        h.input(Input::Key(NavigationKey::Escape));
        h.ticks(160);
        h.input(Input::Wheel {
            point: h.center(Anchor::Dock),
            delta: 120,
        });
        h.ticks(180);
        assert_eq!(h.anchor("temporary"), Anchor::Dock);
        h.click(entry(&h).unwrap());
        h.ticks(180);
        assert!(h.stage.inbox_open());
        if outside {
            h.input(Input::OutsideDown);
        } else {
            h.input(Input::Leave);
            h.now = h.stage.collapse_deadline().unwrap();
            h.stage.expire(h.now);
        }
        assert!(!h.stage.inbox_open());
        let deadline = h.now + ON_DEMAND_LEAVE_DELAY;
        h.ticks(180);
        assert_eq!(h.stage.next_deadline(), Some(deadline));
        h.stage.expire(deadline);
        assert!(h.stage.arbiter().decision().dock.is_empty());
    }
}

#[test]
fn identical_updates_preserve_the_last_visible_view_and_never_retain_action_labels() {
    let mut h = Host::new(false);
    let mut a = message("test", "visible");
    a.duration = Some(Duration::from_secs(3));
    a.views.expanded.bottom = Some(View::button(View::text("retry", TextStyle::Title)));
    publish(&mut h, a.clone());
    h.ticks(200);
    a.revision = 2;
    publish(&mut h, a);
    assert_eq!(h.ticks(30), 0);
    h.ticks(380);
    assert_eq!(labels(&h), ["1"]);
    let mut other = message("other", "unused");
    other.views.expanded.center = Some(View::button(View::vstack(
        2.,
        vec![
            View::text("sender", TextStyle::Label),
            View::text("body", TextStyle::Subtitle),
        ],
    )));
    publish(&mut h, other);
    h.ticks(280);
    h.click(entry(&h).unwrap());
    h.ticks(160);
    assert!(labels(&h).iter().any(|s| s == "sender · body"));
    assert!(labels(&h).iter().any(|s| s == "visible"));
    click(&mut h, "查看visible");
    assert!(labels(&h).iter().all(|s| s != "retry"));
}

#[test]
fn retained_ink_bounds_large_images_paths_and_ellipsized_text() {
    use island_core::view::{CanvasOp, Color, DecodedImage, Size};
    use std::sync::Arc;
    let mut h = Host::new(true);
    let image = Arc::new(DecodedImage {
        natural: (2048, 2304),
        width: 2048,
        height: 2304,
        source_hash: 3,
        opaque: false,
        bgra: vec![0; 2048 * 2304 * 4].into_boxed_slice(),
    });
    for title in ["old", "new"] {
        let mut a = message("test", title);
        a.views.expanded.leading =
            Some(View::image(image.clone(), Some(Size::new(24., 24.)), None));
        publish(&mut h, a);
        h.ticks(250);
    }
    assert_eq!(labels(&h), ["1"]);
    let original = format!("开头{}结尾", "正文".repeat(2000));
    let mut a = message("long", &original);
    a.views.expanded.bottom = Some(View::canvas(
        64.,
        16.,
        [CanvasOp::Clip {
            rect: Rect::new(0., 0., 64., 16.),
            ops: [CanvasOp::Path {
                points: vec![(1., 1.); 140_000].into(),
                width: 1.,
                closed: false,
                fill: false,
                color: Color::TEXT_PRIMARY.into(),
            }]
            .into(),
        }],
    ));
    publish(&mut h, a);
    h.ticks(250);
    h.click(entry(&h).unwrap());
    h.ticks(160);
    assert!(labels(&h).iter().any(|s| s == "new"));
    click(&mut h, "查看开头");
    assert!(
        labels(&h)
            .iter()
            .any(|s| s.starts_with("开头") && s.ends_with("结尾") && s.len() < original.len())
    );
    h.stage
        .draw_commands(|c| assert!(!matches!(c.paint, Paint::Canvas(_)) || *c.blob == DOCK));
}

#[test]
fn held_clear_never_deletes_another_row_after_removal_or_preemption() {
    let mut h = Host::new(false);
    timeout(&mut h, "old", "survives");
    timeout(&mut h, "new", "remove");
    h.click(entry(&h).unwrap());
    h.ticks(180);
    let p = action(&h, "清除提醒，remove");
    h.input(left_down(p));
    h.input(Input::Unload("new".into()));
    h.ticks(150);
    h.input(Input::Up(p));
    h.ticks(180);
    assert!(labels(&h).iter().any(|s| s == "survives"));
    let mut policy = PluginPolicy::default();
    policy.channels.insert(
        "alert".into(),
        ChannelPolicy::Alert {
            level: InterruptionLevel::Prominent,
            enabled: true,
        },
    );
    h.input(Input::Configure("priority".into(), policy));
    let p = action(&h, "清除提醒，survives");
    h.input(left_down(p));
    publish(&mut h, message("priority", "urgent"));
    assert!(!h.stage.inbox_open());
    assert!(!h.stage.pointer_captured());
    h.input(Input::Up(p));
    h.input(Input::OutsideDown);
    h.ticks(190);
    // 旧行仍在，抢占的提醒也应在自然超时后进入待阅。
    assert_eq!(labels(&h), ["2"]);
    h.click(entry(&h).unwrap());
    h.ticks(180);
    let rows = labels(&h);
    assert!(rows.iter().any(|s| s == "survives"));
    assert!(rows.iter().any(|s| s == "urgent"));
}

#[test]
fn hovering_minimal_counts_the_inbox_entry_only_once() {
    let mut h = Host::new(false);
    let mut v = viewport();
    v.work.width = 1280.;
    h.input(Input::Viewport(v));
    h.input(Input::MinimalThreshold(
        island_core::MinimalThreshold::fixed(10).unwrap(),
    ));
    for (name, priority) in [("high", 2), ("low", 1)] {
        let mut a = snapshot(name, priority);
        a.views.compact_leading = Some(View::symbol("Music"));
        h.upsert(a);
    }
    h.ticks(180);
    assert_eq!(h.segment("low").kind, SegmentKind::Compact);
    timeout(&mut h, "sample", "pending");
    assert_eq!(h.segment("low").kind, SegmentKind::Minimal);
    let point = h.segment_center("low");
    let badge = entry(&h).unwrap();
    h.input(Input::Move(point));
    h.ticks(180);
    // 两个等宽单元互换形态，原指针和待阅入口都应留在原位。
    assert_eq!(h.segment("low").kind, SegmentKind::Compact);
    assert_eq!(h.segment("high").kind, SegmentKind::Minimal);
    assert_eq!(entry(&h), Some(badge));
    assert_eq!(
        h.stage.hit_test(point).unwrap().owner,
        Some(Owner::Activity(id("low")))
    );
}

#[test]
fn more_and_pending_alerts_keep_distinct_entries_and_yield_to_a_transient() {
    let mut h = Host::new(false);
    let work = Rect::new(0., 0., 320., 520.);
    let viewport = Viewport {
        monitor: work,
        work,
    };
    h.input(Input::Viewport(viewport));
    for i in 0..16 {
        h.upsert(snapshot(&format!("item{i}"), i));
    }
    let mut a = message("sample", "pending");
    a.views.expanded.leading = Some(super::progress::scrolling(true, 800));
    a.views.expanded.background = Some(super::progress::scrolling(false, 800));
    publish(&mut h, a);
    h.ticks(300);
    let more = |h: &Host| {
        h.stage
            .segments(&DOCK)
            .find(|s| matches!(s.owner, Owner::Overflow(_)))
            .unwrap()
            .rect
            .midpoint()
    };
    assert!(h.blob(&DOCK).contour.rect().width <= viewport.dock_limit());
    h.click(more(&h));
    h.ticks(160);
    assert!(h.stage.more_open() && !h.stage.inbox_open());
    assert!(
        h.stage
            .frame()
            .blobs
            .iter()
            .any(|b| matches!(b.id, BlobId::Anchor(Anchor::More(_))))
    );
    h.click(entry(&h).unwrap());
    h.ticks(160);
    assert!(!h.stage.more_open() && h.stage.inbox_open());
    click(&mut h, "查看pending");
    let mut frozen = false;
    h.stage.draw_commands(|c| {
        if *c.owner == Owner::Inbox
            && *c.blob == CARD
            && let Paint::Canvas(canvas) = c.paint
            && let Some(scroll) = canvas.scroll
        {
            assert!(scroll.vertical, "装饰背景不能被收进待阅正文");
            frozen = true;
            assert_eq!(c.phase, 0.);
        }
    });
    assert!(frozen);
    assert_eq!(h.ticks(144), 0);
    let mut child = Host::new(false);
    let point = Point::new(200., 250.);
    h.input(Input::Command(HostCommand::Transient(Box::new(snapshot(
        "local", 1,
    )))));
    assert!(super::transient::sync(&mut h, &mut child, point));
    child.ticks(160);
    child.click(child.center(Anchor::Dock));
    assert!(super::transient::sync(&mut h, &mut child, point));
    assert!(!h.stage.more_open() && !h.stage.inbox_open());
    h.input(Input::OutsideDown);
    h.ticks(180);
    assert!(h.stage.transient().is_none());
    assert_eq!(labels(&h), ["1"]);
    h.click(more(&h));
    assert!(h.stage.more_open());
}

#[test]
fn dismiss_removes_the_matching_pending_inbox_record() {
    let mut h = Host::new(false);
    timeout(&mut h, "test", "已处理");
    assert!(entry(&h).is_some());
    h.input(Input::Command(HostCommand::Dismiss(id("reused"))));
    h.ticks(160);
    assert!(entry(&h).is_none());
}
