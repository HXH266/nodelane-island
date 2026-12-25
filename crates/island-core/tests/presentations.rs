use island_core::{
    Stage,
    activity::{
        ActivityId, ActivitySnapshot, ActivityViews, AlertSnapshot, ChannelPolicy, DetachedGroup,
        ExpandedViews, HostCommand, InterruptionLevel, Placement, Presentation, Residency,
    },
    arbiter::{ChannelOverride, Owner, PluginPolicy},
    geometry::{Point, Viewport},
    layout::{Monospace, Slot},
    scene::{Anchor, BlobId, SegmentKind},
    stage::{Foreground, Gesture, Input},
    view::{Rect, TextStyle, View},
};
use std::time::Duration;

const COMPACT: Option<Presentation> = Some(Presentation::Compact);
const MINIMAL: Option<Presentation> = Some(Presentation::Minimal);
const EXPANDED: Option<Presentation> = Some(Presentation::Expanded);
const DOCK: BlobId = BlobId::Anchor(Anchor::Dock);

fn id(name: &str) -> ActivityId {
    ActivityId::new("test", name)
}

fn viewport(width: f32) -> Viewport {
    Viewport {
        monitor: Rect::new(0., 0., 1920., 1080.),
        work: Rect::new(0., 0., width, 1040.),
    }
}

fn snapshot(id: &ActivityId, priority: u8) -> ActivitySnapshot {
    ActivitySnapshot {
        id: id.clone(),
        channel: "default".into(),
        priority,
        active: false,
        prevent_auto_hide: false,
        accent: None,
        views: ActivityViews {
            compact_leading: Some(View::canvas(100., 16., vec![])),
            minimal: Some(View::ring(0.5, None)),
            expanded: ExpandedViews {
                center: Some(View::text("expanded", TextStyle::Title)),
                ..Default::default()
            },
            ..Default::default()
        },
    }
}

fn residency(resident: Residency) -> Input {
    let mut policy = PluginPolicy::default();
    policy.overrides.insert(
        "default".into(),
        ChannelOverride {
            resident: Some(resident),
            ..Default::default()
        },
    );
    Input::Configure("test".into(), policy)
}

struct Host<'a, const N: usize> {
    stage: Stage<Monospace>,
    ids: [&'a ActivityId; N],
    now: Duration,
}

impl<'a, const N: usize> Host<'a, N> {
    fn new(width: f32, ids: [&'a ActivityId; N]) -> Self {
        Self {
            stage: Stage::new(viewport(width), true, Monospace),
            ids,
            now: Duration::ZERO,
        }
    }

    fn input(&mut self, input: Input) {
        self.stage.handle(input, self.now);
    }

    fn upsert(&mut self, snapshot: ActivitySnapshot) {
        self.input(Input::Command(HostCommand::Upsert(Box::new(snapshot))));
    }

    fn expire_after(&mut self, ms: u64) {
        self.now += Duration::from_millis(ms);
        self.stage.expire(self.now);
    }

    fn tick(&mut self) -> bool {
        let dt = Duration::from_millis(10);
        self.now += dt;
        self.stage.advance(dt.as_secs_f32(), self.now)
    }

    fn settle(&mut self) {
        for _ in 0..160 {
            self.tick();
        }
        assert!(self.stage.is_settled());
    }

    fn click(&mut self, point: Point) {
        self.input(Input::Down(point, Gesture::Left));
        self.input(Input::Up(point));
    }

    fn segment_center(&self, id: &ActivityId) -> Point {
        let owner = Owner::Activity(id.clone());
        self.stage
            .segments(&DOCK)
            .find(|s| s.owner == &owner)
            .expect("visible Dock Segment")
            .rect
            .midpoint()
    }

    /// Query every Activity before the drain. Compare complete batches, including multiplicity.
    #[track_caller]
    fn expect(&mut self, current: [Option<Presentation>; N], changed: &[&ActivityId]) {
        assert_eq!(self.ids.map(|id| self.stage.presentation(id)), current);
        let mut expected: Vec<_> = self
            .ids
            .into_iter()
            .zip(current)
            .filter(|(id, _)| changed.contains(id))
            .map(|(id, p)| (id.clone(), p))
            .collect();
        assert_eq!(expected.len(), changed.len());
        let mut actual: Vec<_> = self.stage.drain_presentations().collect();
        actual.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        expected.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(actual, expected);
    }
}

#[test]
fn presentation_names_match_the_plugin_api() {
    use Presentation::{Compact, Expanded, Minimal};
    assert_eq!(
        [Compact, Minimal, Expanded].map(Presentation::as_str),
        ["compact", "minimal", "expanded"]
    );
}

#[test]
fn always_reports_once_and_content_updates_do_not_change_presentation() {
    let a = id("a");
    let mut h = Host::new(1280., [&a]);
    let mut s = snapshot(&a, 1);
    h.expect([None], &[]);
    h.upsert(s.clone());
    h.expect([COMPACT], &[&a]);
    h.upsert(s.clone());
    h.expect([COMPACT], &[]);
    s.views.compact_leading = Some(View::text("new content", TextStyle::Label));
    h.upsert(s);
    h.expect([COMPACT], &[]);
    h.settle();
    h.expect([COMPACT], &[]);
}

#[test]
fn clicking_segments_reports_expanded_even_when_a_slot_stays_in_the_anchor() {
    let [a, b] = ["first", "second"].map(id);
    let mut h = Host::new(1280., [&a, &b]);
    let mut s = snapshot(&a, 2);
    let shared = View::symbol("Clock").key("shared");
    s.views.compact_leading = Some(shared.clone());
    s.views.compact_trailing = Some(View::text("anchor", TextStyle::Label));
    s.views.expanded.center = Some(shared);
    h.upsert(s);
    h.upsert(snapshot(&b, 1));
    h.settle();
    h.expect([COMPACT, COMPACT], &[&a, &b]);

    h.click(h.segment_center(&a));
    h.expect([EXPANDED, COMPACT], &[&a]);
    h.settle();
    h.expect([EXPANDED, COMPACT], &[]);
    let owner = Owner::Activity(a.clone());
    let mut trailing = 0;
    h.stage.draw_commands(|cmd| {
        if cmd.blob == &DOCK
            && cmd.owner == &owner
            && cmd.path.slot == Slot::CompactTrailing
            && cmd.opacity > 0.
        {
            trailing += 1;
        }
    });
    assert_eq!(trailing, 1);
    h.click(h.segment_center(&b));
    h.expect([COMPACT, EXPANDED], &[&a, &b]);
    h.settle();
    h.click(h.segment_center(&b));
    h.expect([COMPACT, COMPACT], &[&b]);
    h.settle();
    h.expect([COMPACT, COMPACT], &[]);
}

#[test]
fn work_area_hover_and_overflow_wheel_report_each_segments_current_form() {
    let [high, mid, low] = ["high", "middle", "low"].map(id);
    let mut h = Host::new(1280., [&high, &mid, &low]);
    for (id, priority) in [(&high, 3), (&mid, 2), (&low, 1)] {
        h.upsert(snapshot(id, priority));
    }
    h.expect([COMPACT; 3], &[&high, &mid, &low]);
    h.input(Input::Viewport(viewport(400.)));
    h.expect([COMPACT, COMPACT, MINIMAL], &[&low]);
    h.settle();
    h.input(Input::Move(h.segment_center(&low)));
    h.expire_after(299);
    h.expect([COMPACT, COMPACT, MINIMAL], &[]);
    h.expire_after(1);
    h.expect([COMPACT, MINIMAL, COMPACT], &[&mid, &low]);
    h.settle();
    h.expect([COMPACT, MINIMAL, COMPACT], &[]);
    h.input(Input::Leave);
    h.expect([COMPACT, COMPACT, MINIMAL], &[&mid, &low]);

    h.input(Input::Viewport(viewport(232.)));
    h.expect([COMPACT, None, None], &[&mid, &low]);
    h.settle();
    let dots = h
        .stage
        .segments(&DOCK)
        .find(|s| s.kind == SegmentKind::Overflow(2))
        .expect("两个 Activity 折叠后显示三点")
        .rect
        .midpoint();
    h.input(Input::Wheel {
        point: dots,
        delta: -120,
    });
    h.expect([None, None, COMPACT], &[&high, &low]);
    h.settle();
    h.expect([None, None, COMPACT], &[]);
}

#[test]
fn dwelling_on_minimal_skips_the_compact_preview_when_hover_expansion_is_enabled() {
    let [high, mid, low] = ["high", "middle", "low"].map(id);
    let mut h = Host::new(400., [&high, &mid, &low]);
    for (id, priority) in [(&high, 3), (&mid, 2), (&low, 1)] {
        h.upsert(snapshot(id, priority));
    }
    h.input(Input::ExpandOnHover(true));
    h.settle();
    h.expect([COMPACT, COMPACT, MINIMAL], &[&high, &mid, &low]);
    h.input(Input::Move(h.segment_center(&low)));
    h.expire_after(299);
    h.expect([COMPACT, COMPACT, MINIMAL], &[]);
    h.expire_after(1);
    h.expect([COMPACT, COMPACT, EXPANDED], &[&low]);
}

#[test]
fn active_on_demand_does_not_take_the_temporary_seat_or_its_deadline() {
    let [a, b] = ["first", "second"].map(id);
    let mut h = Host::new(1280., [&a, &b]);
    h.input(residency(Residency::OnDemand));
    let mut first = snapshot(&a, 2);
    h.upsert(first.clone());
    h.upsert(snapshot(&b, 1));
    h.settle();
    h.click(viewport(1280.).dock());
    h.expect([COMPACT, None], &[&a]);
    h.input(Input::Leave);
    first.active = true;
    h.upsert(first.clone());
    h.expect([COMPACT, None], &[]);
    assert_eq!(h.stage.arbiter().next_deadline(), None);

    h.settle();
    h.input(Input::Wheel {
        point: h.segment_center(&a),
        delta: 120,
    });
    h.expect([COMPACT, COMPACT], &[&b]);
    h.input(Input::Leave);
    h.expire_after(1000);
    h.upsert(first.clone());
    h.expire_after(2000);
    h.expect([COMPACT, None], &[&b]);
    h.input(residency(Residency::Off));
    h.expect([None, None], &[&a]);
    h.input(residency(Residency::OnDemand));
    h.expect([COMPACT, None], &[&a]);
    first.active = false;
    h.upsert(first);
    h.expect([None, None], &[&a]);
    h.input(residency(Residency::Always));
    h.expect([COMPACT, COMPACT], &[&a, &b]);
}

#[test]
fn on_demand_stays_compact_while_detached_and_expires_after_return_to_the_dock() {
    let a = id("temporary");
    let mut h = Host::new(1280., [&a]);
    h.input(residency(Residency::OnDemand));
    h.upsert(snapshot(&a, 1));
    h.settle();
    h.expect([None], &[]);

    let dock = viewport(1280.).dock();
    h.input(Input::Wheel {
        point: dock,
        delta: 120,
    });
    h.expect([COMPACT], &[&a]);
    h.input(Input::Leave);
    h.expire_after(3000);
    h.expect([None], &[&a]);
    h.settle();
    h.click(dock);
    h.expect([COMPACT], &[&a]);
    h.settle();

    let drag = |h: &mut Host<1>, from, to| {
        h.input(Input::Down(from, Gesture::Left));
        h.input(Input::Move(to));
        assert!(h.stage.capturing());
        for _ in 0..160 {
            h.expect([COMPACT], &[]);
            h.tick();
        }
        h.input(Input::Up(to));
        h.expect([COMPACT], &[]);
        h.settle();
    };
    let parked = Point::new(dock.x, 400.);
    drag(&mut h, dock, parked);
    assert!(matches!(h.stage.anchor_for(&a), Some(Anchor::Detached(_))));
    h.input(Input::Leave);
    h.expire_after(3000);
    h.expect([COMPACT], &[]);
    drag(&mut h, parked, dock);
    assert_eq!(h.stage.anchor_for(&a), Some(Anchor::Dock));
    h.input(Input::Leave);
    h.expire_after(2999);
    h.expect([COMPACT], &[]);
    h.expire_after(1);
    h.expect([None], &[&a]);
}

#[test]
fn hidden_and_debounced_fullscreen_conceal_all_activities_even_with_a_prominent_alert() {
    let [high, low, parked] = ["high", "low", "parked"].map(id);
    let all = [&high, &low, &parked];
    let mut h = Host::new(232., all);
    let mut policy = PluginPolicy::default();
    policy.channels.insert(
        "urgent".into(),
        ChannelPolicy::Alert {
            level: InterruptionLevel::Prominent,
            enabled: true,
        },
    );
    policy.overrides.insert(
        "urgent".into(),
        ChannelOverride {
            break_fullscreen: Some(true),
            ..Default::default()
        },
    );
    h.input(Input::Configure("test".into(), policy));
    h.input(Input::Restore(DetachedGroup {
        members: vec![parked.clone()],
        placement: Placement::clamped(0.5, 0.6),
    }));
    for (id, priority) in [(&high, 3), (&low, 1), (&parked, 2)] {
        h.upsert(snapshot(id, priority));
    }
    h.settle();
    let anchor = h.stage.anchor_for(&parked).unwrap();
    assert!(matches!(anchor, Anchor::Detached(_)));
    let visible = [COMPACT, MINIMAL, COMPACT];
    h.expect(visible, &all);
    h.input(Input::Hidden(true));
    h.expect([None; 3], &all);
    h.input(Input::Hidden(false));
    h.expect(visible, &all);

    h.input(Input::Foreground(Foreground::Fullscreen));
    h.expire_after(149);
    h.expect(visible, &[]);
    h.input(Input::Foreground(Foreground::Normal));
    h.expire_after(150);
    h.expect(visible, &[]);
    h.input(Input::Foreground(Foreground::Fullscreen));
    h.expire_after(149);
    h.expect(visible, &[]);
    h.expire_after(1);
    h.expect([None; 3], &all);

    // 提醒与 Dock 上的高优先级活动同名，仍跟随同插件的脱离活动。
    let mut alert = AlertSnapshot::new(high.clone(), ActivityViews::default());
    alert.channel = "urgent".into();
    h.input(Input::Command(HostCommand::Alert(Box::new(alert))));
    let decision = h.stage.arbiter().decision();
    assert_eq!(decision.expanded(anchor), Some(&Owner::Alert(high.clone())));
    assert_eq!(decision.expanded(Anchor::Dock), None);
    h.expect([None; 3], &[]);
    h.settle();
    h.expect([None; 3], &[]);
    h.input(Input::Command(HostCommand::Dismiss(high.clone())));
    h.expect([None; 3], &[]);
    h.input(Input::Foreground(Foreground::Normal));
    h.expire_after(149);
    h.expect([None; 3], &[]);
    h.expire_after(1);
    h.expect(visible, &all);
}

#[test]
fn channel_off_and_end_report_none_only_after_a_visible_presentation() {
    let a = id("resident");
    let mut h = Host::new(1280., [&a]);
    h.input(residency(Residency::Off));
    h.upsert(snapshot(&a, 1));
    h.expect([None], &[]);
    h.input(residency(Residency::Always));
    h.expect([COMPACT], &[&a]);
    h.input(residency(Residency::Off));
    h.expect([None], &[&a]);
    h.upsert(snapshot(&a, 1));
    h.expect([None], &[]);
    h.input(residency(Residency::Always));
    h.expect([COMPACT], &[&a]);
    h.input(Input::Command(HostCommand::End(a.clone())));
    h.expect([None], &[&a]);
    h.input(Input::Command(HostCommand::End(a.clone())));
    h.expect([None], &[]);
}

#[test]
fn reload_preserves_a_republished_id_and_reports_only_unclaimed_expiry() {
    let [kept, expired] = ["kept", "expired"].map(id);
    let other = ActivityId::new("other", "expired");
    let all = [&kept, &expired, &other];
    let mut h = Host::new(1280., all);
    for id in all {
        h.upsert(snapshot(id, 1));
    }
    h.expect([COMPACT; 3], &all);
    h.input(Input::Reload("test".into()));
    h.expect([COMPACT; 3], &[]);
    h.expire_after(999);
    h.expect([COMPACT; 3], &[]);
    h.upsert(snapshot(&kept, 2));
    h.expect([COMPACT; 3], &[]);
    h.expire_after(1);
    h.expect([COMPACT, None, COMPACT], &[&expired]);
    h.expire_after(1000);
    h.expect([COMPACT, None, COMPACT], &[]);
}

#[test]
fn unload_discards_seen_and_pending_changes_only_for_the_unloaded_plugin() {
    let [seen, ended, pending] = ["same", "ended", "pending"].map(id);
    let other = ActivityId::new("test-extra", "same");
    let mut h = Host::new(1280., [&seen, &ended, &pending, &other]);
    h.upsert(snapshot(&seen, 1));
    h.upsert(snapshot(&ended, 1));
    h.expect([COMPACT, COMPACT, None, None], &[&seen, &ended]);
    h.upsert(snapshot(&pending, 1));
    h.input(Input::Command(HostCommand::End(ended.clone())));
    h.upsert(snapshot(&other, 1));
    h.input(Input::Unload("test".into()));
    h.expect([None, None, None, COMPACT], &[&other]);
    h.upsert(snapshot(&seen, 1));
    h.upsert(snapshot(&pending, 1));
    h.expect([COMPACT, None, COMPACT, COMPACT], &[&seen, &pending]);
}

#[test]
fn draining_coalesces_each_id_against_its_last_delivery_without_waking_idle_frames() {
    let [a, b] = ["a", "b"].map(id);
    let mut h = Host::new(1280., [&a, &b]);
    h.upsert(snapshot(&a, 1));
    h.upsert(snapshot(&b, 1));
    h.input(Input::Hidden(true));
    h.input(Input::Hidden(false));
    h.input(Input::Command(HostCommand::End(b.clone())));
    h.expect([COMPACT, None], &[&a]);

    h.upsert(snapshot(&b, 1));
    h.input(Input::Hidden(true));
    assert_eq!(h.stage.presentation(&a), None);
    assert_eq!(h.stage.presentation(&b), None);
    h.input(Input::Hidden(false));
    h.settle();
    assert_eq!(h.stage.next_deadline(), None);
    assert!(!h.tick());
    h.expect([COMPACT; 2], &[&b]);
    assert_eq!((0..100).filter(|_| h.tick()).count(), 0);
    h.expect([COMPACT; 2], &[]);

    h.input(Input::Hidden(true));
    drop(h.stage.drain_presentations());
    h.input(Input::Hidden(false));
    h.expect([COMPACT; 2], &[&a, &b]);
}
