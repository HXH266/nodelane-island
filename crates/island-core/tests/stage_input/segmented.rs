use super::*;
use island_core::{
    stage::NavigationKey,
    view::{SegmentedOption, ViewKind},
};

fn modes(value: &str, generation: u64) -> ActivitySnapshot {
    let mut a = snapshot("mode", 1);
    a.views.expanded.bottom = Some(
        View::new(ViewKind::Segmented {
            value: value.into(),
            options: ["all", "locked", "work", "rest"]
                .map(|key| SegmentedOption {
                    key: key.into(),
                    label: key.into(),
                    disabled: key == "locked",
                })
                .into(),
            color: None,
            generation,
        })
        .key("mode"),
    );
    a
}

fn open(reduced: bool) -> (Host, [Rect; 4]) {
    let mut h = Host::new(reduced);
    h.upsert(modes("all", 7));
    h.ticks(180);
    h.click(h.center(Anchor::Dock));
    h.ticks(180);
    let mut cells = Vec::new();
    h.stage.draw_commands(|c| {
        if matches!(c.paint, Paint::Choice(_)) {
            cells.push(c.rect);
        }
    });
    (h, cells.try_into().unwrap())
}

fn position(h: &Host) -> f32 {
    let mut position = None;
    h.stage.draw_commands(|c| {
        if matches!(c.paint, Paint::Segmented(..)) {
            assert!(
                position.replace(c.progress.unwrap()).is_none(),
                "只能有一块强调底"
            );
        }
    });
    position.unwrap()
}

fn assert_choice(h: &mut Host, key: &str) {
    let mut events = h.stage.drain_events();
    let Some(StageEvent::Click { node, path, .. }) = events.next() else {
        panic!("expected choice")
    };
    assert_eq!(
        node,
        NodeId::Stable(Identity::Choice("mode".into(), key.into()))
    );
    assert_eq!(path.generation, 7);
    assert_eq!(events.next(), None);
}

#[test]
fn only_new_enabled_values_request_changes_and_the_snapshot_owns_selection() {
    for reduced in [false, true] {
        let (mut h, cells) = open(reduced);
        for (i, rect) in cells.iter().enumerate() {
            near(rect.width, (340. - 6.) / 4.);
            near(rect.height, 32.);
            near(rect.x, cells[0].x + i as f32 * rect.width);
        }
        let [first, locked, work, rest] = cells.map(Rect::midpoint);
        h.click(first);
        assert!(h.stage.hit_test(locked).unwrap().blocked);
        h.click(locked);
        h.input(left_down(rest));
        h.input(Input::Up(work));
        h.input(left_down(rest));
        h.input(Input::CaptureLost);
        h.input(Input::Up(rest));
        h.input(left_down(work));
        h.ticks(90);
        h.stage.draw_commands(|c| {
            if matches!(c.paint, Paint::Choice(o) if o.label.as_ref() == "work") {
                near(c.scale, if reduced { 1. } else { 0.94 });
            }
        });
        h.input(Input::Up(work));
        assert_choice(&mut h, "work");
        h.ticks(90);
        assert_eq!(position(&h), 0.);
        h.input(Input::BeginNavigation);
        h.input(Input::Key(NavigationKey::Right));
        assert_eq!(h.stage.focus_ring().unwrap().contour.center, work);
        h.input(Input::Key(NavigationKey::Space));
        assert_choice(&mut h, "work");
        h.upsert(modes("work", 7));
        h.input(Input::Key(NavigationKey::Enter));
        h.input(Input::Key(NavigationKey::Tab));
        assert_eq!(h.stage.focus_ring().unwrap().contour.center, rest);
        h.input(Input::Key(NavigationKey::Enter));
        assert_choice(&mut h, "rest");
        h.input(left_down(rest));
        h.upsert(modes("work", 8));
        h.input(Input::Up(rest));
        assert_eq!(h.stage.drain_events().next(), None);
    }
}

#[test]
fn holding_an_option_near_its_edge_only_cancels_when_the_pointer_leaves() {
    for reduced in [false, true] {
        let (mut h, cells) = open(reduced);
        let work = cells[2];
        let edge = Point::new(work.x + 1., work.midpoint().y + 0.5);
        let hit = h.stage.hit_test(edge).unwrap();
        assert!(hit.button.is_some());
        for hold in [8, 12, 18] {
            h.input(left_down(edge));
            h.ticks(hold);
            assert_eq!(h.stage.hit_test(edge).as_ref(), Some(&hit));
            h.input(Input::Up(edge));
            assert_choice(&mut h, "work");
            h.ticks(120);
        }
        // 越过原边缘再回来仍应取消，不能用起拖阈值代替命中复核。
        h.input(left_down(edge));
        h.ticks(18);
        h.input(Input::Move(Point::new(work.x - 1., edge.y)));
        h.input(Input::Up(edge));
        assert_eq!(h.stage.drain_events().next(), None);
    }
}

#[test]
fn choosing_a_value_does_not_dismiss_the_alert() {
    let mut h = Host::new(false);
    let banner = AlertSnapshot::new(id("banner"), modes("all", 7).views);
    h.input(Input::Command(HostCommand::Alert(Box::new(banner))));
    h.ticks(120);
    h.input(Input::BeginNavigation);
    h.input(Input::Key(NavigationKey::Right));
    h.input(Input::Key(NavigationKey::Enter));
    assert_choice(&mut h, "work");
    assert_eq!(
        h.stage.arbiter().decision().expanded(Anchor::Dock),
        Some(&Owner::Alert(id("banner")))
    );
}

#[test]
fn shared_selection_keeps_velocity_on_reversal_snaps_when_reduced_and_sleeps() {
    let (mut h, _) = open(false);
    h.upsert(modes("rest", 7));
    h.ticks(6);
    let moving = position(&h);
    assert!(moving > 0. && moving < 1.);
    h.upsert(modes("all", 7));
    assert_eq!(position(&h), moving);
    h.tick();
    assert!(position(&h) > moving, "反向后首帧应保留向右的速度");
    h.ticks(120);
    assert_eq!(position(&h), 0.);
    assert_eq!(h.ticks(144), 0);
    assert_eq!(h.stage.next_deadline(), None);
    h.upsert(modes("rest", 7));
    h.ticks(6);
    h.input(Input::ReducedMotion(true));
    assert_eq!(position(&h), 1.);
    h.upsert(modes("work", 7));
    near(position(&h), 2. / 3.);
    h.ticks(120);
    assert_eq!(h.ticks(144), 0);
    assert_eq!(h.stage.next_deadline(), None);
}
