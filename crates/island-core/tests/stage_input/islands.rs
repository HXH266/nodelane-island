use super::*;
use island_core::{
    DockEdge,
    activity::{BANNER_DURATION, PEEK_DURATION},
    stage::NavigationKey,
};
use regressions::{enable_prominent, group};

fn other(name: &str) -> ActivityId {
    ActivityId::new("other", name)
}

fn three_islands() -> (Host, Anchor, Anchor) {
    let mut h = Host::new(false);
    enable_prominent(&mut h);
    h.input(Input::Restore(group(&["b"], Point::new(120., 500.))));
    h.input(Input::Restore(group(&["c"], Point::new(1160., 500.))));
    // Dock 的高优先级单元不参与分岛选择，B 优先于后发布的 C。
    for (name, priority) in [("a", 3), ("b", 2), ("c", 1)] {
        h.upsert(snapshot(name, priority));
    }
    h.ticks(180);
    let (b, c) = (h.anchor("b"), h.anchor("c"));
    assert_ne!(b, c);
    assert!(matches!((b, c), (Anchor::Detached(_), Anchor::Detached(_))));
    (h, b, c)
}

fn assert_card(h: &Host, anchor: Anchor, owner: Owner) {
    assert_eq!(h.stage.arbiter().decision().expanded(anchor), Some(&owner));
    assert!(h.stage.reading_owners().any(|o| o == &owner));
    let card = BlobId::Expanded(anchor);
    let hit = h.stage.hit_test(h.blob(&card).contour.center).unwrap();
    assert_eq!((hit.blob, hit.owner), (card, Some(owner)));
}

// 两个岛使用完全相同的节点和文档代次，只有 Activity 身份不同。
pub(super) fn open_pair(mut a: ActivitySnapshot) -> (Host, BlobId) {
    let mut h = Host::new(true);
    let first = a.id.clone();
    h.input(restore(id("other"), Placement::clamped(0.8, 0.5)));
    h.upsert(a.clone());
    a.id = id("other");
    h.upsert(a);
    h.ticks(180);
    h.input(Input::OpenActivity(first, false));
    h.input(Input::OpenActivity(id("other"), false));
    h.ticks(180);
    let second = BlobId::Expanded(h.anchor("other"));
    (h, second)
}

#[test]
fn pointer_leave_closes_only_the_departed_island_and_escape_only_the_focused_one() {
    let (mut h, other) = open_pair(snapshot("a", 1));
    let b = *other.anchor();
    let both = |h: &Host| {
        assert_card(h, Anchor::Dock, Owner::Activity(id("a")));
        assert_card(h, b, Owner::Activity(id("other")));
    };
    h.input(Input::Move(h.blob(&CARD).contour.center));
    assert_eq!(h.stage.collapse_deadline(), None);
    h.input(Input::Move(h.blob(&other).contour.center));
    let due = h.now + Duration::from_millis(450);
    assert_eq!(h.stage.collapse_deadline(), Some(due));
    h.stage.expire(due - Duration::from_millis(1));
    both(&h);
    h.now = due;
    h.stage.expire(h.now);
    assert_eq!(h.stage.arbiter().decision().expanded(Anchor::Dock), None);
    assert_card(&h, b, Owner::Activity(id("other")));

    h.input(Input::OpenActivity(id("a"), true));
    h.ticks(180);
    both(&h);
    // 指针和最近一次快捷键都在 Dock，Esc 只认 Tab 移到的焦点。
    h.input(Input::Move(h.blob(&CARD).contour.center));
    h.input(Input::BeginNavigation);
    assert_eq!(h.stage.focus_anchor(), Some(Anchor::Dock));
    h.input(Input::Key(NavigationKey::Tab));
    assert_eq!(h.stage.focus_anchor(), Some(b));
    h.input(Input::Key(NavigationKey::Escape));
    assert!(!h.stage.navigating() && h.stage.arbiter().decision().expanded(b).is_none());
    h.ticks(180);
    assert_card(&h, Anchor::Dock, Owner::Activity(id("a")));
}

#[test]
fn prominent_preempts_only_its_island_and_outside_press_only_closes_user_expansions() {
    let (mut h, b, c) = three_islands();
    h.input(Input::OpenActivity(id("a"), false));
    let original = h.now + BANNER_DURATION;
    h.input(alert("notice", "alert"));
    h.input(Input::OpenActivity(id("c"), false));
    let check = |h: &Host, middle| {
        assert_eq!(h.stage.reading_owners().count(), 3);
        assert_card(h, Anchor::Dock, Owner::Activity(id("a")));
        assert_card(h, b, middle);
        assert_card(h, c, Owner::Activity(id("c")));
    };
    h.ticks(180);
    check(&h, Owner::Alert(id("notice")));
    assert_eq!(h.stage.arbiter().next_deadline(), Some(original));
    let remaining = original - h.now;
    h.input(Input::OpenActivity(id("b"), false));
    h.ticks(180);
    check(&h, Owner::Activity(id("b")));
    h.input(alert("call", "urgent"));
    h.ticks(180);
    check(&h, Owner::Alert(id("call")));
    h.input(Input::Command(HostCommand::Dismiss(id("call"))));
    // 被抢占的活动不自动重开，排队的 banner 沿用原剩余时长。
    let deadline = h.now + remaining;
    assert_eq!(
        h.stage.arbiter().decision().expanded(b),
        Some(&Owner::Alert(id("notice")))
    );
    h.input(Input::OutsideDown);
    assert!(h.stage.reading_owners().eq([&Owner::Alert(id("notice"))]));
    // Stage 还会为展开内容入场唤醒；这里只检查仲裁器的停留计时。
    assert_eq!(h.stage.arbiter().next_deadline(), Some(deadline));
    h.stage.expire(deadline - Duration::from_millis(1));
    assert_eq!(
        h.stage.arbiter().decision().expanded(b),
        Some(&Owner::Alert(id("notice")))
    );
    assert!(h.stage.drain_events().next().is_none());
    h.stage.expire(deadline);
    assert!(!h.stage.arbiter().decision().any_expanded());
    assert_eq!(h.stage.arbiter().next_deadline(), None);
    assert!(h.stage.drain_events().eq([StageEvent::AlertEnded(
        id("notice"),
        0,
        AlertEndReason::Timeout
    )]));
}

#[test]
fn detached_peek_uses_the_first_horizontal_slot_or_an_inward_side_readout() {
    for edge in [None, Some(DockEdge::Right)] {
        let mut h = Host::new(false);
        h.input(with_peek(PluginPolicy::default()));
        h.input(restore(
            id("b"),
            Placement {
                edge,
                ..Placement::clamped(0.8, 0.5)
            },
        ));
        h.upsert(snapshot("a", 2));
        h.upsert(snapshot("b", 1));
        h.input(Input::OpenActivity(id("a"), false));
        h.ticks(180);
        let b = h.anchor("b");
        let anchor = BlobId::Anchor(b);
        h.input(alert("peek", "brief"));
        h.ticks(180);
        let peek = Owner::Alert(id("peek"));
        assert_eq!(h.stage.arbiter().decision().peek(b), Some(&peek));
        let first = h.stage.segments(&anchor).next().unwrap();
        let point = if edge.is_some() {
            assert_eq!(first.owner, &Owner::Activity(id("b")));
            let rect = h.blob(&BlobId::Expanded(b)).contour.rect();
            near(rect.height, 34.);
            near(rect.right(), h.blob(&anchor).contour.rect().x - 6.);
            rect.midpoint()
        } else {
            assert_eq!(first.owner, &peek);
            assert!(first.rect.right() <= h.segment("b").rect.x + 0.01);
            first.rect.midpoint()
        };
        assert_eq!(h.stage.hit_test(point).unwrap().owner, Some(peek));
        h.click(point);
        assert_eq!(h.stage.arbiter().decision().peek(b), None);
        assert_card(&h, Anchor::Dock, Owner::Activity(id("a")));
        assert!(h.stage.drain_events().eq([StageEvent::AlertEnded(
            id("peek"),
            0,
            AlertEndReason::User
        )]));
        h.input(Input::OpenActivity(id("b"), false));
        h.input(alert("blocked", "brief"));
        assert!(h.stage.drain_events().eq([StageEvent::AlertEnded(
            id("blocked"),
            0,
            AlertEndReason::Suppressed
        )]));
    }
}

fn banner(id: ActivityId, revision: u64, clickable: bool) -> Input {
    let mut a = AlertSnapshot::new(id, snapshot("notice", 1).views);
    a.revision = revision;
    a.clickable = clickable;
    Input::Command(HostCommand::Alert(Box::new(a)))
}

fn overlapping_alerts(reduced: bool, back: Point, front: Placement) -> (Host, Anchor, Anchor) {
    let mut h = Host::new(reduced);
    enable_prominent(&mut h);
    // 两个插件发布同名 Activity，各自的提醒只跟随自己的分岛。
    h.input(restore(other("b"), viewport().placement(back)));
    h.input(restore(id("b"), front));
    h.upsert(other_snapshot("b", 1));
    h.upsert(snapshot("b", 1));
    h.ticks(144);
    let a = h.stage.anchor_for(&other("b")).unwrap();
    let b = h.anchor("b");
    assert!(matches!((a, b), (Anchor::Detached(_), Anchor::Detached(_))) && a != b);
    h.input(banner(other("back"), 41, true));
    h.ticks(144);
    h.input(Input::BeginNavigation);
    assert_eq!(h.stage.focus_anchor(), Some(a));
    h.input(alert("front", "urgent"));
    h.ticks(144);
    assert_eq!(h.stage.focus_anchor(), Some(a));
    (h, a, b)
}

fn activate_back(h: &mut Host, key: NavigationKey) {
    h.input(Input::Key(key));
    let mut events = h.stage.drain_events();
    assert!(matches!(events.next(),
        Some(StageEvent::AlertEnded(target, 41, AlertEndReason::Activated(1..)))
            if target == other("back")));
    assert!(events.next().is_none());
}

#[test]
fn a_covered_banner_keeps_keyboard_focus_but_only_activates_once_uncovered() {
    let (mut h, a, b) = overlapping_alerts(
        true,
        Point::new(300., 400.),
        viewport().placement(Point::new(300., 340.)),
    );
    // 四角都在强提醒轮廓内，排除只挡住中心、仍有可见操作区的情况。
    let back = h.blob(&BlobId::Expanded(a)).contour.rect();
    let front = h.blob(&BlobId::Expanded(b)).contour;
    for x in [back.x, back.right()] {
        for y in [back.y, back.bottom()] {
            assert!(front.sdf(Point::new(x, y)) < 0.);
        }
    }
    assert_eq!(
        h.stage.hit_test(back.midpoint()).unwrap().blob,
        BlobId::Expanded(b)
    );
    h.input(Input::Key(NavigationKey::Enter));
    assert!(h.stage.drain_events().next().is_none());

    h.input(Input::Command(HostCommand::Dismiss(id("front"))));
    h.ticks(100);
    assert_card(&h, a, Owner::Alert(other("back")));
    assert_eq!(h.stage.focus_anchor(), Some(a));
    activate_back(&mut h, NavigationKey::Enter);
}

#[test]
fn a_banner_exposed_only_at_the_corners_still_accepts_keyboard_activation() {
    for (reduced, key) in [(true, NavigationKey::Enter), (false, NavigationKey::Space)] {
        let left = viewport().work.x;
        let side = Placement {
            edge: Some(DockEdge::Left),
            ..viewport().placement(Point::new(left, 495.))
        };
        let (mut h, a, b) = overlapping_alerts(reduced, Point::new(left + 200., 400.), side);

        // 强提醒挡住横幅中心，竖排锚点挡住左边中段，但左上角仍能点到原横幅。
        let center = h.blob(&BlobId::Expanded(a)).contour.center;
        let hit = |p| h.stage.hit_test(p).unwrap();
        let x = left + 30.;
        assert_eq!(hit(center).blob, BlobId::Expanded(b));
        assert_eq!(hit(Point::new(x, center.y)).blob, BlobId::Anchor(b));
        let corner = hit(Point::new(x, 450.));
        assert!(!corner.blocked);
        assert_eq!(corner.blob, BlobId::Expanded(a));
        assert_eq!(corner.owner, Some(Owner::Alert(other("back"))));
        activate_back(&mut h, key);
        assert_card(&h, b, Owner::Alert(id("front")));
    }
}

#[test]
fn hovering_a_prominent_alert_elsewhere_keeps_the_focused_banner_paused() {
    let (mut h, b, _) = three_islands();
    let notice = other("notice");
    h.input(banner(notice.clone(), 0, false));
    h.ticks(100);
    let remaining = h.stage.arbiter().next_deadline().unwrap() - h.now;
    h.input(Input::BeginNavigation);
    assert_eq!(h.stage.focus_anchor(), Some(Anchor::Dock));
    assert_eq!(h.stage.arbiter().next_deadline(), None);
    h.input(alert("call", "urgent"));
    h.ticks(100);
    assert_card(&h, b, Owner::Alert(id("call")));
    let due = h.stage.arbiter().next_deadline().unwrap();
    h.input(Input::Move(h.blob(&BlobId::Expanded(b)).contour.center));
    assert_eq!(h.stage.arbiter().next_deadline(), Some(due));
    h.ticks(144 * 4);
    assert_eq!(h.stage.focus_anchor(), Some(Anchor::Dock));
    assert_card(&h, Anchor::Dock, Owner::Alert(notice));
    h.input(Input::EndNavigation);
    assert_eq!(h.stage.arbiter().next_deadline(), Some(h.now + remaining));
}

#[test]
fn a_blank_anchor_press_cannot_dismiss_a_new_banner_or_a_new_revision() {
    for next in ["new", "old"] {
        let mut h = Host::new(true);
        h.input(Input::Restore(group(&["a", "b"], Point::new(200., 500.))));
        h.upsert(snapshot("a", 1));
        h.upsert(snapshot("b", 1));
        h.ticks(100);
        let parked = h.anchor("a");
        assert!(matches!(parked, Anchor::Detached(_)));
        h.input(alert("old", "alert"));
        if next == "new" {
            h.input(banner(id(next), 72, false));
        }
        h.ticks(100);
        assert_card(&h, parked, Owner::Alert(id("old")));
        let (left, right) = (h.segment("a").rect, h.segment("b").rect);
        let gap = Point::new((left.right() + right.x) * 0.5, right.midpoint().y);
        let hit = h.stage.hit_test(gap).unwrap();
        assert_eq!((hit.blob, hit.owner), (BlobId::Anchor(parked), None));
        h.input(left_down(gap));
        assert!(h.stage.pointer_captured());
        // 两种换主都不改变空隙的命中结果，松手只能确认按下时的那一版。
        if next == "old" {
            h.input(banner(id(next), 72, false));
        } else {
            h.now = h.stage.arbiter().next_deadline().unwrap();
            h.stage.expire(h.now);
            assert!(h.stage.drain_events().eq([StageEvent::AlertEnded(
                id("old"),
                0,
                AlertEndReason::Timeout
            )]));
        }
        let current = Owner::Alert(id(next));
        assert_eq!(
            h.stage.arbiter().decision().expanded(parked),
            Some(&current)
        );
        h.input(Input::Up(gap));
        assert!(h.stage.drain_events().next().is_none());
        h.ticks(100);
        assert_card(&h, parked, current);
        h.click(gap);
        assert_eq!(h.stage.arbiter().decision().expanded(parked), None);
        assert!(h.stage.drain_events().eq([StageEvent::AlertEnded(
            id(next),
            72,
            AlertEndReason::User
        )]));
    }
}

#[test]
fn hovering_one_banner_pauses_only_its_stay_and_receipts_keep_the_publication() {
    let (mut h, b, _) = three_islands();
    // 两个插件使用相同渠道名和提醒 ID，只有 test 有可用的分岛。
    let notice = other("notice");
    h.input(banner(notice.clone(), 42, false));
    h.input(alert("notice", "alert"));
    let due = h.now + BANNER_DURATION;
    h.ticks(180);
    assert_card(&h, Anchor::Dock, Owner::Alert(notice.clone()));
    assert_card(&h, b, Owner::Alert(id("notice")));
    let left = due - h.now;
    h.input(Input::Move(h.blob(&BlobId::Expanded(b)).contour.center));
    assert_eq!(h.stage.arbiter().next_deadline(), Some(due));
    h.ticks(144 * 4);
    assert!(h.stage.drain_events().eq([StageEvent::AlertEnded(
        notice,
        42,
        AlertEndReason::Timeout
    )]));
    assert_card(&h, b, Owner::Alert(id("notice")));
    assert_eq!(h.stage.next_deadline(), None);
    h.input(Input::Leave);
    assert_eq!(h.stage.next_deadline(), Some(h.now + left));
    h.stage.expire(h.now + left);
    assert!(h.stage.drain_events().eq([StageEvent::AlertEnded(
        id("notice"),
        0,
        AlertEndReason::Timeout
    )]));
}

fn assert_single_alert_blob(h: &Host, blob: BlobId, owner: &Owner) {
    // 迁移时旧画面可以退场，但只有新落点可交互。
    let live = h.stage.frame().blobs.iter().filter(|b| b.interactive);
    assert!(
        live.filter(|b| matches!(b.owner, Some(Owner::Alert(_))))
            .map(|b| (b.id, b.owner.as_ref()))
            .eq([(blob, Some(owner))])
    );
}

fn assert_only_banner(h: &Host, anchor: Anchor, id: ActivityId) {
    let owner = Owner::Alert(id);
    assert_single_alert_blob(h, BlobId::Expanded(anchor), &owner);
    assert!(h.stage.reading_owners().eq([&owner]));
    assert_card(h, anchor, owner);
}

#[test]
fn a_live_banner_follows_effective_priority_then_first_publication_without_restarting() {
    let mut h = Host::new(true);
    for (name, x, priority) in [("a", 0.2, 2), ("b", 0.8, 1)] {
        h.input(restore(id(name), Placement::clamped(x, 0.5)));
        h.upsert(snapshot(name, priority));
    }
    h.ticks(180);
    let (a, b) = (h.anchor("a"), h.anchor("b"));
    assert!(matches!((a, b), (Anchor::Detached(_), Anchor::Detached(_))) && a != b);
    // 提醒与较低优先级的 Activity 同名，不能据此选择 B。
    let deadline = h.now + BANNER_DURATION;
    h.input(banner(id("b"), 41, false));
    let check = |h: &mut Host, anchor| {
        let arbiter = h.stage.arbiter();
        let owner = Owner::Alert(id("b"));
        assert!(arbiter.decision().expansions().eq([(anchor, &owner)]));
        assert_eq!(arbiter.next_deadline(), Some(deadline));
        h.ticks(48);
        assert_only_banner(h, anchor, id("b"));
        assert!(h.stage.drain_events().next().is_none());
    };
    check(&mut h, a);
    // 覆盖后同分，更新 A 不改变首次发布顺序；结束后重发才是新发布。
    h.input(Input::Configure(
        "test".into(),
        PluginPolicy {
            priority: Some(1),
            ..Default::default()
        },
    ));
    check(&mut h, b);
    h.upsert(snapshot("a", 3));
    check(&mut h, b);
    h.input(Input::Configure("test".into(), PluginPolicy::default()));
    check(&mut h, a);
    h.input(Input::Command(HostCommand::End(id("a"))));
    check(&mut h, b);
    h.upsert(snapshot("a", 1));
    check(&mut h, a);
    h.input(Input::ReturnMembers(vec![id("a"), id("b")]));
    assert!(h.stage.drain_events().eq([StageEvent::Placements(vec![])]));
    check(&mut h, Anchor::Dock);
    h.stage.expire(deadline - Duration::from_millis(1));
    assert_only_banner(&h, Anchor::Dock, id("b"));
    h.stage.expire(deadline);
    assert!(!h.stage.arbiter().decision().any_expanded());
    assert!(h.stage.drain_events().eq([StageEvent::AlertEnded(
        id("b"),
        41,
        AlertEndReason::Timeout
    )]));
}

#[test]
fn live_and_waiting_banners_follow_republication_and_return_together() {
    let mut h = Host::new(true);
    let saved = group(&["b", "offline"], Point::new(150., 500.));
    h.input(Input::Restore(saved.clone()));
    h.upsert(snapshot("b", 1));
    h.ticks(100);
    let b = h.anchor("b");
    // 宽限期仍有旧画面，但新代尚未发布；停用 Activity 渠道也应暂回 Dock。
    h.input(Input::Reload("test".into()));
    let due = h.now + BANNER_DURATION;
    h.input(banner(id("first"), 11, false));
    h.input(banner(id("next"), 12, false));
    h.ticks(48);
    assert_only_banner(&h, Anchor::Dock, id("first"));
    h.upsert(snapshot("b", 1));
    h.ticks(48);
    assert_only_banner(&h, b, id("first"));
    let mut off = PluginPolicy::default();
    off.overrides.insert(
        "default".into(),
        ChannelOverride {
            resident: Some(Residency::Off),
            ..Default::default()
        },
    );
    h.input(Input::Configure("test".into(), off));
    h.ticks(48);
    assert_only_banner(&h, Anchor::Dock, id("first"));
    h.input(Input::Configure("test".into(), PluginPolicy::default()));
    h.ticks(48);
    // 缺少离线成员的旧快照不能拆组或写入 Placement。
    h.input(Input::ReturnMembers(vec![id("b")]));
    assert_only_banner(&h, b, id("first"));
    assert_eq!(h.stage.arbiter().next_deadline(), Some(due));
    assert!(h.stage.drain_events().next().is_none());

    h.now = due;
    h.stage.expire(due);
    assert!(h.stage.drain_events().eq([StageEvent::AlertEnded(
        id("first"),
        11,
        AlertEndReason::Timeout
    )]));
    h.ticks(48);
    assert_only_banner(&h, b, id("next"));
    h.input(Input::ReturnMembers(saved.members));
    assert!(h.stage.drain_events().eq([StageEvent::Placements(vec![])]));
    h.ticks(48);
    assert_eq!(h.anchor("b"), Anchor::Dock);
    assert_only_banner(&h, Anchor::Dock, id("next"));
    let next_due = due + BANNER_DURATION;
    assert_eq!(h.stage.arbiter().next_deadline(), Some(next_due));
    h.stage.expire(next_due);
    assert!(h.stage.drain_events().eq([StageEvent::AlertEnded(
        id("next"),
        12,
        AlertEndReason::Timeout
    )]));
}

#[test]
fn a_waiting_island_takes_its_plugins_banners_from_the_dock_with_the_original_ttl() {
    let mut h = selector::open_queued(other_snapshot("item5", 1));
    h.input(Input::OutsideDown);
    let target = h.stage.anchor_for(&other("item5")).unwrap();
    let due = h.now + BANNER_DURATION;
    h.input(banner(other("first"), 31, false));
    let mut waiting = AlertSnapshot::new(other("waiting"), snapshot("waiting", 1).views);
    waiting.revision = 32;
    waiting.ttl = BANNER_DURATION - Duration::from_millis(1);
    let expires = h.now + waiting.ttl;
    h.input(Input::Command(HostCommand::Alert(Box::new(waiting))));
    assert_eq!(h.detached().count(), 4);
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(other("first")))
    );
    // 第五组候场结束时没有新输入，不能等下一次发布才交接在场和排队的提醒。
    h.ticks(360);
    assert_eq!(h.detached().count(), 5);
    assert_only_banner(&h, target, other("first"));
    assert_eq!(h.stage.arbiter().next_deadline(), Some(expires));
    h.stage.expire(expires);
    assert!(h.stage.drain_events().eq([StageEvent::AlertEnded(
        other("waiting"),
        32,
        AlertEndReason::Expired
    )]));
    assert_only_banner(&h, target, other("first"));
    assert_eq!(h.stage.arbiter().next_deadline(), Some(due));
    h.stage.expire(due);
    assert!(h.stage.drain_events().eq([StageEvent::AlertEnded(
        other("first"),
        31,
        AlertEndReason::Timeout
    )]));
}

#[test]
fn ending_a_restoring_group_hands_live_and_waiting_alerts_directly_to_the_fifth() {
    use InterruptionLevel::{Banner, Peek, Prominent};

    for level in [Prominent, Banner, Peek] {
        let mut h = Host::new(false);
        let mut policy = PluginPolicy::default();
        // 同渠道的 peek 会互相替换，用两个渠道让第二条排队。
        let alerts = [("first", 17), ("next", 18)];
        let channel = ChannelPolicy::Alert {
            level,
            enabled: true,
        };
        for (name, _) in alerts {
            policy.channels.insert(name.into(), channel);
        }
        h.input(Input::Configure("test".into(), policy));
        h.upsert(other_snapshot("chat", 1));
        h.input(Input::OpenActivity(other("chat"), false));
        h.ticks(144);
        for (x, activity) in [
            (0.1, snapshot("a", 2)),
            (0.3, other_snapshot("x", 1)),
            (0.5, other_snapshot("y", 1)),
            (0.7, other_snapshot("z", 1)),
            (0.9, snapshot("b", 1)),
        ] {
            h.input(restore(activity.id.clone(), Placement::clamped(x, 0.5)));
            h.upsert(activity);
        }
        let (a, b) = (h.anchor("a"), h.anchor("b"));
        let mut due = h.now + PEEK_DURATION;
        for (name, revision) in alerts {
            let mut alert = AlertSnapshot::new(id(name), snapshot(name, 1).views);
            alert.channel = name.into();
            alert.revision = revision;
            alert.duration = Some(PEEK_DURATION);
            if name == "first" {
                // 在场横幅已过排队期限，途经展开的 Dock 就会误报 Expired。
                alert.ttl = Duration::from_millis(100);
            }
            h.input(Input::Command(HostCommand::Alert(Box::new(alert))));
        }
        let chat = Owner::Activity(other("chat"));
        let check = |h: &Host, anchor, name| {
            let d = h.stage.arbiter().decision();
            assert_eq!(
                d.expanded(Anchor::Dock),
                Some(&chat),
                "{level:?} at {anchor:?}"
            );
            let live = if level == Peek {
                d.peek(anchor)
            } else {
                d.expanded(anchor)
            };
            assert_eq!(live, Some(&Owner::Alert(id(name))), "{level:?}");
        };
        let elapsed = Duration::from_millis(128);
        h.now += elapsed;
        h.stage.advance(elapsed.as_secs_f32(), h.now);
        check(&h, a, "first");
        assert!(!h.detached().any(|blob| blob.id == BlobId::Anchor(b)));
        // End 释放恢复名额，当帧就应由 B 接手，不能等下一帧纠正。
        h.input(Input::Command(HostCommand::End(id("a"))));
        assert!(h.blob(&BlobId::Anchor(b)).interactive);
        assert_eq!(h.stage.drain_events().next(), None, "{level:?}");
        for (name, revision) in alerts {
            check(&h, b, name);
            assert_eq!(h.stage.arbiter().next_deadline(), Some(due));
            h.stage.expire(due);
            assert!(h.stage.drain_events().eq([StageEvent::AlertEnded(
                id(name),
                revision,
                AlertEndReason::Timeout
            )]));
            due += PEEK_DURATION;
        }
    }
}

#[test]
fn a_live_peek_follows_the_dragged_activity_through_merge_and_tear() {
    let mut h = Host::new(true);
    h.input(with_peek(PluginPolicy::default()));
    let destination = Point::new(1120., 532.);
    h.input(Input::Restore(group(&["low"], destination)));
    h.input(Input::Restore(group(&["high"], Point::new(160., 532.))));
    h.upsert(snapshot("high", 2));
    h.upsert(snapshot("low", 1));
    h.ticks(100);
    let target = h.anchor("low");
    let due = h.now + PEEK_DURATION;
    h.input(alert("brief", "brief"));
    let check = |h: &mut Host, anchor| {
        let peek = Owner::Alert(id("brief"));
        assert_eq!(h.stage.arbiter().decision().peek(anchor), Some(&peek));
        assert_eq!(h.stage.arbiter().next_deadline(), Some(due));
        h.ticks(48);
        assert_single_alert_blob(h, BlobId::Anchor(anchor), &peek);
    };
    let source = h.anchor("high");
    check(&mut h, source);
    // 只能从 Activity 起拖；提醒随它合入目标，再随同一单元撕出，不成为停放成员。
    h.input(left_down(h.segment_center("high")));
    h.input(Input::Move(destination));
    h.input(Input::Up(destination));
    assert_eq!(h.take_placement(), group(&["low", "high"], destination));
    assert_eq!(h.anchor("high"), target);
    check(&mut h, target);
    let to = Point::new(640., 782.);
    h.input(left_down(h.segment_center("high")));
    h.input(Input::Move(to));
    h.input(Input::Up(to));
    let torn = h.anchor("high");
    assert_ne!(torn, target);
    assert_eq!(h.anchor("low"), target);
    assert!(h.stage.drain_events().eq([StageEvent::Placements(vec![
        group(&["low"], destination),
        group(&["high"], to),
    ])]));
    check(&mut h, torn);
    h.stage.expire(due);
    assert!(h.stage.drain_events().eq([StageEvent::AlertEnded(
        id("brief"),
        0,
        AlertEndReason::Timeout
    )]));
}

#[test]
fn fullscreen_exposes_only_the_permitted_group_and_manual_pause_suppresses_it() {
    let (mut h, b, _) = three_islands();
    h.input(Input::Foreground(Foreground::Fullscreen));
    h.ticks(180);
    assert!(h.stage.frame().blobs.is_empty());
    h.input(alert("ordinary", "alert"));
    h.input(alert("call", "urgent"));
    for _ in 0..180 {
        h.tick();
        assert!(
            h.stage
                .frame()
                .blobs
                .iter()
                .all(|blob| *blob.id.anchor() == b)
        );
    }
    assert_eq!(h.blob(&BlobId::Anchor(b)).opacity, 1.);
    assert_card(&h, b, Owner::Alert(id("call")));
    h.input(Input::Hidden(true));
    h.input(alert("paused", "urgent"));
    h.ticks(180);
    assert!(h.stage.frame().blobs.is_empty());
    assert_eq!(h.stage.next_deadline(), None);
    assert!(h.stage.drain_events().eq(
        ["ordinary", "call", "paused"].map(|name| StageEvent::AlertEnded(
            id(name),
            0,
            AlertEndReason::Suppressed
        ))
    ));
}
