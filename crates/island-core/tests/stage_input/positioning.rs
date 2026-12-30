use super::*;

fn context(h: &mut Host) -> (u64, island_core::stage::PositionTarget) {
    h.stage
        .drain_events()
        .find_map(|e| match e {
            StageEvent::PositionContext {
                revision, context, ..
            } => Some((revision, context[0])),
            _ => None,
        })
        .unwrap()
}

fn place(generation: u64, revision: u64, x: f32, y: f32) -> Input {
    Input::TemporaryPositions {
        generation,
        revision,
        points: vec![(0, Point::new(x, y))],
    }
}

#[test]
fn temporary_dock_is_local_bounded_and_does_not_feed_back_or_persist() {
    let mut h = Host::new(false);
    h.upsert(snapshot("main", 1));
    h.ticks(180);
    let home = h.blob(&DOCK).contour.rect();
    let original = h.stage.committed_dock_position();
    h.input(Input::PositionProvider(Some(("test".into(), 7))));
    let (version, ctx) = context(&mut h);
    assert!(ctx.movable);
    near(ctx.home.x, home.x - viewport().monitor.x);
    h.input(place(7, version, -1000., 144.));
    h.ticks(180);
    let moved = h.blob(&DOCK).contour.rect();
    near(moved.x, viewport().work.x + 8.);
    near(moved.y, 144.);
    assert_eq!(h.stage.committed_dock_position(), original);
    assert!(
        !h.stage
            .drain_events()
            .any(|e| matches!(e, StageEvent::PositionContext { .. } | StageEvent::Menu(_)))
    );
    h.input(Input::Move(moved.midpoint()));
    h.input(place(7, version, 500., 300.));
    assert!(!context(&mut h).1.movable);
    h.input(Input::Leave);
    let (new, _) = context(&mut h);
    h.input(place(7, version, 500., 300.));
    h.input(place(6, new, 500., 300.));
    h.input(place(7, new, f32::NAN, 300.));
    h.ticks(180);
    assert_eq!(h.blob(&DOCK).contour.rect(), moved);
    h.input(Input::PositionProvider(None));
    h.ticks(180);
    assert_eq!(h.blob(&DOCK).contour.rect(), home);
    assert_eq!(h.ticks(60), 0);
}

#[test]
fn vertical_avoidance_keeps_the_dock_centered_through_collapse() {
    for hz in [60, 144] {
        let mut h = Host::new(false);
        let mut main = snapshot("main", 7);
        main.views.compact_leading =
            Some(View::text("abcdefghijklmno", TextStyle::Label).key("mark"));
        main.views.expanded.center = Some(View::text("a", TextStyle::Title).key("mark"));
        h.upsert(main);
        h.upsert(snapshot("other", 1));
        h.ticks(180);
        h.input(Input::PositionProvider(Some(("test".into(), 7))));
        let (version, t) = context(&mut h);
        let y = t.home.y + 46.;
        h.input(place(7, version, t.home.x, y));
        h.ticks(180);
        let dock = |h: &Host| h.blob(&DOCK).contour.rect();
        let full = dock(&h);
        h.input(Input::OpenActivity(id("main"), false));
        h.ticks(180);
        assert!(!context(&mut h).1.movable);
        let narrow = dock(&h);
        assert!(narrow.width < full.width);
        h.input(Input::OutsideDown);
        let (version, t) = context(&mut h);
        assert!(t.movable);
        h.input(place(7, version, t.home.x, y));
        // 纯纵向避让不应锁住左端。100 ms 内应已明显舒展，不能在尾段才突然放宽。
        let step = Duration::from_secs_f64(1. / f64::from(hz));
        let mut peak = 0f32;
        let mut last = narrow;
        let mut frames = 0;
        for i in 1..=hz {
            advance_by(&mut h, step);
            let r = dock(&h);
            near(r.midpoint().x, full.midpoint().x);
            near(r.y, y);
            near(last.x - r.x, r.right() - last.right());
            peak = peak.max((r.x - last.x).abs());
            if i == hz / 10 {
                assert!(r.width > narrow.width + (full.width - narrow.width) * 0.4);
            }
            if !h.stage.is_settled() {
                frames = i;
            }
            last = r;
        }
        eprintln!("{hz} Hz: {} 帧，单边峰值 {peak:.2} DIP/帧", frames + 1);
        assert_eq!(dock(&h), full);
        assert_eq!(h.ticks(60), 0);
    }
}

#[test]
fn same_size_monitor_change_and_manual_move_revoke_old_coordinates() {
    let mut h = Host::new(true);
    h.upsert(snapshot("main", 1));
    h.input(Input::PositionProvider(Some(("test".into(), 1))));
    let (version, _) = context(&mut h);
    h.input(place(1, version, 100., 100.));
    h.stage.move_to_monitor(viewport(), h.now);
    h.input(place(1, version, 100., 200.));
    let (next, ctx) = context(&mut h);
    assert_ne!(next, version);
    h.ticks(180);
    near(h.blob(&DOCK).contour.rect().y, ctx.home.y);
    h.input(Input::DockPosition(island_core::DockPosition::BottomCenter));
    h.input(place(1, next, 100., 200.));
    h.ticks(180);
    assert!(h.blob(&DOCK).contour.rect().y > 900.);
}

#[test]
fn one_snapshot_moves_two_anchors_and_an_invalid_member_rejects_the_batch() {
    let mut h = Host::new(false);
    h.input(restore(id("parked"), Placement::clamped(0.75, 0.7)));
    h.upsert(snapshot("parked", 5));
    h.upsert(snapshot("main", 4));
    h.ticks(240);
    let anchor = h.anchor("parked");
    let home = h.center(anchor);
    let dock = h.center(Anchor::Dock);
    h.input(Input::PositionProvider(Some(("test".into(), 3))));
    let Some(StageEvent::PositionContext {
        revision,
        context: targets,
        ..
    }) = h.stage.drain_events().last()
    else {
        panic!()
    };
    assert_eq!(targets.len(), 2);
    assert!(targets.iter().all(|t| t.movable));
    let request = |revision, id| Input::TemporaryPositions {
        generation: 3,
        revision,
        points: vec![(0, Point::new(400., 200.)), (id, Point::new(500., 500.))],
    };
    h.input(request(revision, 99999));
    h.ticks(180);
    assert_eq!(h.center(Anchor::Dock), dock);
    h.input(Input::Move(home));
    let (version, _) = context(&mut h);
    h.input(place(3, version, targets[1].home.x, targets[1].home.y));
    h.ticks(180);
    assert_eq!(h.center(anchor), home);
    assert_eq!(h.center(Anchor::Dock), dock);
    h.input(Input::Leave);
    let (revision, _) = context(&mut h);
    h.input(request(revision, targets[1].id));
    h.ticks(180);
    near(h.blob(&DOCK).contour.rect().y, 200.);
    near(h.blob(&BlobId::Anchor(anchor)).contour.rect().y, 500.);
    assert!(!h.stage.drain_events().any(|e| matches!(
        e,
        StageEvent::Placements(_) | StageEvent::PositionContext { .. }
    )));
    h.input(Input::PositionProvider(None));
    h.ticks(180);
    assert_eq!(h.center(anchor), home);
    assert_eq!(h.center(Anchor::Dock), dock);
}

#[test]
fn dock_drag_does_not_stream_pointer_coordinates_to_the_provider() {
    let mut h = Host::new(false);
    h.upsert(snapshot("main", 1));
    h.ticks(180);
    h.input(Input::PositionProvider(Some(("test".into(), 1))));
    let (_, original) = context(&mut h);
    h.input(Input::Down(h.center(Anchor::Dock), Gesture::Right));
    h.input(Input::Move(Point::new(700., 400.)));
    let (_, held) = context(&mut h);
    assert!(held.dragging && !held.movable);
    assert_eq!(held.home, original.home);
    h.input(Input::Move(Point::new(810., 400.)));
    for event in h.stage.drain_events() {
        assert!(
            !matches!(event, StageEvent::PositionContext { .. }),
            "{held:?} -> {event:?}"
        );
    }
    h.input(Input::Up(Point::new(810., 400.)));
    let (_, dropped) = context(&mut h);
    assert_eq!(dropped.edge, None);
    near(dropped.home.midpoint().y, 400.);
}

#[test]
fn same_batch_idle_then_replacement_requests_a_new_revision() {
    let mut h = Host::new(false);
    h.upsert(snapshot("first", 1));
    h.ticks(180);
    h.input(Input::PositionProvider(Some(("test".into(), 3))));
    let (old, target) = context(&mut h);
    h.input(place(3, old, 300., 200.));
    h.ticks(180);
    h.input(Input::Command(HostCommand::End(id("first"))));
    h.upsert(snapshot("first", 1));
    h.input(place(3, old, 300., 200.));
    h.ticks(180);
    let (new, current) = context(&mut h);
    assert_eq!(target, current);
    assert_ne!(old, new);
    near(h.blob(&DOCK).contour.rect().y, current.home.y);
}

#[test]
fn restore_cannot_move_under_a_locked_neighbor() {
    let mut h = Host::new(false);
    h.input(restore(id("parked"), Placement::clamped(0.75, 0.7)));
    h.upsert(snapshot("parked", 5));
    h.upsert(snapshot("main", 4));
    h.ticks(240);
    let anchor = h.anchor("parked");
    let home = h.center(anchor);
    h.input(Input::PositionProvider(Some(("test".into(), 3))));
    let Some(StageEvent::PositionContext {
        revision,
        context: targets,
        ..
    }) = h.stage.drain_events().last()
    else {
        panic!()
    };
    let other = targets[1];
    h.input(Input::TemporaryPositions {
        generation: 3,
        revision,
        points: vec![
            (0, Point::new(other.home.x, other.home.y)),
            (other.id, Point::new(500., 500.)),
        ],
    });
    h.ticks(180);
    let moved = h.center(anchor);
    assert_ne!(home, moved);
    h.input(Input::Move(h.center(Anchor::Dock)));
    let (revision, dock) = context(&mut h);
    assert!(!dock.movable);
    h.input(Input::TemporaryPositions {
        generation: 3,
        revision,
        points: vec![],
    });
    h.ticks(180);
    assert_eq!(h.center(anchor), moved);
    h.input(Input::Leave);
    let (revision, _) = context(&mut h);
    h.input(Input::TemporaryPositions {
        generation: 3,
        revision,
        points: vec![],
    });
    h.ticks(180);
    assert_eq!(h.center(anchor), home);
}
