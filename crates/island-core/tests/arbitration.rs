use island_core::{
    Stage,
    activity::{
        ActivityId, ActivitySnapshot, ActivityViews, AlertEndReason, AlertSnapshot, ChannelId,
        ChannelPolicy, DEFAULT_ALERT_TTL, DetachedGroup, HostCommand, InterruptionLevel, Placement,
        Residency,
    },
    arbiter::{Arbiter, ChannelOverride, Notice, Owner, PluginPolicy},
    geometry::Viewport,
    layout::Monospace,
    scene::Anchor,
    stage::{Gesture, Input},
    view::Rect,
};
use std::time::Duration;

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

fn id(name: &str) -> ActivityId {
    ActivityId::new("test", name)
}

fn activity(id: ActivityId, channel: &str, priority: u8) -> HostCommand {
    HostCommand::Upsert(Box::new(ActivitySnapshot {
        id,
        channel: channel.into(),
        priority,
        active: false,
        prevent_auto_hide: false,
        accent: None,
        views: ActivityViews::default(),
    }))
}

fn alert(id: ActivityId, channel: &str) -> HostCommand {
    HostCommand::Alert(Box::new(AlertSnapshot {
        id,
        revision: 0,
        clickable: false,
        channel: channel.into(),
        duration: None,
        ttl: DEFAULT_ALERT_TTL,
        accent: None,
        views: ActivityViews::default(),
    }))
}

fn notice(name: &str, reason: AlertEndReason) -> Notice {
    Notice::AlertEnded(id(name), 0, reason)
}

fn levels(channels: &[(&str, InterruptionLevel)]) -> PluginPolicy {
    let mut policy = PluginPolicy::default();
    for &(name, level) in channels {
        policy.channels.insert(
            name.into(),
            ChannelPolicy::Alert {
                level,
                enabled: true,
            },
        );
    }
    policy
}

#[test]
fn priority_overrides_reorder_the_dock_and_reload_preserves_surviving_arrivals() {
    let mut arbiter = Arbiter::default();
    let a = id("a");
    let b = id("b");
    let other = ActivityId::new("other", "a");
    for (id, priority) in [(a.clone(), 7), (b.clone(), 7), (other.clone(), 2)] {
        arbiter.command(activity(id, "default", priority), ms(0));
    }
    arbiter.command(activity(a.clone(), "default", 7), ms(1));
    assert_eq!(
        arbiter.decision().dock,
        [b.clone(), a.clone(), other.clone()].map(Owner::Activity)
    );
    arbiter.configure(
        "other".into(),
        PluginPolicy {
            priority: Some(10),
            ..PluginPolicy::default()
        },
        ms(2),
    );
    assert_eq!(
        arbiter.decision().dock,
        [other.clone(), b.clone(), a.clone()].map(Owner::Activity)
    );
    arbiter.reload("test", ms(5));
    assert_eq!(arbiter.next_deadline(), Some(ms(1005)));
    arbiter.command(activity(a.clone(), "default", 7), ms(1004));
    arbiter.expire(ms(1005));
    assert!(arbiter.activity(&b).is_none());
    assert!(arbiter.activity(&a).is_some());
    assert_eq!(arbiter.decision().dock, [other, a].map(Owner::Activity));
    assert_eq!(arbiter.next_deadline(), None);
}

#[test]
fn consecutive_reloads_only_give_republished_activities_a_new_grace_period() {
    let mut arbiter = Arbiter::default();
    for name in ["kept", "lost"] {
        arbiter.command(activity(id(name), "default", 1), ms(0));
    }
    arbiter.reload("test", ms(100));
    arbiter.command(activity(id("kept"), "default", 2), ms(500));
    arbiter.reload("test", ms(850));
    assert_eq!(arbiter.next_deadline(), Some(ms(1100)));
    arbiter.expire(ms(1100));
    assert!(arbiter.activity(&id("lost")).is_none());
    assert_eq!(arbiter.activity(&id("kept")).unwrap().priority, 2);
    assert_eq!(arbiter.next_deadline(), Some(ms(1850)));
    arbiter.command(activity(id("kept"), "default", 3), ms(1849));
    arbiter.expire(ms(1850));
    assert_eq!(arbiter.activity(&id("kept")).unwrap().priority, 3);
    assert_eq!(arbiter.next_deadline(), None);
}

#[test]
fn implicit_channels_wrong_kind_and_independent_defaults_resolve_before_display() {
    let mut policy = levels(&[("headsup", InterruptionLevel::Peek)]);
    policy.overrides.insert(
        "default".into(),
        ChannelOverride {
            resident: Some(Residency::Off),
            ..ChannelOverride::default()
        },
    );
    let mut arbiter = Arbiter::default();
    arbiter.configure("test".into(), policy, ms(0));
    arbiter.command(activity(id("a"), "headsup", 88), ms(1));
    arbiter.command(alert(id("b"), "unknown"), ms(2));
    assert!(arbiter.decision().dock.is_empty());
    assert_eq!(
        arbiter.decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("b")))
    );
    assert_eq!(arbiter.next_deadline(), Some(ms(3002)));
    assert_eq!(
        arbiter.drain_notices().collect::<Vec<_>>(),
        [
            Notice::UndeclaredChannel(ChannelId::new("test", "headsup")),
            Notice::UndeclaredChannel(ChannelId::new("test", "unknown")),
        ]
    );
    arbiter.command(HostCommand::Dismiss(id("b")), ms(3));
    arbiter.command(alert(ActivityId::new("host", "fault"), "host"), ms(4));
    assert_eq!(arbiter.next_deadline(), Some(ms(3004)));
    assert!(arbiter.drain_notices().next().is_none());
}

#[test]
fn temporary_activity_reenters_and_can_detach_while_wheel_cooldown_never_wakes_host() {
    let work = Rect::new(0., 0., 800., 600.);
    let viewport = Viewport {
        monitor: work,
        work,
    };
    let dock = viewport.dock();
    let mut stage = Stage::new(viewport, true, Monospace);
    let wheel = Input::Wheel {
        point: dock,
        delta: 120,
    };
    let mut p = PluginPolicy::default();
    p.channels.insert(
        "manual".into(),
        ChannelPolicy::Activity {
            resident: Residency::OnDemand,
        },
    );
    stage.handle(Input::Configure("test".into(), p), ms(0));
    for a in ["a", "b"] {
        stage.handle(Input::Command(activity(id(a), "manual", 1)), ms(0));
    }
    assert!(stage.arbiter().decision().dock.is_empty());
    stage.handle(Input::Down(dock, Gesture::Left), ms(0));
    stage.handle(Input::Up(dock), ms(0));
    assert_eq!(stage.arbiter().decision().dock, [Owner::Activity(id("b"))]);
    stage.handle(wheel.clone(), ms(10));
    assert_eq!(stage.arbiter().decision().dock, [Owner::Activity(id("a"))]);
    stage.handle(wheel.clone(), ms(149));
    assert_eq!(stage.arbiter().decision().dock, [Owner::Activity(id("a"))]);
    assert_eq!(stage.arbiter().next_deadline(), None);
    stage.handle(wheel.clone(), ms(150));
    assert!(stage.arbiter().decision().dock.is_empty());
    stage.handle(
        Input::Command(activity(id("resident"), "default", 10)),
        ms(200),
    );
    stage.handle(wheel.clone(), ms(290));
    assert_eq!(
        stage.arbiter().decision().dock,
        [id("resident"), id("b")].map(Owner::Activity)
    );
    stage.handle(Input::Leave, ms(300));
    stage.handle(Input::Leave, ms(500));
    assert_eq!(stage.arbiter().next_deadline(), Some(ms(3300)));
    stage.handle(Input::Move(dock), ms(3299));
    assert_eq!(stage.arbiter().next_deadline(), None);
    stage.handle(Input::Leave, ms(4000));
    stage.expire(ms(7000));
    assert_eq!(
        stage.arbiter().decision().dock,
        [Owner::Activity(id("resident"))]
    );
    stage.handle(wheel, ms(7001));
    stage.handle(
        Input::Restore(DetachedGroup {
            members: vec![id("b")],
            placement: Placement::clamped(0.25, 0.75),
        }),
        ms(7002),
    );
    assert_eq!(stage.arbiter().detached().count(), 1);
    assert_eq!(
        stage.arbiter().decision().dock,
        [Owner::Activity(id("resident"))]
    );
    assert_eq!(stage.arbiter().next_deadline(), None);
}

#[test]
fn peek_replaces_in_channel_and_waits_fifo_across_plugin_namespaces() {
    let mut arbiter = Arbiter::default();
    let policy = levels(&[
        ("peek", InterruptionLevel::Peek),
        ("other", InterruptionLevel::Peek),
    ]);
    arbiter.configure("test".into(), policy.clone(), ms(0));
    arbiter.configure("second".into(), policy, ms(0));
    arbiter.command(activity(id("resident"), "default", 10), ms(0));
    let second = ActivityId::new("second", "same-name");
    arbiter.command(alert(id("first"), "peek"), ms(10));
    arbiter.command(alert(second.clone(), "peek"), ms(20));
    arbiter.command(alert(id("third"), "other"), ms(30));
    arbiter.command(alert(id("replacement"), "peek"), ms(40));
    assert_eq!(
        arbiter.drain_notices().collect::<Vec<_>>(),
        [notice("first", AlertEndReason::Preempted)]
    );
    assert_eq!(
        arbiter.decision().dock,
        [
            Owner::Alert(id("replacement")),
            Owner::Activity(id("resident"))
        ]
    );
    assert_eq!(arbiter.next_deadline(), Some(ms(1540)));
    arbiter.command(alert(id("replacement"), "peek"), ms(500));
    assert_eq!(arbiter.next_deadline(), Some(ms(2000)));
    arbiter.expire(ms(2000));
    assert_eq!(
        arbiter.decision().dock,
        [
            Owner::Alert(second.clone()),
            Owner::Activity(id("resident"))
        ]
    );
    arbiter.expire(ms(5000));
    assert_eq!(arbiter.decision().dock, [Owner::Activity(id("resident"))]);
    assert_eq!(
        arbiter.drain_notices().collect::<Vec<_>>(),
        [
            notice("replacement", AlertEndReason::Timeout),
            Notice::AlertEnded(second, 0, AlertEndReason::Timeout),
            notice("third", AlertEndReason::Timeout),
        ]
    );
    arbiter.click_activity(&id("resident"), ms(5001));
    arbiter.command(alert(id("hidden-peek"), "peek"), ms(5002));
    assert_eq!(
        arbiter.drain_notices().collect::<Vec<_>>(),
        [notice("hidden-peek", AlertEndReason::Suppressed)]
    );
    assert_eq!(arbiter.next_deadline(), None);
}

#[test]
fn banner_pause_preemption_fifo_and_resume_floor_use_only_remaining_stay() {
    let mut arbiter = Arbiter::default();
    arbiter.configure(
        "test".into(),
        levels(&[("urgent", InterruptionLevel::Prominent)]),
        ms(0),
    );
    arbiter.command(alert(id("first"), "alert"), ms(0));
    arbiter.command(alert(id("second"), "alert"), ms(100));
    arbiter.banner_hover(true, ms(2800));
    assert_eq!(arbiter.next_deadline(), Some(ms(10100))); // Only the queued banner's TTL.
    arbiter.command(alert(id("urgent"), "urgent"), ms(4000));
    arbiter.command(alert(id("urgent-two"), "urgent"), ms(4001));
    assert_eq!(arbiter.next_deadline(), Some(ms(10000))); // The paused banner is back at the head.
    arbiter.close(ms(5000));
    assert_eq!(
        arbiter.decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("urgent-two")))
    );
    arbiter.close(ms(5100));
    assert_eq!(
        arbiter.decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("first")))
    );
    assert_eq!(arbiter.next_deadline(), Some(ms(5300)));
    arbiter.banner_hover(true, ms(5200));
    arbiter.banner_hover(false, ms(5300));
    assert_eq!(arbiter.next_deadline(), Some(ms(5750)));
    arbiter.expire(ms(5750));
    assert_eq!(
        arbiter.decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("second")))
    );
    assert_eq!(arbiter.next_deadline(), Some(ms(8750)));
    assert_eq!(
        arbiter.drain_notices().collect::<Vec<_>>(),
        [
            notice("urgent", AlertEndReason::User),
            notice("urgent-two", AlertEndReason::User),
            notice("first", AlertEndReason::Timeout),
        ]
    );
}

#[test]
fn user_expansion_requeues_active_banner_and_original_ttl_survives_update_and_preemption() {
    let mut arbiter = Arbiter::default();
    arbiter.configure(
        "test".into(),
        levels(&[("urgent", InterruptionLevel::Prominent)]),
        ms(0),
    );
    arbiter.command(activity(id("main"), "default", 2), ms(0));
    arbiter.command(activity(id("other"), "default", 1), ms(0));
    arbiter.command(alert(id("first"), "alert"), ms(100));
    arbiter.command(alert(id("second"), "alert"), ms(300));
    arbiter.click_activity(&id("other"), ms(1200));
    assert_eq!(
        arbiter.decision().expanded(Anchor::Dock),
        Some(&Owner::Activity(id("other")))
    );
    arbiter.command(alert(id("first"), "alert"), ms(4000));
    assert_eq!(arbiter.next_deadline(), Some(ms(10100)));
    arbiter.command(alert(id("urgent"), "urgent"), ms(4200));
    assert_eq!(
        arbiter.decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("urgent")))
    );
    arbiter.click_activity(&id("other"), ms(4201));
    assert_eq!(
        arbiter.decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("urgent")))
    );
    arbiter.expire(ms(10300));
    assert_eq!(
        arbiter.drain_notices().collect::<Vec<_>>(),
        [
            notice("first", AlertEndReason::Expired),
            notice("second", AlertEndReason::Expired)
        ]
    );
    assert_eq!(arbiter.next_deadline(), Some(ms(34200)));
    arbiter.expire(ms(34200));
    assert!(!arbiter.decision().any_expanded());
    assert_eq!(
        arbiter.drain_notices().collect::<Vec<_>>(),
        [notice("urgent", AlertEndReason::Timeout)]
    );
    assert_eq!(arbiter.next_deadline(), None);
}

#[test]
fn fullscreen_allows_only_opted_in_prominent_and_silent_removal_has_no_callback() {
    let mut policy = levels(&[
        ("ordinary", InterruptionLevel::Prominent),
        ("permitted", InterruptionLevel::Prominent),
        ("peek", InterruptionLevel::Peek),
    ]);
    for c in ["permitted", "peek"] {
        policy.overrides.insert(
            c.into(),
            ChannelOverride {
                break_fullscreen: Some(true),
                ..ChannelOverride::default()
            },
        );
    }
    let mut arbiter = Arbiter::default();
    arbiter.configure("test".into(), policy, ms(0));
    arbiter.set_hidden(true, ms(0));
    for (name, channel) in [
        ("a", "alert"),
        ("b", "ordinary"),
        ("c", "peek"),
        ("d", "permitted"),
        ("e", "permitted"),
    ] {
        arbiter.command(alert(id(name), channel), ms(1));
    }
    assert_eq!(
        arbiter.decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("d")))
    );
    assert_eq!(
        arbiter.drain_notices().collect::<Vec<_>>(),
        [
            notice("a", AlertEndReason::Suppressed),
            notice("b", AlertEndReason::Suppressed),
            notice("c", AlertEndReason::Suppressed),
        ]
    );
    arbiter.command(HostCommand::Dismiss(id("d")), ms(2));
    assert_eq!(
        arbiter.decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("e")))
    );
    arbiter.unload("test", ms(3));
    assert!(arbiter.drain_notices().next().is_none());
    assert!(!arbiter.decision().any_expanded());
    assert!(arbiter.hidden());
    assert!(arbiter.next_deadline().is_none());
}

#[test]
fn policy_changes_suppress_live_and_queued_alerts_and_plugin_switch_applies_to_both_layers() {
    let mut arbiter = Arbiter::default();
    let mut p = levels(&[("transient", InterruptionLevel::Banner)]);
    arbiter.configure("test".into(), p.clone(), ms(0));
    arbiter.command(activity(id("resident"), "default", 1), ms(0));
    arbiter.command(alert(id("first"), "transient"), ms(0));
    arbiter.command(alert(id("queued"), "transient"), ms(0));
    p.overrides.insert(
        "transient".into(),
        ChannelOverride {
            enabled: Some(false),
            ..ChannelOverride::default()
        },
    );
    arbiter.configure("test".into(), p.clone(), ms(100));
    assert!(!arbiter.decision().any_expanded());
    assert_eq!(arbiter.decision().dock, [Owner::Activity(id("resident"))]);
    assert_eq!(
        arbiter.drain_notices().collect::<Vec<_>>(),
        [
            notice("first", AlertEndReason::Suppressed),
            notice("queued", AlertEndReason::Suppressed),
        ]
    );
    p.enabled = false;
    arbiter.configure("test".into(), p, ms(200));
    assert!(arbiter.decision().dock.is_empty());
    arbiter.command(alert(id("later"), "alert"), ms(201));
    assert_eq!(
        arbiter.drain_notices().collect::<Vec<_>>(),
        [notice("later", AlertEndReason::Suppressed)]
    );
    assert_eq!(arbiter.next_deadline(), None);
}

#[test]
fn promotion_of_a_queued_channel_preserves_the_prominent_already_on_screen() {
    use InterruptionLevel::{Banner, Prominent};
    let mut policy = levels(&[("ordinary", Banner), ("urgent", Prominent)]);
    let mut arbiter = Arbiter::default();
    arbiter.configure("test".into(), policy.clone(), ms(0));
    arbiter.command(alert(id("first"), "ordinary"), ms(0));
    arbiter.command(alert(id("showing"), "urgent"), ms(100));
    policy.overrides.insert(
        "ordinary".into(),
        ChannelOverride {
            level: Some(Prominent),
            ..ChannelOverride::default()
        },
    );
    arbiter.configure("test".into(), policy, ms(1100));
    assert_eq!(
        arbiter.decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("showing")))
    );
    assert_eq!(arbiter.next_deadline(), Some(ms(30100)));
    arbiter.expire(ms(30100));
    assert_eq!(
        arbiter.decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("first")))
    );
    assert_eq!(arbiter.next_deadline(), Some(ms(60100)));
    assert_eq!(
        arbiter.drain_notices().collect::<Vec<_>>(),
        [notice("showing", AlertEndReason::Timeout)]
    );
}

#[test]
fn reserved_host_channel_is_not_a_plugin_declared_interruption_level() {
    let mut arbiter = Arbiter::default();
    arbiter.configure(
        "test".into(),
        levels(&[("host", InterruptionLevel::Prominent)]),
        ms(0),
    );
    arbiter.command(alert(id("foreign"), "host"), ms(0));
    assert_eq!(
        arbiter.alert(&id("foreign")).unwrap().1,
        InterruptionLevel::Banner
    );
    assert_eq!(
        arbiter.drain_notices().collect::<Vec<_>>(),
        [Notice::UndeclaredChannel(ChannelId::new("test", "host"))]
    );
}

#[test]
fn changing_a_temporary_channel_to_always_cancels_its_leave_deadline() {
    let mut arbiter = Arbiter::default();
    let mut policy = PluginPolicy::default();
    policy.channels.insert(
        "manual".into(),
        ChannelPolicy::Activity {
            resident: Residency::OnDemand,
        },
    );
    arbiter.configure("test".into(), policy.clone(), ms(0));
    arbiter.command(activity(id("a"), "manual", 1), ms(0));
    arbiter.click_idle(ms(10));
    arbiter.dock_hover(false, ms(50));
    assert_eq!(arbiter.next_deadline(), Some(ms(3050)));
    policy.overrides.insert(
        "manual".into(),
        ChannelOverride {
            resident: Some(Residency::Always),
            ..ChannelOverride::default()
        },
    );
    arbiter.configure("test".into(), policy, ms(100));
    assert_eq!(arbiter.decision().dock, [Owner::Activity(id("a"))]);
    assert_eq!(arbiter.next_deadline(), None);
}

#[test]
fn a_prominent_header_cannot_opt_the_user_into_breaking_fullscreen() {
    let mut p = PluginPolicy::default();
    p.channels.insert(
        "critical".into(),
        ChannelPolicy::Alert {
            level: InterruptionLevel::Prominent,
            enabled: true,
        },
    );
    let mut arbiter = Arbiter::default();
    arbiter.configure("test".into(), p.clone(), ms(0));
    arbiter.set_hidden(true, ms(0));
    arbiter.command(alert(id("header"), "critical"), ms(1));
    assert!(!arbiter.decision().any_expanded());
    assert_eq!(
        arbiter.drain_notices().collect::<Vec<_>>(),
        [notice("header", AlertEndReason::Suppressed)]
    );
    p.overrides.insert(
        "critical".into(),
        ChannelOverride {
            break_fullscreen: Some(true),
            ..ChannelOverride::default()
        },
    );
    arbiter.configure("test".into(), p, ms(2));
    arbiter.command(alert(id("user"), "critical"), ms(3));
    assert_eq!(
        arbiter.decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("user")))
    );
}
