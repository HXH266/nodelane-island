use super::*;

fn restored_pair(parked: Point, moving: Point) -> Host {
    let mut h = Host::new(false);
    for (name, point) in [("parked", parked), ("moving", moving)] {
        h.input(Input::Restore(group(&[name], point)));
        h.upsert(snapshot(name, 1));
    }
    h.ticks(240);
    h
}

fn lines(h: &Host) -> String {
    let collect = |text: &mut String, c: island_core::DrawCommand<'_>| {
        if let Paint::Text(run) = c.paint {
            assert_eq!(c.opacity, 1.);
            text.push_str(&run.text.content);
        }
    };
    let (mut global, mut text) = (String::new(), String::new());
    h.stage.draw_commands(|c| collect(&mut global, c));
    for cluster in &h.stage.frame().clusters {
        h.stage.draw_cluster(cluster, |c| collect(&mut text, c));
    }
    assert_eq!(global, text);
    text
}

#[test]
fn connected_drag_and_merge_yield_only_the_resident_lines_they_cross() {
    use island_core::theme::Theme;

    // 等宽测量下标题为 37.5 DIP，64 DIP 的固定框右侧仍有留白。
    for reduced in [false, true] {
        for narrow in [false, true] {
            let mut h = Host::new(reduced);
            if narrow {
                let mut theme = Theme::default();
                let c = &mut theme.layout.capsule;
                c.compact_min_width = 80.;
                c.compact_gap = 6.;
                c.compact_padding_x = Some(6.);
                h.input(Input::Theme(Some(theme.into())));
            }
            h.input(restore(id("a"), Placement::clamped(0.5, 0.65)));
            for (key, title, value) in [("a", "AAA", "1"), ("b", "BBB", "2")] {
                let mut a = snapshot(key, 1);
                a.views.compact_leading =
                    Some(View::text(title, TextStyle::Label).frame(Some(64.), None));
                a.views.compact_trailing =
                    Some(View::text(value, TextStyle::Metric).frame(Some(28.), None));
                h.upsert(a);
            }
            h.ticks(240);
            let moving = h.anchor("a");
            let start = h.center(moving);
            let r = dock_rect(&h);
            assert_eq!(r.width, if narrow { 110. } else { 168. });
            let at = Point::new(r.x + r.width * 0.75, r.midpoint().y);
            h.begin_drag(moving, at);
            h.ticks(180);
            assert!(h.stage.capturing());
            assert_eq!(h.stage.hit_test(at).unwrap().blob, BlobId::Anchor(moving));
            assert_eq!(
                coupling(&h, &DOCK, &BlobId::Anchor(moving)),
                (!reduced).then_some(0.)
            );
            let held = if narrow { "2AAA1" } else { "BBB2AAA1" };
            assert_eq!(lines(&h), held);
            assert_eq!(h.ticks(60), 0);
            assert_eq!(lines(&h), held);

            // 只沿短轴错开，仍在拉伸液桥内。降动效下目标另有缓存，也应立即恢复。
            let revision = h.blob(&DOCK).content_revision;
            h.input(Input::Move(Point::new(at.x, at.y + 39.)));
            while h.center(moving).y - at.y < 17. {
                assert!(h.tick());
            }
            assert_eq!(lines(&h), "BBB2AAA1");
            h.ticks(180);
            assert_eq!(h.blob(&DOCK).content_revision != revision, narrow);
            assert_eq!(
                coupling(&h, &DOCK, &BlobId::Anchor(moving)).is_some(),
                !reduced
            );
            h.input(Input::Move(start));
            h.ticks(180);
            assert_eq!(lines(&h), "BBB2AAA1");
            assert_eq!(coupling(&h, &DOCK, &BlobId::Anchor(moving)), None);
            h.input(Input::Move(at));
            h.ticks(180);
            h.input(Input::Up(at));
            assert!(!h.stage.capturing());
            assert_eq!(h.stage.hit_test(at).unwrap().blob, DOCK);
            assert_eq!(lines(&h), held);
            let mut crossed = false;
            for _ in 0..180 {
                if h.detached().next().is_none() {
                    break;
                }
                let text = lines(&h);
                assert!(text.ends_with("AAA1"));
                crossed |= text == "BBBAAA1";
                assert!(h.tick());
            }
            assert!(crossed);
            assert_eq!(h.detached().count(), 0);
            h.ticks(180);
            assert_eq!(lines(&h), "BBB2AAA1");
            assert_eq!(
                owners(&h, Anchor::Dock),
                ["b", "a"].map(|s| Owner::Activity(id(s)))
            );
            assert_eq!(h.ticks(60), 0);
        }
    }
}

#[test]
fn detached_merge_preserves_the_moving_stack_and_target_controls() {
    let at = Point::new(700., 400.);
    let mut h = restored_pair(at, Point::new(900., 650.));
    let text = |s| View::text(s, TextStyle::Label);
    let mut dial = View::ring(0.5, None);
    let island_core::view::ViewKind::Ring(r) = &mut dial.kind else {
        unreachable!()
    };
    r.center = Some(Box::new(text("D")));
    for (name, children) in [
        ("parked", vec![text("B"), View::button(text("C")), dial]),
        ("moving", vec![text("A"), text("X")]),
    ] {
        let mut a = snapshot(name, 1);
        a.views.compact_leading = Some(View::zstack(Align::Center, children));
        h.upsert(a);
    }
    h.ticks(180);
    h.begin_drag(h.anchor("moving"), at);
    h.ticks(180);
    assert_eq!(lines(&h), "CDAX");
    h.input(Input::CancelInteraction);
    assert_eq!(lines(&h), "BCDAX");
    assert!(!h.stage.capturing());
}

#[test]
fn restoring_a_placement_from_the_dock_does_not_hide_its_text() {
    let mut h = Host::new(true);
    h.upsert(snapshot("resident", 2));
    h.ticks(180);
    h.input(restore(id("moving"), Placement::clamped(0.5, 0.25)));
    h.upsert(snapshot("moving", 1));
    h.tick();
    // 恢复和起拖都从 Dock 连桥起步，只有起拖要避让。
    let mut rows = Vec::new();
    h.stage.draw_commands(|c| {
        if matches!(c.paint, Paint::Text(_)) {
            rows.push(c.rect);
        }
    });
    assert_eq!(rows.len(), 2);
    let r = rows[0].intersection(rows[1]);
    assert!(r.width > 0. && r.height > 0.);
}

#[test]
fn dragging_a_merging_group_across_screens_keeps_both_members_visible() {
    let (a, b) = (viewport(), small_monitor());
    let at = Point::new(700., 400.);
    let mut h = restored_pair(at, Point::new(900., 650.));
    h.stage.set_desktop(a, [(1, a), (2, b)], h.now);
    h.begin_drag(h.anchor("moving"), at);
    h.ticks(180);
    h.input(Input::Up(at));
    h.ticks(3);
    assert_eq!(h.detached().count(), 2);
    h.input(Input::Down(h.segment_center("parked"), Gesture::Right));
    h.input(Input::Move(b.work.midpoint()));
    h.ticks(180);
    let mut visible = Vec::new();
    h.stage.draw_commands(|cmd| {
        if cmd.opacity > 0. && cmd.rect.x >= b.work.x {
            visible.push(cmd.owner.clone());
        }
    });
    assert_eq!(
        visible,
        ["parked", "moving"].map(|s| Owner::Activity(id(s)))
    );
}

#[test]
fn a_merge_into_the_first_folded_slot_keeps_the_dots_on_the_target_capsule() {
    for detached in [false, true] {
        let mut h = Host::new(false);
        let work = Rect::new(0., 0., 400., 700.);
        h.input(Input::Viewport(Viewport {
            monitor: work,
            work,
        }));
        let names: Vec<_> = (0..12).map(|i| format!("resident-{i}")).collect();
        if detached {
            h.input(Input::Restore(DetachedGroup {
                members: names.iter().map(|n| id(n)).collect(),
                placement: Placement::clamped(0.5, 0.55),
            }));
        }
        h.input(restore(id("incoming"), Placement::clamped(0.5, 0.85)));
        h.upsert(snapshot("incoming", 0));
        for (i, name) in names.iter().enumerate() {
            let mut a = snapshot(name, 100 - i as u8);
            a.views.compact_leading = Some(View::progress(0.5, None));
            h.upsert(a);
        }
        h.ticks(240);
        let target = h.anchor(&names[0]);
        let target_blob = BlobId::Anchor(target);
        let dots = h.stage.segments(&target_blob).last().unwrap();
        let SegmentKind::Overflow(count) = dots.kind else {
            panic!("合体前应有折叠三点");
        };
        let at = Point::new(dots.rect.x + 1., h.center(target).y + 39.);
        let moving = h.anchor("incoming");
        let flying = BlobId::Anchor(moving);
        h.begin_drag(moving, at);
        h.ticks(180);
        assert!(coupling(&h, &target_blob, &flying).is_some());
        h.input(Input::Up(at));
        assert_eq!(h.anchor("incoming"), target);
        assert_eq!(
            h.stage.segments(&target_blob).last().unwrap().kind,
            SegmentKind::Overflow(count + 1)
        );
        let incoming = Owner::Activity(id("incoming"));
        assert!(
            h.stage
                .segments(&target_blob)
                .all(|s| matches!(s.kind, SegmentKind::Overflow(_)) || s.owner != &incoming)
        );
        let mut flight_frames = 0;
        for _ in 0..180 {
            let mut visible_dots = false;
            h.stage.draw_commands(|cmd| {
                if cmd.path.slot == Slot::Overflow && cmd.opacity > 0. {
                    assert_eq!(*cmd.blob, target_blob, "合体飞行期间三点仍属于目标胶囊");
                    visible_dots = true;
                }
            });
            assert!(visible_dots);
            if h.detached().any(|b| b.id == flying) {
                flight_frames += 1;
            }
            h.tick();
        }
        assert!(flight_frames > 1);
        assert_eq!(h.detached().count(), usize::from(detached));
    }
}

#[test]
fn release_with_velocity_passes_a_parked_blob_without_forming_a_new_bridge() {
    let peer = Point::new(900., 650.);
    let mut h = restored_pair(peer, Point::new(peer.x, 300.));
    let moving = h.anchor("moving");
    let a = BlobId::Anchor(moving);
    let b = BlobId::Anchor(h.anchor("parked"));
    let gap = |h: &Host| contour_gap(h.blob(&a).contour, h.blob(&b).contour);
    h.begin_drag(moving, peer);
    for _ in 0..30 {
        h.tick();
        if gap(&h) < 65. {
            break;
        }
    }
    assert!((12.0..65.0).contains(&gap(&h)));
    assert!(coupling(&h, &a, &b).is_none());
    h.input(Input::Up(h.center(moving)));
    assert_eq!(h.anchor("moving"), moving);
    let mut nearest = f32::INFINITY;
    for _ in 0..180 {
        h.tick();
        nearest = nearest.min(gap(&h));
        if gap(&h) <= 6.5 {
            assert_eq!(lines(&h), "compactcompact");
        }
        assert!(
            coupling(&h, &a, &b).is_none(),
            "independent parking formed a bridge at gap {}",
            gap(&h)
        );
    }
    assert!(
        nearest <= 6.5,
        "release must actually cross the capture threshold ({nearest})"
    );
    assert!(gap(&h) >= 16.);
}

#[test]
fn an_independent_release_preserves_the_retracting_tip_of_its_last_bridge() {
    let peer = Point::new(900., 650.);
    let mut h = restored_pair(peer, Point::new(peer.x, 300.));
    let moving = h.anchor("moving");
    let a = BlobId::Anchor(moving);
    let b = BlobId::Anchor(h.anchor("parked"));
    h.begin_drag(moving, Point::new(peer.x, peer.y - 39.));
    h.ticks(180);
    near(coupling(&h, &a, &b).unwrap(), 24.);
    h.input(Input::Move(Point::new(peer.x, peer.y - 58.)));
    for _ in 0..30 {
        h.tick();
        if contour_gap(h.blob(&a).contour, h.blob(&b).contour) >= 12. {
            break;
        }
    }
    assert!(contour_gap(h.blob(&a).contour, h.blob(&b).contour) >= 12.);
    let tip = coupling(&h, &a, &b).unwrap();
    assert!(tip > 0. && tip < 24.);
    h.input(Input::Up(h.center(moving)));
    assert_eq!(h.anchor("moving"), moving);
    near(coupling(&h, &a, &b).unwrap(), tip);
    h.tick();
    let after = coupling(&h, &a, &b).unwrap();
    assert!(after > 0. && after < tip);
    h.ticks(180);
    assert!(coupling(&h, &a, &b).is_none());
}

#[test]
fn a_parked_blob_accepts_a_new_bridge_while_its_wider_content_reclamps_at_the_edge() {
    let edge = Point::new(viewport().work.right() - 92., 650.);
    let mut h = restored_pair(edge, Point::new(800., 400.));
    let target = h.anchor("parked");
    let moving = h.anchor("moving");
    let a = BlobId::Anchor(moving);
    let b = BlobId::Anchor(target);
    near(h.center(target).x, edge.x);
    h.begin_drag(moving, Point::new(edge.x, edge.y - 50.));
    h.ticks(180);
    assert!(coupling(&h, &a, &b).is_none());
    let mut wide = snapshot("parked", 1);
    wide.views.compact_leading = Some(View::progress(0.5, None));
    wide.views.compact_trailing = Some(View::progress(0.5, None));
    h.upsert(wide);
    let drop = Point::new(edge.x, edge.y - 35.);
    h.input(Input::Move(drop));
    let mut previous_x = edge.x;
    for _ in 0..20 {
        previous_x = h.center(target).x;
        h.tick();
        if contour_gap(h.blob(&a).contour, h.blob(&b).contour) <= 6.5 {
            break;
        }
    }
    assert!(contour_gap(h.blob(&a).contour, h.blob(&b).contour) <= 6.5);
    assert!(h.center(target).x < previous_x);
    assert!(coupling(&h, &a, &b).is_some());
    h.input(Input::Up(drop));
    assert_eq!(h.anchor("moving"), target);
    h.ticks(240);
    assert_eq!(h.detached().count(), 1);
}

#[test]
fn restoring_a_group_keeps_first_occurrences_in_order_in_the_slots_and_next_placement() {
    let mut h = Host::new(true);
    h.input(Input::Restore(group(
        &["c", "a", "c", "b", "a"],
        Point::new(850., 490.),
    )));
    for name in ["b", "a", "c"] {
        h.upsert(snapshot(name, 1));
    }
    h.ticks(240);
    let anchor = h.anchor("a");
    assert_eq!(
        owners(&h, anchor),
        ["c", "a", "b"].map(|name| Owner::Activity(id(name)))
    );
    let drop = Point::new(550., 650.);
    h.input(Input::Down(h.center(anchor), Gesture::Right));
    h.input(Input::Move(drop));
    h.ticks(180);
    h.input(Input::Up(drop));
    assert_eq!(
        h.stage.drain_events().collect::<Vec<_>>(),
        [StageEvent::Placements(vec![group(&["c", "a", "b"], drop)])]
    );
}

#[test]
fn a_click_suppresses_hover_on_the_segment_that_moves_under_the_pointer() {
    let mut h = Host::new(false);
    let mut first = keyed_snapshot("first", 3);
    first.views.compact_leading = Some(View::text("Wide segment", TextStyle::Label).key("element"));
    h.upsert(first);
    h.upsert(snapshot("second", 2));
    h.upsert(snapshot("third", 1));
    h.ticks(180);
    let slot = h.segment("first").rect;
    let click = Point::new(slot.right() - 5., slot.midpoint().y);
    h.input(Input::Move(click));
    h.ticks(160);
    near(h.segment("first").surface_alpha, 41. / 255.);
    h.click(click);
    for _ in 0..180 {
        h.tick();
        near(h.segment("second").surface_alpha, 0.);
    }
    let second = Some(Owner::Activity(id("second")));
    assert_eq!(h.stage.hit_test(click).unwrap().owner, second);
    for distance in [0., 1., 1.99] {
        h.input(Input::Move(Point::new(click.x + distance, click.y)));
        for _ in 0..40 {
            h.tick();
            near(h.segment("second").surface_alpha, 0.);
        }
    }
    let moved = Point::new(click.x + 2., click.y);
    assert_eq!(h.stage.hit_test(moved).unwrap().owner, second);
    h.input(Input::Move(moved));
    h.ticks(180);
    near(h.segment("second").surface_alpha, 41. / 255.);
}
