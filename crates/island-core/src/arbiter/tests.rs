use super::*;
use Anchor::Dock;
use InterruptionLevel::{Banner, Peek, Prominent};

const LEFT: GroupId = GroupId(1);
const RIGHT: GroupId = GroupId(2);
const A: Anchor = Anchor::Detached(LEFT);
const B: Anchor = Anchor::Detached(RIGHT);

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn id(name: &str) -> ActivityId {
    ActivityId::new("test", name)
}

fn other(name: &str) -> ActivityId {
    ActivityId::new("other", name)
}

fn home() -> ActivityId {
    ActivityId::new("home", "main")
}

fn activity(id: ActivityId, priority: u8) -> Box<ActivitySnapshot> {
    Box::new(ActivitySnapshot {
        id,
        channel: DEFAULT_ACTIVITY_CHANNEL.into(),
        priority,
        active: false,
        accent: None,
        views: ActivityViews::default(),
    })
}

fn alert(id: AlertId, channel: &str) -> HostCommand {
    let mut snapshot = AlertSnapshot::new(id, ActivityViews::default());
    snapshot.channel = channel.into();
    HostCommand::Alert(Box::new(snapshot))
}

fn park(arbiter: &mut Arbiter, left: &[ActivityId], right: &[ActivityId], now: Duration) {
    arbiter.set_parked([(LEFT, left, true), (RIGHT, right, true)].into_iter());
    arbiter.reconcile(now);
}

fn setup() -> Arbiter {
    let mut arbiter = Arbiter::default();
    let mut policy = PluginPolicy::default();
    for (channel, level) in [
        ("news", Banner),
        ("brief", Peek),
        ("urgent", Prominent),
        ("local", Prominent),
    ] {
        policy.channels.insert(
            channel.into(),
            ChannelPolicy::Alert {
                level,
                enabled: true,
            },
        );
        if level == Prominent && channel != "local" {
            policy
                .overrides
                .entry(channel.into())
                .or_default()
                .break_fullscreen = Some(true);
        }
    }
    for plugin in ["test", "other", "home"] {
        arbiter.configure(plugin.into(), policy.clone(), ms(0));
    }
    for member in [home(), id("one"), id("two"), other("three")] {
        arbiter.upsert(activity(member, 1));
    }
    park(
        &mut arbiter,
        &[id("one"), id("two")],
        &[other("three")],
        ms(0),
    );
    arbiter
}

#[test]
fn activity_and_more_share_only_their_own_expansion() {
    let mut a = setup();
    assert_eq!(
        a.decision().members(A),
        [id("one"), id("two")].map(Owner::Activity)
    );
    for member in [home(), id("one"), other("three"), id("two")] {
        a.click_activity(&member, ms(0));
    }
    assert_eq!(a.decision().expansions().count(), 3);
    assert_eq!(a.decision().expanded(A), Some(&Owner::Activity(id("two"))));
    a.open_more(A, ms(1));
    a.open_more(B, ms(2));
    a.close(ms(3));
    assert_eq!(a.decision().expanded(Dock), None);
    assert_eq!(a.decision().expanded(A), Some(&Owner::Overflow(A)));
    a.close_at(Anchor::More(Some(LEFT), 0), ms(4));
    assert!(a.decision().is_expanded(&Owner::Overflow(B)));
    a.command(HostCommand::End(other("three")), ms(5));
    assert!(!a.decision().any_expanded());
}

#[test]
fn batch_close_keeps_alerts_and_resumes_waiting_banners_once() {
    let mut a = setup();
    a.click_activity(&home(), ms(0));
    a.open_more(A, ms(0));
    a.open_more(B, ms(0));
    a.command(alert(id("waiting"), "news"), ms(10));
    let banner = Owner::Alert(id("waiting"));
    assert!(a.close_user_expansions(true, ms(100)));
    assert!(a.decision().is_expanded(&Owner::Activity(home())));
    assert_eq!(a.decision().expanded(A), Some(&banner));
    assert_eq!(a.decision().expanded(B), None);
    assert!(!a.close_user_expansions(true, ms(110)));

    a.open_more(B, ms(120));
    assert!(a.close_user_expansions(false, ms(200)));
    assert!(!a.close_user_expansions(false, ms(210)));
    assert!(a.decision().expansions().eq([(A, &banner)]));
    assert_eq!(a.next_deadline(), Some(ms(3100)));
    assert!(a.drain_notices().next().is_none());
}

#[test]
fn peeks_replace_and_suppress_locally_without_hiding_other_first_segments() {
    let mut a = setup();
    a.click_activity(&home(), ms(0));
    a.command(alert(id("first"), "brief"), ms(10));
    a.command(alert(other("first"), "brief"), ms(20));
    a.command(alert(id("new"), "brief"), ms(30));
    assert_eq!(
        a.decision().members(A),
        [
            Owner::Alert(id("new")),
            Owner::Activity(id("one")),
            Owner::Activity(id("two"))
        ]
    );
    a.click_activity(&id("one"), ms(50));
    assert_eq!(a.decision().peek(A), None);
    assert_eq!(a.decision().peek(B), Some(&Owner::Alert(other("first"))));
    assert_eq!(a.next_deadline(), Some(ms(1520)));
    a.expire(ms(1520));
    assert_eq!(
        a.drain_notices().collect::<Vec<_>>(),
        [
            Notice::AlertEnded(id("first"), 0, AlertEndReason::Preempted),
            Notice::AlertEnded(id("new"), 0, AlertEndReason::Suppressed),
            Notice::AlertEnded(other("first"), 0, AlertEndReason::Timeout),
        ]
    );
}

#[test]
fn moving_hover_and_prominent_preemption_keep_independent_banner_clocks() {
    let mut a = setup();
    a.click_activity(&home(), ms(0));
    a.command(alert(id("a"), "news"), ms(0));
    a.command(alert(other("b"), "news"), ms(100));
    a.command(alert(id("queued"), "news"), ms(200));
    a.hover_banner(Some(A), ms(2800));
    assert_eq!(a.next_deadline(), Some(ms(3100)));
    a.hover_banner(Some(B), ms(3000));
    assert_eq!(a.next_deadline(), Some(ms(3450)));
    a.command(alert(id("interrupt"), "urgent"), ms(3100));
    assert!(!a.allows_anchor_click(A));
    assert!(a.allows_anchor_click(B));
    a.close_at(A, ms(3300));
    a.hover_banner(None, ms(3400));
    assert_eq!(a.next_deadline(), Some(ms(3650)));
    a.expire(ms(3650));
    assert_eq!(a.decision().expanded(A), Some(&Owner::Alert(id("queued"))));
    assert_eq!(a.next_deadline(), Some(ms(3850)));
    a.expire(ms(3850));
    assert_eq!(a.decision().expanded(Dock), Some(&Owner::Activity(home())));
    assert_eq!(
        a.drain_notices().collect::<Vec<_>>(),
        [
            Notice::AlertEnded(id("interrupt"), 0, AlertEndReason::User),
            Notice::AlertEnded(id("a"), 0, AlertEndReason::Timeout),
            Notice::AlertEnded(other("b"), 0, AlertEndReason::Timeout),
        ]
    );
}

#[test]
fn alerts_and_previews_follow_effective_rank_not_a_matching_id_or_a_dock_member() {
    let mut a = setup();
    a.command(HostCommand::Upsert(activity(id("main"), 100)), ms(0));
    park(&mut a, &[id("one")], &[id("two"), other("three")], ms(0));
    let owner = Owner::Alert(id("one"));
    let preview = id(&format!("{PREVIEW_ALERT_PREFIX}news"));
    a.command(alert(id("one"), "news"), ms(1));
    a.command(alert(preview.clone(), "alert"), ms(2));
    assert!(a.decision().expansions().eq([(B, &owner)]));

    // 刷新不改变到达顺序；提高声明优先级后，用户覆盖又让两项同分。
    a.command(HostCommand::Upsert(activity(id("one"), 1)), ms(3));
    assert_eq!(a.decision().expanded(B), Some(&owner));
    a.command(HostCommand::Upsert(activity(id("one"), 2)), ms(4));
    assert!(a.decision().expansions().eq([(A, &owner)]));
    let mut policy = a.policies["test"].clone();
    policy.priority = Some(5);
    a.configure("test".into(), policy, ms(5));
    assert!(a.decision().expansions().eq([(B, &owner)]));
    a.command(HostCommand::End(id("one")), ms(6));
    assert_eq!(a.decision().expanded(B), Some(&owner));
    assert_eq!(a.next_deadline(), Some(ms(3001)));
    a.close_at(B, ms(7));
    let preview = Owner::Alert(preview);
    assert!(a.decision().expansions().eq([(B, &preview)]));
    a.command(HostCommand::End(id("two")), ms(8));
    assert!(a.decision().expansions().eq([(Dock, &preview)]));
    assert_eq!(a.next_deadline(), Some(ms(3007)));
}

#[test]
fn off_and_reload_grace_do_not_host_alerts_until_a_live_member_returns() {
    let mut a = setup();
    park(&mut a, &[id("one")], &[id("two"), other("three")], ms(0));
    a.command(alert(id("old"), "news"), ms(0));
    let old = Owner::Alert(id("old"));
    assert_eq!(a.decision().expanded(B), Some(&old));
    for (resident, anchor) in [(Residency::Off, Dock), (Residency::OnDemand, B)] {
        let mut policy = a.policies["test"].clone();
        policy
            .overrides
            .entry("default".into())
            .or_default()
            .resident = Some(resident);
        a.configure("test".into(), policy, ms(10));
        assert!(a.decision().expansions().eq([(anchor, &old)]));
    }

    a.reload("test", ms(50));
    assert!(a.alert(&id("old")).is_none());
    a.command(alert(id("new"), "news"), ms(100));
    let new = Owner::Alert(id("new"));
    assert!(a.decision().expansions().eq([(Dock, &new)]));
    assert_eq!(a.decision().members(A), [Owner::Activity(id("one"))]);
    a.command(HostCommand::Upsert(activity(id("one"), 1)), ms(200));
    assert!(a.decision().expansions().eq([(A, &new)]));
    a.expire(ms(1050));
    assert!(a.activity(&id("two")).is_none());
    assert_eq!(a.next_deadline(), Some(ms(3100)));
    assert!(a.drain_notices().next().is_none());
}

#[test]
fn moving_into_an_occupied_queue_preserves_its_head_and_the_original_ttl() {
    let mut a = setup();
    let mut moving = AlertSnapshot::new(id("moving"), ActivityViews::default());
    moving.channel = "news".into();
    moving.ttl = ms(1800);
    a.command(HostCommand::Alert(Box::new(moving.clone())), ms(0));
    a.command(alert(other("resident"), "news"), ms(100));
    park(&mut a, &[], &[id("one"), other("three")], ms(1000));
    assert_eq!(
        a.decision().expanded(B),
        Some(&Owner::Alert(other("resident")))
    );
    assert_eq!(a.decision().expanded(A), None);
    moving.revision = 7;
    moving.ttl = ms(9000);
    a.command(HostCommand::Alert(Box::new(moving)), ms(1500));
    a.click_activity(&home(), ms(1550));
    park(&mut a, &[], &[other("three")], ms(1600));
    assert_eq!(a.next_deadline(), Some(ms(1800)));
    a.expire(ms(1800));
    a.close(ms(1900));
    park(&mut a, &[id("one")], &[other("three")], ms(2000));
    assert!(a.decision().expanded(A).is_none());
    assert_eq!(a.next_deadline(), Some(ms(3100)));
    assert_eq!(
        a.drain_notices().collect::<Vec<_>>(),
        [Notice::AlertEnded(id("moving"), 7, AlertEndReason::Expired)]
    );
}

#[test]
fn paused_banner_follows_placement_but_not_channel_resolution_and_never_replays() {
    let mut a = setup();
    a.command(alert(id("notice"), "new"), ms(0));
    let owner = Owner::Alert(id("notice"));
    assert_eq!(a.decision().expanded(A), Some(&owner));
    a.hover_banner(Some(A), ms(600));
    let mut policy = PluginPolicy::default();
    policy
        .channels
        .insert("new".into(), ChannelPolicy::DEFAULT_ALERT);
    a.configure("test".into(), policy, ms(900));
    assert_eq!(a.decision().expanded(A), Some(&owner));
    assert_eq!(a.next_deadline(), None);
    park(&mut a, &[], &[id("one"), other("three")], ms(1000));
    assert_eq!(a.decision().expanded(B), Some(&owner));
    assert_eq!(a.next_deadline(), Some(ms(3400)));
    park(&mut a, &[], &[other("three")], ms(1500));
    assert_eq!(a.decision().expanded(Dock), Some(&owner));
    park(&mut a, &[id("two")], &[other("three")], ms(2000));
    assert!(a.decision().expansions().eq([(A, &owner)]));
    a.expire(ms(3400));
    park(&mut a, &[], &[], ms(3500));
    assert!(!a.decision().any_expanded());
    assert_eq!(
        a.drain_notices().collect::<Vec<_>>(),
        [
            Notice::UndeclaredChannel(ChannelId::new("test", "new")),
            Notice::AlertEnded(id("notice"), 0, AlertEndReason::Timeout),
        ]
    );
}

#[test]
fn merging_groups_appends_the_entire_incoming_queue_after_the_residents() {
    let mut a = setup();
    a.command(alert(id("first"), "news"), ms(0));
    a.command(alert(id("second"), "alert"), ms(100));
    a.command(alert(other("resident"), "news"), ms(200));
    a.command(alert(id("last"), "news"), ms(300));
    a.command(alert(other("next"), "alert"), ms(400));
    let merged = [other("three"), id("two"), id("one")];
    park(&mut a, &[], &merged, ms(1000));
    assert_eq!(a.decision().expansions().count(), 1);
    assert_eq!(
        a.decision().expanded(B),
        Some(&Owner::Alert(other("resident")))
    );
    a.close_at(B, ms(1100));
    assert_eq!(a.decision().expanded(B), Some(&Owner::Alert(other("next"))));
    a.close_at(B, ms(1200));
    assert_eq!(a.decision().expanded(B), Some(&Owner::Alert(id("first"))));
    assert_eq!(a.next_deadline(), Some(ms(3200)));
    a.expire(ms(3200));
    assert_eq!(a.decision().expanded(B), Some(&Owner::Alert(id("second"))));
    a.close_at(B, ms(3300));
    assert_eq!(a.decision().expanded(B), Some(&Owner::Alert(id("last"))));
}

#[test]
fn changing_level_replaces_same_channel_peeks_after_recovery() {
    let mut a = setup();
    park(&mut a, &[], &[], ms(0));
    a.command(alert(id("old"), "news"), ms(0));
    park(&mut a, &[id("one")], &[], ms(100));
    a.command(alert(id("new"), "news"), ms(200));
    let mut policy = a.policies["test"].clone();
    policy.overrides.entry("news".into()).or_default().level = Some(Peek);
    a.configure("test".into(), policy, ms(300));
    assert_eq!(a.decision().peek(Dock), None);
    assert_eq!(a.decision().peek(A), Some(&Owner::Alert(id("new"))));
    assert_eq!(
        a.drain_notices().collect::<Vec<_>>(),
        [Notice::AlertEnded(id("old"), 0, AlertEndReason::Preempted)]
    );
}

#[test]
fn queued_group_keeps_members_but_alerts_wait_on_dock_and_follow_it_back() {
    let mut a = setup();
    a.command(alert(id("first"), "news"), ms(0));
    a.command(alert(id("waiting"), "news"), ms(20));
    a.set_parked([(LEFT, [id("one")].as_slice(), false)].into_iter());
    a.reconcile(ms(100));
    assert_eq!(a.decision().members(A), [Owner::Activity(id("one"))]);
    assert_eq!(
        a.decision().expanded(Dock),
        Some(&Owner::Alert(id("first")))
    );
    a.close(ms(200));
    let owner = Owner::Alert(id("waiting"));
    assert_eq!(a.decision().expanded(Dock), Some(&owner));
    assert_eq!(a.next_deadline(), Some(ms(3200)));
    a.hover_banner(Some(Dock), ms(3100));
    a.command(alert(id("fresh"), "news"), ms(3200));
    assert!(a.decision().expansions().eq([(Dock, &owner)]));
    park(&mut a, &[id("one")], &[], ms(4000));
    assert!(a.decision().expansions().eq([(A, &owner)]));
    assert_eq!(a.next_deadline(), Some(ms(4100)));
    a.expire(ms(4100));
    assert_eq!(a.decision().expanded(A), Some(&Owner::Alert(id("fresh"))));
    assert_eq!(a.next_deadline(), Some(ms(7100)));
    assert_eq!(
        a.drain_notices().collect::<Vec<_>>(),
        [
            Notice::AlertEnded(id("first"), 0, AlertEndReason::User),
            Notice::AlertEnded(id("waiting"), 0, AlertEndReason::Timeout),
        ]
    );
}

#[test]
fn host_alert_stays_on_dock_and_acknowledges_only_its_first_appearance() {
    let mut a = setup();
    let host = AlertId::new(HOST_ALERT_CHANNEL, "fault");
    a.upsert(activity(host.clone(), 100));
    park(&mut a, std::slice::from_ref(&host), &[], ms(0));
    a.command(alert(host, HOST_ALERT_CHANNEL), ms(0));
    assert_eq!(a.record_host_alert(|| true).as_deref(), Some("fault"));
    a.click_activity(&home(), ms(1));
    a.close(ms(2));
    assert!(a.decision().expanded(A).is_none());
    assert!(a.record_host_alert(|| true).is_none());
}

#[test]
fn direct_transient_only_yields_to_prominent_at_its_source() {
    let mut a = setup();
    a.click_activity(&home(), ms(0));
    a.click_activity(&id("one"), ms(0));
    a.command(alert(other("there"), "urgent"), ms(1));
    let mut t = TransientSnapshot::new(id("transient"), ActivityViews::default());
    t.anchor = TransientAnchor::Activity(id("one"));
    t.initial = TransientStart::Expanded(1);
    a.command(HostCommand::Transient(Box::new(t)), ms(2));
    assert!(a.transient.is_some());
    assert_eq!(a.decision().expanded(A), None);
    assert_eq!(a.decision().expanded(Dock), Some(&Owner::Activity(home())));
    a.command(alert(home(), "local"), ms(3));
    assert!(a.transient.is_some());
    assert!(!a.allows_transient(&TransientSnapshot::new(
        id("pointer"),
        ActivityViews::default()
    )));
    a.command(alert(id("here"), "urgent"), ms(4));
    assert_eq!(a.decision().expansions().count(), 3);
    assert_eq!(
        a.drain_notices().collect::<Vec<_>>(),
        [Notice::TransientEnded(id("transient"))]
    );
}

#[test]
fn fullscreen_only_exposes_approved_targets_and_pause_clears_all() {
    let mut a = setup();
    a.set_hidden(true, ms(0));
    a.command(alert(id("blocked"), "local"), ms(1));
    a.command(alert(id("a"), "urgent"), ms(2));
    assert!(a.decision().dock.is_empty() && a.decision().members(B).is_empty());
    assert_eq!(a.decision().expanded(A), Some(&Owner::Alert(id("a"))));
    a.command(alert(other("b"), "urgent"), ms(3));
    assert_eq!(a.decision().expansions().count(), 2);
    a.set_visibility(Visibility::Paused, ms(4));
    a.command(alert(id("suppressed"), "urgent"), ms(5));
    assert!(!a.decision().any_expanded());
    assert!(a.decision().members(A).is_empty() && a.decision().members(B).is_empty());
    assert_eq!(a.next_deadline(), None);
    assert_eq!(
        a.drain_notices().collect::<Vec<_>>(),
        [id("blocked"), id("a"), other("b"), id("suppressed")].map(|id| Notice::AlertEnded(
            id,
            0,
            AlertEndReason::Suppressed
        ))
    );
}
