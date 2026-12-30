use super::*;
use island_core::{
    activity::{ChannelId, ExpandedSize, HOST_ALERT_CHANNEL},
    geometry::Polygon,
    prefs::window::Target,
    stage::{MenuAction, NavigationKey as Key},
    theme::Theme,
    view::{Button, ButtonHold, ViewKind},
};

fn open_at(h: &mut Host, p: Point) {
    h.input(Input::Down(p, Gesture::Right));
    h.input(Input::Up(p));
    assert!(h.stage.menu_open());
}

fn labels(h: &Host) -> Vec<&str> {
    h.stage
        .menu()
        .unwrap()
        .labels
        .iter()
        .map(AsRef::as_ref)
        .collect()
}

fn row(h: &Host, index: usize) -> Point {
    let menu = h.stage.menu().unwrap();
    let center = menu.bounds.midpoint();
    let r = menu.row_rect(index).midpoint();
    Point::new(
        center.x + (r.x - center.x) * menu.scale,
        center.y + (r.y - center.y) * menu.scale,
    )
}

fn click_row(h: &mut Host, index: usize) {
    let p = row(h, index);
    h.input(Input::Move(p));
    assert_eq!(h.stage.menu().unwrap().selected, Some(index));
    h.input(left_down(p));
    assert_eq!(h.stage.menu().unwrap().pressed, Some(index));
    h.input(Input::Up(p));
    assert!(h.stage.menu().is_none());
}

fn action(h: &mut Host, expected: MenuAction) {
    assert_eq!(
        h.stage.drain_events().collect::<Vec<_>>(),
        [StageEvent::Menu(expected)]
    );
}

pub(super) fn ring(h: &Host, rect: Rect, radius: f32) {
    let ring = h.stage.focus_ring().expect("focus ring");
    let r = ring.contour.rect();
    near(r.x, rect.x - 3.);
    near(r.y, rect.y - 3.);
    near(r.right(), rect.right() + 3.);
    near(r.bottom(), rect.bottom() + 3.);
    near(ring.contour.blob.radius, radius + 3.);
    near(ring.width, 2.);
}

#[test]
fn idle_menu_uses_the_live_rounded_input_contour_and_sleeps_after_entry() {
    for reduced in [false, true] {
        let mut h = Host::new(reduced);
        h.ticks(180);
        let p = h.center(Anchor::Dock);
        open_at(&mut h, p);
        assert!(!h.stage.navigating());
        assert!(h.stage.focus_ring().is_none());
        assert_eq!(
            labels(&h),
            [
                "打开插件与偏好",
                "重载全部插件",
                "自动隐藏停靠区",
                "暂停显示"
            ]
        );
        let menu = h.stage.menu().unwrap();
        assert_eq!(menu.bounds, Rect::new(p.x, p.y + 6., 168., 128.));
        assert_eq!((menu.radius, menu.padding, menu.row_height), (12., 4., 30.));
        assert_eq!(menu.row_rect(3), Rect::new(p.x + 4., p.y + 100., 160., 30.));
        near(menu.scale, if reduced { 1. } else { 0.94 });
        near(menu.opacity, 0.);
        let contour = menu.hit_contour();
        assert!(
            !h.stage
                .menu_contains(Point::new(contour.rect().x, contour.rect().y))
        );
        assert!(
            h.stage
                .menu_contains(Point::new(contour.center.x, contour.rect().y + 0.01))
        );
        assert!(h.stage.menu_contains(row(&h, 3)));
        assert!(h.tick());
        let entering = h.stage.menu().unwrap();
        assert!(entering.opacity > 0. && entering.opacity < 1.);
        if reduced {
            near(entering.scale, 1.);
        } else {
            assert!(entering.scale > 0.94 && entering.scale < 1.);
            let alpha = entering.opacity;
            h.input(Input::ReducedMotion(true));
            let reduced = h.stage.menu().unwrap();
            near(reduced.scale, 1.);
            near(reduced.opacity, alpha);
        }
        h.ticks(180);
        near(h.stage.menu().unwrap().opacity, 1.);
        assert!(h.stage.is_settled());
        assert_eq!(h.stage.next_deadline(), None);
        assert_eq!(h.ticks(144 * 600), 0);
        for (i, expected) in [
            MenuAction::Preferences(Target::Home),
            MenuAction::ReloadAll,
            MenuAction::AutoHideDock(true),
            MenuAction::HideIsland,
        ]
        .into_iter()
        .enumerate()
        {
            if i != 0 {
                open_at(&mut h, p);
            }
            click_row(&mut h, i);
            action(&mut h, expected);
        }
        h.input(Input::Leave);
        h.ticks(180);
        assert_eq!(h.ticks(144), 0);
        assert_eq!(h.stage.next_deadline(), None);
        h.input(Input::AutoHideDock(true));
        open_at(&mut h, p);
        h.input(Input::Leave);
        assert_eq!(h.stage.next_deadline(), None);
        assert_eq!(labels(&h)[2], "关闭自动隐藏");
        click_row(&mut h, 2);
        action(&mut h, MenuAction::AutoHideDock(false));
    }
}

#[test]
fn activity_rows_use_header_name_effective_channel_and_current_residency() {
    let mut h = Host::new(true);
    let mut policy = PluginPolicy {
        name: Some("足够长的插件名称用于验证菜单最大宽度限制".into()),
        ..PluginPolicy::default()
    };
    h.input(Input::Configure("test".into(), policy.clone()));
    let mut a = snapshot("player", 1);
    a.channel = "undeclared".into();
    h.upsert(a);
    h.ticks(180);
    assert!(matches!(
        h.stage.drain_events().next(),
        Some(StageEvent::UndeclaredChannel(_))
    ));
    let p = h.center(Anchor::Dock);
    let channel = ChannelId::new("test", "default");
    let expected_labels = [
        "配置「足够长的插件名称用于验证菜单最大宽度限制」…",
        "设为按需显示",
        "重载此插件",
        "打开插件与偏好",
        "暂停显示",
    ];
    for (index, expected) in [
        MenuAction::Preferences(Target::Settings("test".into())),
        MenuAction::SetResidency(channel.clone(), Residency::OnDemand),
        MenuAction::ReloadPlugin("test".into()),
        MenuAction::Preferences(Target::Home),
        MenuAction::HideIsland,
    ]
    .into_iter()
    .enumerate()
    {
        open_at(&mut h, p);
        assert_eq!(labels(&h), expected_labels);
        near(h.stage.menu().unwrap().bounds.width, 220.);
        click_row(&mut h, index);
        action(&mut h, expected);
    }
    open_at(&mut h, p);
    policy.name = None;
    policy.overrides.insert(
        "default".into(),
        ChannelOverride {
            resident: Some(Residency::OnDemand),
            ..ChannelOverride::default()
        },
    );
    h.input(Input::Configure("test".into(), policy));
    assert!(!h.stage.menu_open());
    h.ticks(180);
    h.click(h.center(Anchor::Dock));
    h.ticks(180);
    // 临时单元转为活跃时，菜单仍按用户实际选择的渠道策略操作。
    let mut player = snapshot("player", 1);
    player.active = true;
    h.upsert(player);
    open_at(&mut h, p);
    assert_eq!(&labels(&h)[..2], ["配置「test」…", "设为常驻"]);
    click_row(&mut h, 1);
    action(&mut h, MenuAction::SetResidency(channel, Residency::Always));
}

#[test]
fn peek_and_expanded_alerts_offer_their_own_channel_and_hold_banner_reading() {
    let mut h = Host::new(true);
    h.input(with_peek(PluginPolicy::default()));
    h.input(alert("incoming", "brief"));
    h.ticks(90);
    let dock = h.center(Anchor::Dock);
    open_at(&mut h, dock);
    assert_eq!(labels(&h)[1], "关闭此提醒渠道");
    click_row(&mut h, 1);
    action(
        &mut h,
        MenuAction::DisableAlerts(ChannelId::new("test", "brief")),
    );
    open_at(&mut h, dock);
    h.ticks(200);
    assert!(
        !h.stage.menu_open(),
        "expired peek left an actionable context"
    );
    assert!(matches!(
        h.stage.drain_events().next(),
        Some(StageEvent::AlertEnded(_, _, AlertEndReason::Timeout))
    ));
    h.input(alert("banner", "alert"));
    h.ticks(160);
    let expanded = h.blob(&BlobId::Expanded(Anchor::Dock)).contour.center;
    open_at(&mut h, expanded);
    assert_eq!(
        labels(&h),
        ["配置「test」…", "重载此插件", "打开插件与偏好", "暂停显示"]
    );
    h.input(Input::Leave);
    h.ticks(144 * 5);
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("banner")))
    );
    assert_eq!(h.stage.next_deadline(), None);
    h.input(Input::Key(Key::Down));
    h.input(Input::Key(Key::Enter));
    assert_eq!(h.stage.menu().unwrap().pressed, Some(0));
    assert!(!h.stage.navigating());
    h.input(Input::KeyUp(Key::Enter));
    action(
        &mut h,
        MenuAction::Preferences(Target::Settings("test".into())),
    );
    assert!(!h.stage.menu_open());
    assert!(h.stage.next_deadline().is_some());
}

#[test]
fn detached_menu_returns_all_saved_members_through_the_merge_flight_once() {
    let mut h = Host::new(false);
    let kept = DetachedGroup {
        members: vec![id("stay")],
        placement: Placement::clamped(0.15, 0.4),
    };
    h.input(Input::Restore(kept.clone()));
    h.input(Input::Restore(DetachedGroup {
        members: ["a", "absent", "b"].map(id).into(),
        placement: Placement::clamped(1., 1.),
    }));
    for name in ["a", "b", "stay"] {
        h.upsert(snapshot(name, 1));
    }
    h.ticks(240);
    let anchor = h.anchor("a");
    let Anchor::Detached(group) = anchor else {
        panic!("restored Placement")
    };
    let from = h.center(anchor);
    let capsule = h.blob(&BlobId::Anchor(anchor)).contour.rect();
    let right_edge = Point::new(capsule.right() - 1., from.y);
    open_at(&mut h, right_edge);
    let menu = h.stage.menu().unwrap();
    near(menu.bounds.right(), viewport().work.right());
    near(menu.bounds.bottom(), viewport().work.bottom());
    h.input(Input::Key(Key::Escape));
    h.click(h.segment_center("b"));
    h.ticks(180);
    let expanded = h.blob(&BlobId::Expanded(anchor)).contour.center;
    open_at(&mut h, expanded);
    assert_eq!(labels(&h)[1], "归位到 Dock");
    click_row(&mut h, 1);
    assert_eq!(
        h.stage.drain_events().collect::<Vec<_>>(),
        [StageEvent::Placements(vec![kept])]
    );
    assert_eq!(h.anchor("a"), Anchor::Dock);
    assert_eq!(h.anchor("b"), Anchor::Dock);
    assert!(!h.stage.arbiter().decision().any_expanded());
    h.tick();
    let flying = h.blob(&BlobId::Anchor(anchor));
    assert!(!flying.interactive);
    assert!(flying.contour.center.distance(viewport().dock()) < from.distance(viewport().dock()));
    h.input(Input::ReturnToDock(group));
    h.ticks(300);
    assert_eq!(h.detached().count(), 1);
    h.upsert(snapshot("absent", 1));
    assert_eq!(h.anchor("absent"), Anchor::Dock);
    assert!(h.stage.drain_events().next().is_none());
}

#[test]
fn menu_preserves_expansion_and_consumes_press_cancel_and_outside_click() {
    let mut h = Host::new(false);
    h.upsert(snapshot("reader", 3));
    h.ticks(180);
    h.click(h.center(Anchor::Dock));
    h.ticks(180);
    let expanded = h.blob(&BlobId::Expanded(Anchor::Dock)).contour.center;
    open_at(&mut h, expanded);
    let a = row(&h, 0);
    let b = row(&h, 1);
    h.input(left_down(a));
    h.input(Input::Move(b));
    assert_eq!(h.stage.menu().unwrap().pressed, None);
    h.input(Input::Up(b));
    h.input(left_down(b));
    h.input(Input::CaptureLost);
    h.input(Input::Up(b));
    assert!(h.stage.menu_open());
    assert!(h.stage.drain_events().next().is_none());
    h.input(Input::Wheel {
        point: b,
        delta: 120,
    });
    h.input(Input::Leave);
    h.ticks(144 * 4);
    assert_eq!(h.stage.collapse_deadline(), None);
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Activity(id("reader")))
    );
    let anchor = h.center(Anchor::Dock);
    h.click(anchor);
    assert!(!h.stage.menu_open());
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Activity(id("reader")))
    );
    open_at(&mut h, expanded);
    h.input(Input::OutsideDown);
    assert!(!h.stage.arbiter().decision().any_expanded());
    assert!(h.stage.menu().is_none());
    h.ticks(180);
    assert_eq!(h.stage.next_deadline(), None);
    assert_eq!(h.ticks(144), 0);
}

#[test]
fn right_click_uses_the_release_target_and_remembers_crossing_the_drag_threshold() {
    let mut h = Host::new(true);
    for (name, priority) in [("a", 2), ("b", 1)] {
        h.upsert(snapshot(name, priority));
    }
    h.ticks(180);
    let s = h.segment("a").rect;
    let y = s.midpoint().y;
    let gap = Point::new(s.right() + 1., y);
    let inside = Point::new(s.right() - 1., y);
    assert_eq!(h.stage.hit_test(gap).unwrap().owner, None);
    h.input(Input::Down(gap, Gesture::Right));
    h.input(Input::Up(inside));
    assert_eq!(labels(&h)[0], "配置「test」…");
    h.input(Input::Key(Key::Escape));
    h.input(Input::Down(inside, Gesture::Right));
    h.input(Input::Move(Point::new(inside.x, y + 4.)));
    h.input(Input::Up(inside));
    assert!(!h.stage.menu_open());
    h.input(Input::Down(inside, Gesture::Right));
    h.input(Input::CaptureLost);
    h.input(Input::Up(inside));
    assert!(!h.stage.menu_open());
    assert!(h.stage.drain_events().next().is_none());
}

#[test]
fn navigation_cannot_steal_a_right_drag_or_its_release() {
    for lose_capture in [false, true] {
        let mut h = Host::new(false);
        h.input(restore(id("parked"), Placement::clamped(0.25, 0.7)));
        h.upsert(snapshot("parked", 1));
        h.ticks(240);
        h.input(Input::BeginNavigation);
        let anchor = h.anchor("parked");
        let start = h.center(anchor);
        let end = Point::new(start.x + 100., start.y);
        h.input(Input::Down(start, Gesture::Right));
        h.input(Input::Key(Key::ContextMenu));
        assert!(!h.stage.menu_open());
        h.input(Input::Move(end));
        h.ticks(180);
        assert!(h.stage.capturing());
        for key in [Key::ContextMenu, Key::Preferences, Key::Enter] {
            h.input(Input::Key(key));
            assert!(h.stage.navigating() && !h.stage.menu_open());
            assert!(!h.stage.arbiter().decision().any_expanded());
        }
        h.input(if lose_capture {
            Input::CaptureLost
        } else {
            Input::Up(end)
        });
        h.input(Input::Move(start));
        h.ticks(180);
        assert!(!h.stage.capturing());
        near(h.center(anchor).x, end.x);
        assert_eq!(
            h.stage.drain_events().collect::<Vec<_>>(),
            [StageEvent::Placements(vec![DetachedGroup {
                members: vec![id("parked")],
                placement: viewport().placement(end),
            }])]
        );
    }
}

#[test]
fn keyboard_cycles_visible_segments_across_dock_and_detached_and_refocuses_after_removal() {
    for reduced in [false, true] {
        let mut h = Host::new(reduced);
        h.input(restore(id("parked"), Placement::clamped(0.25, 0.7)));
        for (name, priority) in [("first", 5), ("second", 3), ("parked", 1)] {
            h.upsert(snapshot(name, priority));
        }
        h.ticks(240);
        h.input(Input::BeginNavigation);
        assert!(h.stage.navigating());
        near(h.stage.focus_ring().unwrap().opacity, 0.);
        ring(&h, h.segment("first").rect, 13.);
        assert_eq!(h.stage.focus_ring().unwrap().outline_of, None);
        h.tick();
        let alpha = h.stage.focus_ring().unwrap().opacity;
        assert!(alpha > 0. && alpha < 1.);
        h.input(Input::Key(Key::BackTab));
        let parked = h.blob(&BlobId::Anchor(h.anchor("parked"))).contour;
        ring(&h, parked.rect(), parked.blob.radius);
        assert_eq!(
            h.stage.focus_ring().unwrap().outline_of,
            Some(BlobId::Anchor(h.anchor("parked")))
        );
        h.input(Input::Key(Key::Left));
        ring(&h, h.segment("second").rect, 13.);
        h.input(Input::Key(Key::Right));
        ring(&h, parked.rect(), parked.blob.radius);
        h.input(Input::Key(Key::Tab));
        ring(&h, h.segment("first").rect, 13.);
        h.input(Input::Command(HostCommand::End(id("first"))));
        h.ticks(180);
        let dock = h.blob(&BlobId::Anchor(Anchor::Dock)).contour;
        ring(&h, dock.rect(), dock.blob.radius);
        near(h.stage.focus_ring().unwrap().opacity, 1.);
        h.input(Input::Key(Key::Tab));
        h.input(Input::Key(Key::Space));
        assert_eq!(
            h.stage.arbiter().decision().expanded(h.anchor("parked")),
            Some(&Owner::Activity(id("parked")))
        );
        h.input(Input::Leave);
        h.ticks(240);
        assert_eq!(h.stage.collapse_deadline(), None);
        assert_eq!(h.stage.next_deadline(), None);
        h.input(Input::EndNavigation);
        assert!(h.stage.focus_ring().is_none() && !h.stage.arbiter().decision().any_expanded());
        h.ticks(240);
        assert_eq!(h.ticks(144 * 600), 0);
        assert_eq!(h.stage.next_deadline(), None);
    }
}

fn buttons(order: &[&str]) -> View {
    View::hstack(
        6.,
        order
            .iter()
            .map(|name| {
                let button = View::button(View::text(name, TextStyle::Label)).key(*name);
                if *name == "hidden" {
                    button.opacity(0.)
                } else {
                    button
                }
            })
            .collect(),
    )
}

fn button_rect(h: &Host, key: &str) -> (Rect, f32) {
    let id = NodeId::Stable(Identity::Key(key.into()));
    let mut r = None;
    h.stage.draw_commands(|c| {
        if c.interactive && c.node == &id && matches!(c.paint, Paint::Button(_)) {
            r = Some((c.rect, c.radius));
        }
    });
    r.expect("visible Button")
}

fn notch(left: f32, right: f32, depth: f32) -> Input {
    expanded_shape(notch_points(left, right, depth))
}

fn notch_points(left: f32, right: f32, depth: f32) -> Vec<Point> {
    let p = Point::new;
    vec![
        p(0., 0.),
        p(left, 0.),
        p(left, depth),
        p(right, depth),
        p(right, 0.),
        p(1., 0.),
        p(1., 1.),
        p(0., 1.),
    ]
}

fn expanded_shape(points: Vec<Point>) -> Input {
    Input::Theme(Some(
        Theme {
            expanded_shape: Some(Polygon::new(points).unwrap()),
            ..Default::default()
        }
        .into(),
    ))
}

fn notched_actions(reduced: bool, depth: f32, hold: bool) -> (Host, ActivitySnapshot) {
    let mut h = Host::new(reduced);
    h.input(notch(0.84, 0.88, depth));
    let mut a = snapshot("actions", 1);
    a.views.expanded.size = ExpandedSize::S;
    a.views.expanded.leading = Some(View::button(View::symbol("Play")).key("first"));
    a.views.expanded.trailing = Some(
        View::new(ViewKind::Button {
            child: Box::new(View::text("action", TextStyle::Label)),
            options: Button {
                accessible_name: Some("action".into()),
                hold: hold.then_some(ButtonHold {
                    long_press: true,
                    repeat_ms: None,
                }),
                ..Default::default()
            },
            generation: 1,
        })
        .key("action")
        .frame(Some(72.), Some(36.)),
    );
    h.upsert(a.clone());
    h.ticks(180);
    h.click(h.segment_center("actions"));
    h.ticks(180);
    h.input(Input::BeginNavigation);
    assert!(h.stage.focused_button().unwrap().accessible_name.is_none());
    h.input(Input::Key(Key::Tab));
    h.ticks(180);
    (h, a)
}

#[test]
fn notched_button_accepts_enter_space_and_pointer_on_the_same_action() {
    for reduced in [false, true] {
        for (depth, cut) in [(0.10, false), (0.68, true)] {
            let (mut h, _) = notched_actions(reduced, depth, false);
            let (rect, radius) = button_rect(&h, "action");
            let mid = rect.midpoint();
            let side = Point::new(mid.x - rect.width * 0.25, mid.y);
            let action = NodeId::Stable(Identity::Key("action".into()));
            assert_eq!(h.stage.hit_test(mid).is_none(), cut);
            assert_eq!(h.stage.hit_test(side).unwrap().button.unwrap().0, action);
            let click = |h: &mut Host| {
                let mut events = h.stage.drain_events();
                assert!(
                    matches!(events.next(), Some(StageEvent::Click { owner, node, path, .. })
                    if owner == Owner::Activity(id("actions")) && node == action
                        && path.slot == Slot::Trailing && path.generation == 1)
                );
                assert!(events.next().is_none());
            };
            for key in [Key::Enter, Key::Space] {
                // 补查热区不能把焦点环移到凹口旁的采样点。
                ring(&h, rect, radius);
                assert_eq!(
                    h.stage.focused_button().unwrap().accessible_name.as_deref(),
                    Some("action")
                );
                h.input(Input::Key(key));
                click(&mut h);
                h.input(Input::KeyUp(key));
                h.ticks(180);
                assert!(h.stage.drain_events().next().is_none());
            }
            h.input(Input::Move(side));
            h.click(side);
            click(&mut h);
        }
    }
}

#[test]
fn an_off_center_strip_can_receive_focus_and_activate() {
    for bounds in [false, true] {
        let (mut h, mut a) = notched_actions(false, 0.68, false);
        let ViewKind::Button { options, .. } =
            &mut a.views.expanded.trailing.as_mut().unwrap().kind
        else {
            unreachable!()
        };
        options.bounds = bounds;
        h.upsert(a);
        h.ticks(180);
        let (rect, radius) = button_rect(&h, "action");
        let card = h.blob(&CARD).contour.rect();
        let strip = |x: f32, width: f32, tip: f32| {
            let [l, r] = [-0.5, 0.5].map(|k| (x + width * k - card.x) / card.width);
            let p = Point::new;
            expanded_shape(vec![
                p(0., 0.),
                p(0.74, 0.),
                p(0.74, 0.85),
                p(l, 0.85),
                p(l, tip),
                p(r, tip),
                p(r, 0.85),
                p(0.98, 0.85),
                p(0.98, 0.),
                p(1., 0.),
                p(1., 1.),
                p(0., 1.),
            ])
        };
        // 竖带穿过像素中心，所有顶点都在控件外，最窄时只有一列能点。
        let side = Point::new(rect.x + rect.width * 0.25 + 0.5, rect.midpoint().y + 0.5);
        let action = NodeId::Stable(Identity::Key("action".into()));
        for width in [0.76, 2., 8., 20.] {
            h.input(Input::Key(Key::BackTab));
            h.input(strip(side.x, width, 0.2));
            assert!(h.stage.hit_test(rect.midpoint()).is_none());
            assert_eq!(h.stage.hit_test(side).unwrap().button.unwrap().0, action);
            h.input(Input::Key(Key::Tab));
            if bounds {
                let focus = h.stage.focus_ring().unwrap().contour;
                assert_eq!((focus.rect(), focus.blob.radius), (rect.outset(3.), 0.));
            } else {
                ring(&h, rect, radius);
            }
            for key in [Key::Enter, Key::Space] {
                h.input(Input::Key(key));
                h.input(Input::KeyUp(key));
                let mut events = h.stage.drain_events();
                assert!(
                    matches!(events.next(), Some(StageEvent::Click { node, .. }) if node == action)
                );
                assert!(events.next().is_none());
            }
        }
        // 同一小段只伸进左下角 1 DIP，整框能接住，圆角不能借外接矩形获焦。
        let corner = Point::new(rect.x + 0.5, rect.bottom() - 0.5);
        h.input(Input::Key(Key::BackTab));
        let tip = (rect.bottom() - 1. - card.y) / card.height;
        h.input(strip(corner.x, 0.76, tip));
        assert_eq!(h.stage.hit_test(corner).unwrap().button.is_some(), bounds);
        h.input(Input::Key(Key::Tab));
        assert_eq!(
            h.stage.focused_button().unwrap().accessible_name.as_deref(),
            bounds.then_some("action")
        );
    }
}

#[test]
fn a_notch_covering_the_whole_button_revokes_focus_and_the_pending_press() {
    for reduced in [false, true] {
        let (mut h, _) = notched_actions(reduced, 0.68, true);
        let (rect, _) = button_rect(&h, "action");
        h.input(Input::Key(Key::Space));
        assert_eq!(
            h.stage.next_deadline(),
            Some(h.now + Duration::from_millis(500))
        );
        h.input(notch(0.74, 0.98, 0.85));
        h.ticks(180);
        h.input(Input::KeyUp(Key::Space));
        assert!(h.stage.drain_events().next().is_none());
        assert_eq!(button_rect(&h, "action").0, rect);
        let (first, radius) = button_rect(&h, "first");
        ring(&h, first, radius);
        for key in [Key::Tab, Key::BackTab] {
            h.input(Input::Key(key));
            ring(&h, first, radius);
        }

        // 着色器回退后按钮重新可达，恢复凹口后松手不能沿用旧焦点放行。
        h.stage.set_theme_shader_active(false);
        h.input(Input::Key(Key::Tab));
        h.input(Input::Key(Key::Enter));
        assert!(h.stage.next_deadline().is_some());
        h.stage.set_theme_shader_active(true);
        assert!(h.stage.hit_test(rect.midpoint()).is_none());
        h.input(Input::KeyUp(Key::Enter));
        assert!(h.stage.drain_events().next().is_none());
    }
}

#[test]
fn shader_recovery_cancels_the_press_even_if_the_shader_fails_again() {
    for reduced in [false, true] {
        let (mut h, _) = notched_actions(reduced, 0.68, true);
        // 恢复后仍露出两侧时，保留当前焦点和按压。
        h.stage.set_theme_shader_active(false);
        h.input(Input::Key(Key::Space));
        h.stage.set_theme_shader_active(true);
        h.input(Input::KeyUp(Key::Space));
        assert!(matches!(
            h.stage.drain_events().next(),
            Some(StageEvent::Click { path, .. }) if path.slot == Slot::Trailing
        ));

        h.input(notch(0.74, 0.98, 0.85));
        let (first, radius) = button_rect(&h, "first");
        // 再次回退后分别立即松手、等过长按期限再松手，均不能复活旧按压。
        for frames in [0, 90] {
            h.stage.set_theme_shader_active(false);
            h.input(Input::Key(Key::Tab));
            h.input(Input::Key(Key::Space));
            assert_eq!(
                h.stage.next_deadline(),
                Some(h.now + Duration::from_millis(500))
            );
            h.stage.set_theme_shader_active(true);
            ring(&h, first, radius);
            assert_eq!(h.stage.next_deadline(), None);
            h.stage.set_theme_shader_active(false);
            ring(&h, first, radius);
            h.ticks(frames);
            h.input(Input::KeyUp(Key::Space));
            h.ticks(90);
            assert!(h.stage.drain_events().next().is_none());
        }
    }
}

#[test]
fn shader_recovery_keeps_a_press_only_if_the_pointer_still_hits_the_button() {
    for reduced in [false, true] {
        for (hold, long) in [(false, false), (true, false), (true, true)] {
            let (mut h, _) = notched_actions(reduced, 0.68, hold);
            h.input(Input::CancelInteraction);
            assert!(!h.stage.navigating());
            let rect = button_rect(&h, "action").0;
            let card = h.blob(&CARD).contour.rect();
            let mid = rect.midpoint();
            let edge = Point::new(rect.x + 0.5, mid.y);
            // 全裁切，或只留左侧一列：按钮仍可聚焦也不能替落在凹口里的指针续按。
            let strip = (rect.x + 0.76 - card.x) / card.width;
            for (left, p, keep) in [(0.74, mid, false), (strip, mid, false), (strip, edge, true)] {
                h.input(notch(left, 0.98, 0.85));
                h.stage.set_theme_shader_active(false);
                h.input(Input::Move(p));
                h.ticks(180);
                let target = h.stage.hit_test(p).unwrap().button.unwrap();
                let deadline = h.now + Duration::from_millis(500);
                h.input(left_down(p));
                // 144 Hz 下约 479 ms，按压动效已静止，长按尚未到期。
                h.ticks(if long { 69 } else { 3 });
                assert!(!long || h.stage.is_settled());
                assert!(h.stage.theme_motion(CARD).pressed);
                assert_eq!(h.stage.next_deadline(), hold.then_some(deadline));

                h.stage.set_theme_shader_active(true);
                assert!(h.stage.hit_test(mid).is_none());
                assert_eq!(h.stage.hit_test(edge).is_some(), left == strip);
                assert_eq!(h.stage.theme_motion(CARD).pressed, keep);
                assert_eq!(h.stage.next_deadline(), (hold && keep).then_some(deadline));
                // 普通按压失去点击资格后仍可起拖；长按移出即释放捕获。
                assert_eq!(h.stage.pointer_captured(), !hold || keep);
                if long {
                    h.tick();
                }
                h.stage.set_theme_shader_active(false);
                assert_eq!(h.stage.hit_test(p).unwrap().button.unwrap(), target);
                assert_eq!(h.stage.theme_motion(CARD).pressed, keep);
                if long {
                    h.ticks(20);
                }
                h.input(Input::Up(p));
                assert!(!h.stage.pointer_captured());
                let mut events = h.stage.drain_events();
                if keep {
                    let action = match events.next().unwrap() {
                        StageEvent::Click { node, path, .. } if !long => (node, path),
                        StageEvent::ButtonHold { node, path, .. } if long => (node, path),
                        other => panic!("{other:?}"),
                    };
                    assert_eq!(action, target);
                }
                assert!(events.next().is_none());
            }
        }
    }
}

#[test]
fn the_visible_sides_of_a_notched_button_still_respect_a_blocking_overlay() {
    for loading in [false, true] {
        let (mut h, mut a) = notched_actions(false, 0.68, true);
        let (rect, _) = button_rect(&h, "action");
        let action = a.views.expanded.trailing.take().unwrap();
        let mut cover = action.clone().key("cover");
        let ViewKind::Button { options, .. } = &mut cover.kind else {
            unreachable!()
        };
        options.loading = loading;
        options.disabled = !loading;
        a.views.expanded.trailing = Some(View::zstack(Align::Center, vec![action, cover]));
        h.input(Input::Key(Key::Space));
        h.upsert(a);
        // 覆盖层淡入首帧就接管两侧热区，中心仍被凹口裁掉。
        let mid = rect.midpoint();
        assert!(h.stage.hit_test(mid).is_none());
        for x in [rect.x + 1., rect.right() - 1.] {
            assert!(h.stage.hit_test(Point::new(x, mid.y)).unwrap().blocked);
        }
        h.input(Input::KeyUp(Key::Space));
        assert!(h.stage.focused_button().unwrap().accessible_name.is_none());
        h.input(Input::Key(Key::Tab));
        assert!(h.stage.focused_button().unwrap().accessible_name.is_none());
        assert!(h.stage.drain_events().next().is_none());
    }
}

#[test]
fn a_notched_button_cannot_transfer_a_press_to_a_new_generation() {
    let (mut h, mut a) = notched_actions(false, 0.68, true);
    h.input(Input::Key(Key::Enter));
    assert_eq!(
        h.stage.next_deadline(),
        Some(h.now + Duration::from_millis(500))
    );
    let ViewKind::Button { generation, .. } = &mut a.views.expanded.trailing.as_mut().unwrap().kind
    else {
        unreachable!()
    };
    *generation += 1;
    h.upsert(a);
    h.input(Input::KeyUp(Key::Enter));
    h.ticks(180);
    assert!(h.stage.drain_events().next().is_none());
    h.input(Input::Key(Key::Enter));
    h.input(Input::KeyUp(Key::Enter));
    assert!(matches!(
        h.stage.drain_events().next(),
        Some(StageEvent::Click { path, .. }) if path.generation == 2
    ));
    // 重载宽限期内仍绘制旧快照，不能用新的按键重新发起旧动作。
    h.input(Input::Reload("test".into()));
    h.input(Input::Key(Key::Space));
    h.input(Input::KeyUp(Key::Space));
    assert!(h.stage.drain_events().next().is_none());
}

#[test]
fn expanded_navigation_uses_layout_order_and_latest_button_path_through_updates() {
    let mut h = Host::new(false);
    let mut a = snapshot("reader", 1);
    a.views.expanded.center = Some(buttons(&["hidden", "play", "next"]));
    h.upsert(a.clone());
    h.ticks(180);
    h.input(Input::BeginNavigation);
    h.input(Input::Key(Key::Enter));
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Activity(id("reader")))
    );
    assert!(h.stage.focus_ring().is_some());
    h.ticks(180);
    let (r, radius) = button_rect(&h, "play");
    ring(&h, r, radius);
    assert_eq!(h.stage.focus_ring().unwrap().outline_of, None);
    h.input(Input::Key(Key::Left));
    let (r, radius) = button_rect(&h, "next");
    ring(&h, r, radius);
    h.input(Input::Key(Key::Right));
    h.input(Input::Key(Key::Tab));
    ring(&h, r, radius);
    a.views.expanded.center = Some(buttons(&["next", "play", "hidden"]));
    h.upsert(a);
    h.input(Input::Key(Key::Space));
    let events = h.stage.drain_events().collect::<Vec<_>>();
    let StageEvent::Click { serial, .. } = events[0] else {
        panic!("missing click")
    };
    assert_eq!(
        events,
        [StageEvent::Click {
            serial,
            owner: Owner::Activity(id("reader")),
            toggle: None,
            node: NodeId::Stable(Identity::Key("next".into())),
            path: ViewPath {
                generation: 0,
                slot: Slot::Center,
                children: [0].into()
            },
        }]
    );
    h.input(Input::Key(Key::ContextMenu));
    assert!(h.stage.menu_open());
    assert_eq!(h.stage.menu().unwrap().selected, Some(0));
    h.input(Input::Key(Key::Up));
    assert_eq!(h.stage.menu().unwrap().selected, Some(4));
    h.input(Input::Key(Key::Down));
    assert_eq!(h.stage.menu().unwrap().selected, Some(0));
    h.input(Input::Key(Key::Enter));
    assert_eq!(h.stage.menu().unwrap().pressed, Some(0));
    h.input(Input::Key(Key::Escape));
    h.input(Input::KeyUp(Key::Enter));
    assert!(!h.stage.menu_open() && !h.stage.navigating());
    assert!(h.stage.focus_ring().is_none());
    assert!(!h.stage.arbiter().decision().any_expanded());
    assert!(h.stage.drain_events().next().is_none());
    h.input(Input::BeginNavigation);
    h.input(Input::Key(Key::ContextMenu));
    h.input(Input::Key(Key::Preferences));
    action(
        &mut h,
        MenuAction::Preferences(Target::Channel(ChannelId::new("test", "default"))),
    );
    assert!(!h.stage.navigating());
}

#[test]
fn an_existing_expansion_starts_at_its_first_button_and_idle_activation_reveals_on_demand() {
    let mut h = Host::new(true);
    let mut policy = PluginPolicy::default();
    policy.channels.insert(
        "manual".into(),
        ChannelPolicy::Activity {
            resident: Residency::OnDemand,
        },
    );
    h.input(Input::Configure("test".into(), policy));
    let mut a = snapshot("manual", 1);
    a.channel = "manual".into();
    a.views.expanded.center = Some(buttons(&["previous", "next"]));
    h.upsert(a);
    h.ticks(180);
    h.input(Input::BeginNavigation);
    let idle = h.blob(&BlobId::Anchor(Anchor::Dock)).contour;
    ring(&h, idle.rect(), idle.blob.radius);
    assert_eq!(
        h.stage.focus_ring().unwrap().outline_of,
        Some(BlobId::Anchor(Anchor::Dock))
    );
    h.input(Input::Key(Key::Space));
    assert_eq!(
        h.stage.arbiter().decision().dock,
        [Owner::Activity(id("manual"))]
    );
    h.ticks(180);
    assert!(!h.stage.arbiter().decision().any_expanded());
    h.input(Input::Key(Key::Escape));
    h.click(h.center(Anchor::Dock));
    h.ticks(180);
    h.input(Input::BeginNavigation);
    let (r, radius) = button_rect(&h, "previous");
    ring(&h, r, radius);
    h.input(Input::Key(Key::ContextMenu));
    h.input(Input::OutsideDown);
    assert!(!h.stage.navigating() && !h.stage.menu_open());
    assert!(!h.stage.arbiter().decision().any_expanded());
    h.input(Input::Command(HostCommand::End(id("manual"))));
    h.input(Input::Hidden(true));
    h.input(Input::BeginNavigation);
    assert!(!h.stage.navigating() && h.stage.focus_ring().is_none());
}

#[test]
fn returning_a_saved_group_during_a_tear_finishes_both_blobs_without_reparking_on_capture_loss() {
    let mut h = Host::new(false);
    h.input(Input::Restore(DetachedGroup {
        members: ["one", "two"].map(id).into(),
        placement: Placement::clamped(0.25, 0.5),
    }));
    for name in ["one", "two"] {
        h.upsert(snapshot(name, 1));
    }
    h.ticks(240);
    let Anchor::Detached(group) = h.anchor("one") else {
        panic!("saved group")
    };
    let s = h.segment_center("one");
    h.input(left_down(s));
    h.input(Input::Move(Point::new(s.x, s.y + 80.)));
    assert!(h.stage.capturing());
    assert_ne!(h.anchor("one"), h.anchor("two"));
    h.input(Input::ReturnToDock(group));
    assert!(!h.stage.capturing());
    h.input(Input::CaptureLost);
    h.ticks(240);
    assert_eq!(h.detached().count(), 0);
    assert_eq!(
        h.stage.arbiter().decision().dock,
        ["one", "two"].map(|s| Owner::Activity(id(s)))
    );
    assert_eq!(
        h.stage.drain_events().collect::<Vec<_>>(),
        [StageEvent::Placements(vec![])]
    );
}

#[test]
fn buttonless_absorbed_anchor_keeps_its_focus_and_hidden_discards_both_overlays() {
    let mut h = Host::new(false);
    let mut a = snapshot("migrating", 1);
    a.views.compact_leading = Some(View::text("name", TextStyle::Label).key("name"));
    a.views.expanded.center = Some(View::text("name", TextStyle::Title).key("name"));
    h.upsert(a);
    h.ticks(180);
    h.input(Input::BeginNavigation);
    h.input(Input::Key(Key::Enter));
    h.ticks(180);
    let expanded = h.blob(&BlobId::Expanded(Anchor::Dock)).contour;
    ring(&h, expanded.rect(), expanded.blob.radius);
    assert_eq!(
        h.stage.focus_ring().unwrap().outline_of,
        Some(BlobId::Expanded(Anchor::Dock))
    );
    near(
        h.stage.focus_ring().unwrap().contour.blob.exponent,
        expanded.blob.exponent,
    );
    h.input(Input::Key(Key::ContextMenu));
    assert_eq!(labels(&h)[0], "配置「test」…");
    h.input(Input::Key(Key::Space));
    h.input(Input::Hidden(true));
    assert!(!h.stage.menu_open() && !h.stage.navigating());
    h.input(Input::KeyUp(Key::Space));
    h.ticks(240);
    assert!(
        !h.stage
            .drain_events()
            .any(|e| matches!(e, StageEvent::Menu(_)))
    );
    assert_eq!(h.stage.next_deadline(), None);
    assert_eq!(h.ticks(144), 0);
}

// 输入测试只推进舞台；首显回执还需模拟桌面已成功提交这些帧。
fn present(h: &mut Host, frames: usize) {
    for _ in 0..frames {
        if h.tick() {
            h.stage.record_presented_alerts();
        }
    }
}

#[test]
fn host_diagnostic_banner_anchor_and_button_offer_only_host_preferences() {
    let mut h = Host::new(true);
    let diagnostic = ActivityId::new(HOST_ALERT_CHANNEL, "watchdog");
    let mut banner = AlertSnapshot::new(diagnostic.clone(), ActivityViews::default());
    banner.channel = HOST_ALERT_CHANNEL.into();
    banner.views.expanded.center = Some(buttons(&["inspect"]));
    h.input(Input::Command(HostCommand::Alert(Box::new(banner))));
    present(&mut h, 180);
    assert!(
        h.stage
            .drain_events()
            .eq([StageEvent::HostAlertShown(diagnostic.id.clone())])
    );
    let (button, _) = button_rect(&h, "inspect");
    for point in [h.center(Anchor::Dock), button.midpoint()] {
        open_at(&mut h, point);
        assert_eq!(labels(&h), ["打开插件与偏好", "重载全部插件", "暂停显示"]);
        let deadline = h.stage.next_deadline();
        assert!(h.stage.can_navigate());
        assert!(h.stage.menu_open() && !h.stage.navigating());
        assert_eq!(
            h.stage.arbiter().decision().expanded(Anchor::Dock),
            Some(&Owner::Alert(diagnostic.clone()))
        );
        assert_eq!(h.stage.next_deadline(), deadline);
        assert!(h.stage.drain_events().next().is_none());
        h.input(Input::Key(Key::Escape));
    }
    h.input(Input::BeginNavigation);
    assert!(!h.stage.can_navigate());
    h.input(Input::Key(Key::Preferences));
    let actions: Vec<_> = h
        .stage
        .drain_events()
        .filter_map(|e| match e {
            StageEvent::Menu(action) => Some(action),
            _ => None,
        })
        .collect();
    assert_eq!(actions, [MenuAction::Preferences(Target::Home)]);

    // The reserved Channel name on an actual plugin resolves to its implicit
    // Alert Channel, which remains a valid plugin preferences target.
    h.input(alert("plugin-alert", HOST_ALERT_CHANNEL));
    h.ticks(100);
    h.input(Input::BeginNavigation);
    h.input(Input::Key(Key::ContextMenu));
    assert_eq!(labels(&h)[0], "配置「test」…");
}

#[test]
fn keyboard_menu_sampling_tracks_pointer_baseline_without_selecting_or_releasing_a_row() {
    let mut h = Host::new(false);
    h.ticks(180);
    h.input(Input::BeginNavigation);
    h.input(Input::Key(Key::ContextMenu));
    let second = row(&h, 1);
    h.stage.sample_pointer(Some(second), h.now);
    assert_eq!(h.stage.menu().unwrap().selected, Some(0));
    h.input(Input::Key(Key::Space));
    h.stage.sample_pointer(None, h.now);
    h.stage.sample_pointer(Some(second), h.now);
    h.input(Input::Move(second));
    assert_eq!(h.stage.menu().unwrap().pressed, Some(0));
    assert_eq!(h.stage.menu().unwrap().selected, Some(0));
    let third = row(&h, 2);
    h.input(Input::Wheel {
        point: third,
        delta: 120,
    });
    assert_eq!(h.stage.menu().unwrap().selected, Some(0));
    h.input(Input::Move(second));
    assert_eq!(h.stage.menu().unwrap().selected, Some(1));
    assert_eq!(h.stage.menu().unwrap().pressed, None);
    h.input(Input::KeyUp(Key::Space));
    assert!(h.stage.menu_open() && h.stage.drain_events().next().is_none());
}

#[test]
fn navigation_preflight_requires_a_visible_target_and_an_available_pointer() {
    let mut h = Host::new(true);
    h.ticks(180);
    assert!(h.stage.can_navigate());
    h.input(Input::AutoHideDock(true));
    h.ticks(900);
    assert!(h.stage.can_navigate());
    h.input(Input::BeginNavigation);
    assert!(h.stage.navigating());
    h.input(Input::EndNavigation);
    h.upsert(snapshot("held", 1));
    h.ticks(180);
    let p = h.center(Anchor::Dock);
    assert!(h.stage.can_navigate());
    h.input(left_down(p));
    assert!(!h.stage.can_navigate());
    h.input(Input::Move(Point::new(p.x, p.y + 12.)));
    assert!(h.stage.capturing());
    assert!(!h.stage.can_navigate());
    h.input(Input::CaptureLost);
    h.input(Input::Hidden(true));
    assert!(!h.stage.can_navigate());
}

#[test]
fn side_peek_alert_faces_inward_and_dismisses_on_click() {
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
}

fn text_alert(owner: ActivityId, channel: &str) -> Input {
    let mut a = AlertSnapshot::new(owner, ActivityViews::default());
    a.channel = channel.into();
    a.views.compact_leading = Some(View::text("专注　结束", TextStyle::Title));
    a.views.expanded.size = ExpandedSize::S;
    a.views.expanded.center = Some(View::text("专注已结束　　请起身活动", TextStyle::Title));
    Input::Command(HostCommand::Alert(Box::new(a)))
}

#[test]
fn alert_receipt_survives_a_notch_on_the_first_ready_frame() {
    use StageEvent::{AlertEnded, AlertLoopEnded, AlertShown};
    use island_core::prefs::ChannelMeta;

    for reduced in [false, true] {
        for side in [false, true] {
            let mut h = Host::new(reduced);
            let mut policy = PluginPolicy::default();
            policy.channel_meta.insert(
                "alert".into(),
                ChannelMeta {
                    loop_sound: true,
                    ..Default::default()
                },
            );
            h.input(with_peek(policy));
            let (channel, level) = if side {
                h.input(Input::DockPosition(island_core::DockPosition::LeftCenter));
                h.input(Input::Theme(Some(
                    Theme {
                        shape: Polygon::new(notch_points(0.275, 0.315, 0.94)),
                        ..Default::default()
                    }
                    .into(),
                )));
                ("brief", InterruptionLevel::Peek)
            } else {
                h.input(notch(0.42, 0.47, 0.94));
                ("alert", InterruptionLevel::Banner)
            };
            h.ticks(180);
            h.input(text_alert(id("timer"), channel));
            let mut ready = false;
            for _ in 0..120 {
                if !h.tick() {
                    continue;
                }
                h.stage.draw_commands(|c| {
                    if matches!(c.owner, Owner::Alert(_)) && (c.interactive || c.blocks_input) {
                        assert!(h.blob(&CARD).sdf(c.rect.midpoint()) > 0.);
                        ready = true;
                    }
                });
                assert!(h.stage.drain_events().next().is_none());
                h.stage.record_presented_alerts();
                if ready {
                    break;
                }
            }
            assert!(ready);
            let owner = (!side).then(|| id("timer"));
            let shown = AlertShown(ChannelId::new("test", channel), level, owner.clone());
            assert!(h.stage.drain_events().eq([shown]));
            h.input(Input::Theme(None));
            present(&mut h, 450);
            let mut events = h.stage.drain_events();
            if let Some(owner) = owner {
                assert_eq!(events.next(), Some(AlertLoopEnded(owner)));
            }
            assert!(events.eq([AlertEnded(id("timer"), 0, AlertEndReason::Timeout)]));
        }
    }
}

#[test]
fn host_alert_receipt_waits_for_a_strip_crossing_nonblank_text() {
    let mut h = Host::new(false);
    let owner = ActivityId::new(HOST_ALERT_CHANNEL, "update");
    let p = Point::new;
    let strip = |l, r| expanded_shape(vec![p(l, 0.), p(r, 0.), p(r, 1.), p(l, 1.)]);
    h.input(notch(0.01, 0.99, 0.94));
    h.input(text_alert(owner.clone(), HOST_ALERT_CHANNEL));
    present(&mut h, 120);
    assert!(h.stage.drain_events().next().is_none());
    // 中心已露出，但竖带仍完全落在两个全角空格内。
    h.input(strip(0.445, 0.461));
    present(&mut h, 60);
    assert!(h.stage.drain_events().next().is_none());
    // 窄带从左段文字中间穿过，中心、四角和两端均在带外。
    h.input(strip(0.35, 0.355));
    present(&mut h, 60);
    let shown = StageEvent::HostAlertShown(owner.id);
    assert!(h.stage.drain_events().eq([shown]));
}

#[test]
fn alert_receipt_follows_first_visible_content_instead_of_publication() {
    use StageEvent::{AlertLoopEnded, AlertShown};
    use island_core::prefs::ChannelMeta;

    let mut h = Host::new(false);
    let mut policy = PluginPolicy::default();
    for name in ["alert", "urgent"] {
        policy.channel_meta.insert(
            name.into(),
            ChannelMeta {
                loop_sound: true,
                ..Default::default()
            },
        );
    }
    policy.channels.insert(
        "urgent".into(),
        ChannelPolicy::Alert {
            level: InterruptionLevel::Prominent,
            enabled: true,
        },
    );
    h.input(with_peek(policy));
    let sounds = |h: &mut Host| {
        h.stage
            .drain_events()
            .filter(|e| matches!(e, AlertShown(..) | AlertLoopEnded(_)))
            .collect::<Vec<_>>()
    };
    let banner = |name| {
        AlertShown(
            ChannelId::new("test", "alert"),
            InterruptionLevel::Banner,
            Some(id(name)),
        )
    };
    h.input(alert("peek", "brief"));
    present(&mut h, 60);
    assert_eq!(
        sounds(&mut h),
        [AlertShown(
            ChannelId::new("test", "brief"),
            InterruptionLevel::Peek,
            None
        )]
    );
    h.input(alert("first", "alert"));
    h.input(alert("queued", "alert"));
    h.ticks(20);
    assert!(sounds(&mut h).is_empty());
    present(&mut h, 70);
    assert_eq!(sounds(&mut h), [banner("first")]);
    h.input(alert("first", "alert"));
    assert!(sounds(&mut h).is_empty());
    h.input(alert("urgent", "urgent"));
    assert_eq!(sounds(&mut h), [AlertLoopEnded(id("first"))]);
    present(&mut h, 90);
    assert_eq!(
        sounds(&mut h),
        [AlertShown(
            ChannelId::new("test", "urgent"),
            InterruptionLevel::Prominent,
            Some(id("urgent"))
        )]
    );
    h.input(Input::Command(HostCommand::Dismiss(id("urgent"))));
    present(&mut h, 90);
    assert_eq!(sounds(&mut h), [AlertLoopEnded(id("urgent"))]);
    present(&mut h, 360);
    assert_eq!(sounds(&mut h), [banner("queued")]);
    present(&mut h, 360);
    assert_eq!(sounds(&mut h), [AlertLoopEnded(id("queued"))]);
}

#[test]
fn host_receives_one_receipt_only_after_visible_ink() {
    let mut h = Host::new(false);
    let mut a = AlertSnapshot::new(
        ActivityId::new(HOST_ALERT_CHANNEL, "reused"),
        snapshot("sample", 0).views,
    );
    a.channel = HOST_ALERT_CHANNEL.into();
    a.duration = Some(Duration::from_millis(750));
    a.views.expanded.center = Some(View::text("更新", TextStyle::Title));
    h.input(Input::Hidden(true));
    h.input(Input::Command(HostCommand::Alert(Box::new(a.clone()))));
    present(&mut h, 60);
    h.input(Input::Hidden(false));
    h.input(Input::Command(HostCommand::Alert(Box::new(a))));
    assert!(
        !h.stage
            .drain_events()
            .any(|e| matches!(e, StageEvent::HostAlertShown(_)))
    );
    present(&mut h, 100);
    let mut receipts = h.stage.drain_events().filter_map(|e| match e {
        StageEvent::HostAlertShown(id) => Some(id),
        _ => None,
    });
    assert_eq!(receipts.next().as_deref(), Some("reused"));
    assert!(receipts.next().is_none());
}

#[test]
fn control_commits_keep_the_alert_live() {
    use island_core::view::{SegmentedOption, ViewKind};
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
        let mut a = AlertSnapshot::new(
            ActivityId::new("test", "reused"),
            snapshot("sample", 0).views,
        );
        a.duration = Some(Duration::from_millis(750));
        a.views.expanded.center = Some(View::text("interactive", TextStyle::Title));
        a.views.expanded.bottom = Some(control.key("adjust"));
        h.input(Input::Command(HostCommand::Alert(Box::new(a.clone()))));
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
    }
}
