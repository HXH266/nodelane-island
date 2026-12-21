use super::*;

fn sky() -> View {
    View::canvas(
        8.,
        8.,
        [island_core::view::CanvasOp::Rect {
            rect: Rect::new(0., 0., 8., 8.),
            corner: 0.,
            color: island_core::view::Color::rgb(0x58cef8).into(),
        }],
    )
    .key("sky")
}

#[test]
fn capsule_background_fills_the_whole_visible_body_and_scrolls_only_while_shown() {
    let phase = |h: &Host| -> f32 {
        let mut found = None;
        h.stage.draw_commands(|c| {
            if c.path.slot == Slot::CapsuleBackground {
                assert_eq!(c.rect, h.blob(&DOCK).contour.rect());
                assert!(!c.interactive && !c.blocks_input && !c.migrating);
                assert!(h.stage.has_background(&DOCK));
                assert!(found.replace(c.phase).is_none());
            }
        });
        found.expect("capsule background")
    };
    let mut h = Host::new(false);
    let mut a = snapshot("sky", 1);
    a.views.background = Some(progress::scrolling(false, 1200).key("sky"));
    h.upsert(a.clone());
    h.ticks(180);
    assert!(h.stage.has_background(&DOCK));
    let first = phase(&h);
    assert_eq!(h.ticks(3), 3);
    let moved = phase(&h);
    assert_ne!(moved, first);
    assert!((moved - first).rem_euclid(1.) > 0.);

    h.input(Input::Hidden(true));
    h.ticks(180);
    assert_eq!(h.ticks(144), 0);
    h.input(Input::Hidden(false));
    h.ticks(180);
    h.input(Input::ReducedMotion(true));
    h.ticks(180);
    let frozen = phase(&h);
    assert_eq!(h.ticks(144), 0);
    assert_eq!(phase(&h), frozen);
    h.input(Input::ReducedMotion(false));
    for _ in 0..10 {
        h.tick();
    }
    assert_eq!(h.ticks(144), 144);

    a.views.background = None;
    h.upsert(a);
    h.ticks(180);
    assert!(!h.stage.has_background(&DOCK));
    assert_eq!(h.ticks(144), 0);
    assert_eq!(h.stage.next_deadline(), None);
}

#[test]
fn a_single_unit_anchor_still_absorbs_when_only_its_background_remains() {
    let mut h = Host::new(false);
    let mut a = snapshot("sky", 1);
    a.views.compact_leading = Some(View::text("x", TextStyle::Label).key("value"));
    a.views.expanded.center = Some(View::text("x", TextStyle::Title).key("value"));
    a.views.background = Some(sky());
    h.upsert(a.clone());
    h.ticks(180);
    assert!(h.stage.has_background(&DOCK));
    h.click(h.center(Anchor::Dock));
    h.ticks(180);
    assert_eq!(h.stage.frame().blobs.len(), 1);
    assert!(!h.stage.has_background(&CARD));
    h.input(Input::OutsideDown);
    h.ticks(180);
    assert!(h.stage.has_background(&DOCK));
    let mut phase = None;
    h.stage.draw_commands(|c| {
        if c.path.slot == Slot::CapsuleBackground {
            assert!(phase.replace(c.rect).is_none());
        }
    });
    assert_eq!(phase, Some(h.blob(&DOCK).contour.rect()));
}

#[test]
fn a_multi_unit_capsule_uses_the_first_providing_unit_for_the_whole_body() {
    let mut h = Host::new(false);
    let mut a = snapshot("a", 2);
    a.views.background = Some(sky());
    let mut b = snapshot("b", 1);
    b.views.background = Some(
        View::canvas(
            8.,
            8.,
            [island_core::view::CanvasOp::Rect {
                rect: Rect::new(0., 0., 8., 8.),
                corner: 0.,
                color: island_core::view::Color::rgb(0xff453a).into(),
            }],
        )
        .key("other"),
    );
    h.upsert(a);
    h.upsert(b);
    h.ticks(180);
    let first = h
        .stage
        .segments(&DOCK)
        .next()
        .expect("first segment")
        .owner
        .clone();
    let mut drawn = Vec::new();
    h.stage.draw_commands(|c| {
        if c.path.slot == Slot::CapsuleBackground {
            drawn.push((c.owner.clone(), c.rect));
        }
    });
    assert_eq!(drawn.len(), 1);
    assert_eq!(drawn[0].0, first);
    assert_eq!(drawn[0].1, h.blob(&DOCK).contour.rect());
}
