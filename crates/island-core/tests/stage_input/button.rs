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
    assert!(h.stage.focused_control().is_none());
    h.input(Input::Key(Key::Enter));
    assert!(h.stage.drain_events().next().is_none());
    h.ticks(80);
    h.input(Input::Key(Key::Tab));
    h.input(Input::Key(Key::Enter));
    assert!(h.stage.drain_events().next().is_none());
    h.input(Input::Key(Key::Tab));
    assert!(h.stage.focused_button().is_some());
    assert!(matches!(
        h.stage.focused_control(),
        Some((_, Paint::Button(_)))
    ));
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

#[test]
fn accessible_focus_skips_passive_alerts_and_unreachable_controls() {
    let mut h = Host::new(false);
    h.input(with_peek(PluginPolicy::default()));
    h.input(alert("status", "brief"));
    h.ticks(90);
    h.input(Input::BeginNavigation);
    assert!(h.stage.navigating() && h.stage.focused_control().is_none());

    for reduced in [false, true] {
        let pages = View::pager(vec![
            View::slider(0.5, None).key("track"),
            View::toggle(true, None).key("switch"),
        ]);
        let mut h = open(reduced, pages.clone());
        assert!(h.stage.focused_control().is_none());
        h.input(Input::BeginNavigation);
        let center = h.stage.focus_ring().unwrap().contour.center;
        h.input(left_down(center));
        assert!(h.stage.capturing() && h.stage.focused_control().is_none());
        h.input(Input::CaptureLost);
        h.input(Input::Key(Key::Right));
        for _ in 0..90 {
            assert!(
                matches!(h.stage.focused_control(), Some((_, Paint::Slider(p))) if p.value == 0.51)
            );
            h.tick();
        }
        h.input(Input::Key(Key::PageDown));
        assert!(h.stage.focused_control().is_none());
        h.ticks(180);
        assert!(matches!(h.stage.focused_control(), Some((_, Paint::Toggle(t))) if t.value));
        h.input(Input::Reload("test".into()));
        assert!(h.stage.focused_control().is_none());
        h.upsert(panel(pages));
        h.ticks(180);
        assert!(h.stage.focused_control().is_some());
        h.input(Input::Key(Key::ContextMenu));
        assert!(h.stage.menu_open() && h.stage.focused_control().is_none());
        h.input(Input::EndNavigation);
        assert!(h.stage.focused_control().is_none());
    }
}

#[test]
fn bounds_follows_the_declared_button_even_when_the_theme_has_square_corners() {
    use island_core::theme::Theme;
    use std::sync::Arc;

    let row = |swap: bool, plain| {
        let tile = |name, bounds| {
            action(
                name,
                Button {
                    bounds,
                    plain,
                    selected: true,
                    ..Default::default()
                },
            )
            .frame(Some(120.), Some(120.))
        };
        let mut a = panel(View::hstack(
            10.,
            vec![tile("图层", !swap), tile("拍速", swap)],
        ));
        a.views.expanded.height = Some(248.);
        a
    };
    let normal = Color::rgb(0x112233);
    let special = Color::rgb(0x445566);
    let mut h = Host::new(false);
    for radius in [999., 0.] {
        let mut theme = Theme::default();
        let style = &mut Arc::make_mut(&mut theme.controls).button;
        style.radius = Some(radius);
        style.normal.selected_foreground = Some(normal);
        let mut bounds = style.normal.clone();
        bounds.selected_foreground = Some(special);
        style.bounds = Some(Box::new(bounds));
        h.input(Input::Theme(Some(theme.into())));
        for (swap, plain) in [(false, true), (true, true), (true, false), (false, false)] {
            h.upsert(row(swap, plain));
            h.input(Input::OpenActivity(id("music"), false));
            h.ticks(180);
            let mut buttons = Vec::new();
            h.stage.draw_commands(|c| {
                if c.path.slot != Slot::Bottom {
                    return;
                }
                let bounds = (c.path.children[0] == 1) == swap;
                match c.paint {
                    Paint::Button(b) => {
                        assert_eq!((b.bounds, b.plain), (bounds, plain));
                        assert_eq!((c.rect.width, c.rect.height), (120., 120.));
                        let square = bounds || radius == 0.;
                        assert_eq!(c.radius, if square { 0. } else { 60. });
                        for x in [c.rect.x + 1., c.rect.right() - 1.] {
                            for y in [c.rect.y + 1., c.rect.bottom() - 1.] {
                                let hit = h.stage.hit_test(Point::new(x, y)).unwrap();
                                assert_eq!(
                                    hit.button.as_ref().map(|b| &b.0),
                                    square.then_some(c.node)
                                );
                            }
                        }
                        buttons.push(c.rect);
                    }
                    Paint::Text(run) => {
                        assert_eq!(run.text.color, Some(if bounds { special } else { normal }));
                    }
                    _ => unreachable!(),
                }
            });
            assert_eq!(buttons.len(), 2);
            let gap = Point::new(buttons[0].right() + 5., buttons[0].midpoint().y);
            assert!(h.stage.hit_test(gap).unwrap().button.is_none());
            h.click(gap);
            assert!(h.stage.drain_events().next().is_none());
            h.input(Input::BeginNavigation);
            if swap {
                h.input(Input::Key(Key::Tab));
            }
            let focus = h.stage.focus_ring().unwrap();
            assert_eq!(focus.contour.rect(), buttons[usize::from(swap)].outset(3.));
            assert!(h.stage.focused_button().unwrap().bounds);
            assert!(h.stage.drain_events().next().is_none());
            h.input(Input::EndNavigation);
        }
    }
}

#[test]
fn bounds_takes_effect_before_the_old_radius_settles_and_keeps_hold_semantics() {
    let tile = |bounds| {
        action(
            "图层",
            Button {
                bounds,
                plain: true,
                selected: true,
                accessible_name: Some("选择图层".into()),
                hold: Some(ButtonHold {
                    long_press: true,
                    repeat_ms: None,
                }),
                ..Default::default()
            },
        )
        .frame(Some(106.), Some(38.))
    };
    let mut h = open(false, tile(false));
    let c = center(&h);
    let corner = Point::new(c.x + 52., c.y + 18.);
    assert!(h.stage.hit_test(corner).unwrap().button.is_none());
    h.upsert(panel(tile(true)));
    let (node, path) = h.stage.hit_test(corner).unwrap().button.unwrap();
    h.tick();
    assert!(h.stage.is_settled(), "整框不应为旧圆角继续出帧");
    h.input(left_down(corner));
    h.ticks(12);
    h.stage.draw_commands(|cmd| {
        if matches!(cmd.paint, Paint::Button(_)) {
            assert_eq!(cmd.radius, 0.);
            assert!(cmd.button_feedback > 1. && cmd.rect.right() < corner.x);
        }
    });
    h.input(Input::Up(corner));
    let one_click = |h: &mut Host| {
        let mut events = h.stage.drain_events();
        assert!(matches!(
            events.next(),
            Some(StageEvent::Click { node: n, path: p, .. }) if n == node && p == path
        ));
        assert!(events.next().is_none());
    };
    one_click(&mut h);
    h.input(Input::BeginNavigation);
    let b = h.stage.focused_button().unwrap();
    assert_eq!(b.accessible_name.as_deref(), Some("选择图层"));
    assert!(b.selected && b.hold.unwrap().long_press);
    for key in [Key::Enter, Key::Space] {
        h.input(Input::Key(key));
        h.input(Input::KeyUp(key));
        one_click(&mut h);
    }
    h.input(left_down(corner));
    h.input(Input::Move(Point::new(corner.x + 3., corner.y)));
    assert!(!h.stage.pointer_captured());
    assert!(expire(&mut h, 501).is_empty());
    h.input(left_down(corner));
    assert!(matches!(
        expire(&mut h, 500).as_slice(),
        [StageEvent::ButtonHold { .. }]
    ));
    h.input(Input::Up(corner));
    assert!(expire(&mut h, 500).is_empty());
}

#[test]
fn inert_bounds_block_the_corners_and_leave_focus_to_the_next_action() {
    for loading in [false, true] {
        let tile = |name, inert| {
            action(
                name,
                Button {
                    bounds: true,
                    plain: true,
                    disabled: inert && !loading,
                    loading: inert && loading,
                    ..Default::default()
                },
            )
            .frame(Some(90.), Some(38.))
        };
        let covered = View::zstack(Align::Center, vec![tile("下层", false), tile("等待", true)]);
        let mut h = open(true, View::hstack(10., vec![covered, tile("详情", false)]));
        let mut corner = None;
        h.stage.draw_commands(|c| {
            if c.blocks_input {
                corner = Some(Point::new(c.rect.x + 1., c.rect.y + 1.));
            }
        });
        let p = corner.unwrap();
        assert!(h.stage.hit_test(p).unwrap().blocked);
        h.click(p);
        h.input(Input::BeginNavigation);
        assert_eq!(
            h.stage.focused_button().unwrap().accessible_name.as_deref(),
            Some("详情")
        );
        assert!(h.stage.drain_events().next().is_none());
    }
}

#[test]
fn plain_button_preserves_key_feedback_and_focus_on_a_local_surface() {
    use island_core::theme::{
        Theme,
        palette::{Pair, Palette, Role, Scheme, SurfaceId, Usage},
    };
    use std::sync::Arc;

    let mut card = View::vstack(
        0.,
        vec![action(
            "打开",
            Button {
                plain: true,
                accent: Some(Color::semantic(Role::Accent)),
                ..Default::default()
            },
        )],
    )
    .key("card");
    card.common.surface = SurfaceId::Destructive;
    let mut h = open(false, card.clone());
    let pair = Pair {
        fill: Color::rgb(0x901123),
        on_fill: Color::rgb(0xffeeee),
    };
    let mut theme = Theme {
        palette: Some(Arc::new(Palette {
            dark: Some(Scheme {
                destructive: Some(pair),
                ..Default::default()
            }),
            ..Default::default()
        })),
        ..Default::default()
    };
    Arc::make_mut(&mut theme.controls).button.normal.foreground = Some(Color::rgb(0x121212));
    h.input(Input::Theme(Some(Arc::new(theme))));
    h.ticks(180);
    let p = center(&h);
    let (node, path) = h.stage.hit_test(p).unwrap().button.unwrap();
    assert_eq!(node, NodeId::Stable(Identity::Key("打开".into())));
    assert_eq!((path.generation, path.children.as_ref()), (1, &[0][..]));
    h.input(left_down(p));
    h.ticks(20);
    let mut layers = 0;
    h.stage.draw_commands(|c| {
        if c.path.slot != Slot::Bottom {
            return;
        }
        layers += 1;
        assert_eq!(c.accent.surface, SurfaceId::Destructive);
        let theme = h.stage.theme().map(Arc::as_ref);
        match c.paint {
            Paint::Surface(color) => {
                assert!(!c.interactive && !c.blocks_input);
                assert_eq!(color.resolve(theme, Usage::Fill), pair.fill);
            }
            Paint::Button(b) => assert!(b.plain && c.interactive && c.button_feedback > 1.),
            Paint::Text(t) => assert_eq!(
                t.text.color.unwrap().resolve(theme, Usage::Text),
                pair.on_fill
            ),
            _ => unreachable!(),
        }
    });
    assert_eq!(layers, 3);
    // 换色与松手在同一帧抵达，不能等新按钮重新淡入。
    card.common.tint = Some(Color::semantic(Role::Positive));
    h.upsert(panel(card));
    assert_eq!(
        h.stage.hit_test(p).unwrap().button.as_ref().unwrap().0,
        node
    );
    h.input(Input::Up(p));
    h.input(Input::BeginNavigation);
    h.ticks(180);
    let ring = h.stage.focus_ring().unwrap();
    assert_eq!((ring.contour.center, ring.color), (p, pair.on_fill));
    assert!(h.stage.focused_button().unwrap().plain);
    h.input(Input::Key(Key::Enter));
    let clicks = h.stage.drain_events().collect::<Vec<_>>();
    assert_eq!(clicks.len(), 2);
    for event in clicks {
        assert!(
            matches!(event, StageEvent::Click { node: n, path: p, .. } if n == node && p == path)
        );
    }
}

#[test]
fn vertical_plain_button_falls_back_when_its_template_has_no_ink() {
    use island_core::{DockPosition, theme::palette::Role, view::DecodedImage};

    let mut h = Host::new(true);
    h.input(Input::DockPosition(DockPosition::LeftCenter));
    let mut icon = View::image(
        DecodedImage {
            natural: (1, 1),
            width: 1,
            height: 1,
            source_hash: 3,
            opaque: true,
            bgra: Box::new([0, 0, 0, 255]),
        }
        .into(),
        None,
        None,
    );
    icon.common.template = Some(Color::semantic(Role::Accent));
    let mut button = View::button(icon);
    let ViewKind::Button { options, .. } = &mut button.kind else {
        unreachable!()
    };
    options.plain = true;
    for (tint, kind) in [
        (Color::rgba(0), SegmentKind::Minimal),
        (Color::TEXT_PRIMARY, SegmentKind::Compact),
    ] {
        let mut row = View::hstack(0., vec![button.clone()]);
        row.common.tint = Some(tint);
        let mut a = snapshot("image", 1);
        a.views.compact_vertical = Some(row);
        h.upsert(a);
        h.ticks(180);
        assert_eq!(h.segment("image").kind, kind);
    }
}

#[test]
fn button_defaults_respect_explicit_colors_nearer_controls_and_disabled_ancestors() {
    use island_core::{
        theme::{
            Theme,
            palette::{Role, SurfaceId},
        },
        view::SegmentedOption,
    };
    use std::sync::Arc;
    let normal = Color::rgb(0x101010);
    let selected = Color::rgb(0x102030);
    let disabled = Color::rgb(0x405060);
    let segmented = Color::rgb(0x123abc);
    let mut theme = Theme::default();
    let controls = Arc::make_mut(&mut theme.controls);
    controls.button.normal.foreground = Some(normal);
    controls.button.normal.selected_foreground = Some(selected);
    controls.button.normal.disabled_foreground = Some(disabled);
    controls.segmented.selected_foreground = Some(segmented);
    let explicit = Color::semantic(Role::Warning);
    let mut badge = View::hstack(0., vec![View::text("3", TextStyle::Caption)]);
    badge.common.surface = SurfaceId::Positive;
    let choice = View::new(ViewKind::Segmented {
        value: "a".into(),
        options: ["a", "b"]
            .map(|s| SegmentedOption {
                key: s.into(),
                label: s.into(),
                disabled: false,
            })
            .into(),
        color: None,
        generation: 3,
    })
    .key("value");
    let mut parent = View::button(View::hstack(
        2.,
        vec![
            View::text("A", TextStyle::Label),
            View::symbol_with("Bell", None, Some(explicit)),
            View::text_with("B", TextStyle::Metric, Some(explicit), None),
            badge,
            View::button(View::symbol("Add")),
            choice,
        ],
    ));
    let mut h = Host::new(true);
    h.input(Input::Theme(Some(Arc::new(theme))));
    for (plain, muted) in [(false, false), (true, false), (true, true)] {
        let ViewKind::Button { options, .. } = &mut parent.kind else {
            unreachable!()
        };
        options.plain = plain;
        options.selected = true;
        options.disabled = muted;
        h.upsert(panel(parent.clone()));
        h.input(Input::OpenActivity(id("music"), false));
        h.ticks(180);
        let mut inks = Vec::new();
        let mut buttons = 0;
        h.stage.draw_commands(|c| {
            if c.path.slot != Slot::Bottom {
                return;
            }
            match c.paint {
                Paint::Text(run) => inks.push(run.text.color.unwrap()),
                Paint::Symbol(symbol) => inks.push(symbol.color.unwrap()),
                Paint::Button(b) => {
                    buttons += 1;
                    assert_eq!(b.disabled, muted);
                    assert_eq!(c.interactive, !muted);
                }
                Paint::Surface(_) => {}
                _ => unreachable!(),
            }
        });
        assert_eq!(buttons, 2);
        let surface = SurfaceId::Positive;
        let mut expected = [
            selected,
            explicit,
            explicit,
            Color::on_surface(surface),
            normal,
            segmented,
        ];
        if muted {
            expected.fill(disabled);
            expected[3].surface = surface;
        }
        assert_eq!(inks, expected);
    }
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
        assert!(h.stage.focused_control().is_none());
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
    assert_eq!(
        h.stage.focused_control().map(|(_, paint)| paint),
        h.stage.focused_button().cloned().map(Paint::Button)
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
    let check = |bounds, input| {
        let first = Button { bounds, ..repeat() };
        let mut h = open(
            false,
            View::pager(vec![action("+", first), action("-", repeat())]),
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
    };
    for input in 0..3 {
        check(false, input);
        check(true, input);
    }
}
