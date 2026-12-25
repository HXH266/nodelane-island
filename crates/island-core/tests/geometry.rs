use island_core::{
    Stage,
    activity::{
        ActivityId, ActivitySnapshot, ActivityViews, DetachedGroup, ExpandedViews, HostCommand,
        Placement,
    },
    geometry::{
        Contour, Point, Polygon, Viewport, bucket_pixels, contour_gap, k_attach, k_meta,
        smooth_min, stretch,
    },
    layout::Monospace,
    placement::clamp_outside,
    scene::{Anchor, BlobId, SceneBlob},
    stage::{Gesture, Input, StageEvent},
    view::{Rect, Size, TextStyle, View},
};
use std::time::{Duration, Instant};

fn near(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.002, "{actual} vs {expected}");
}

fn shape(x: f32, y: f32, width: f32, height: f32, radius: f32, exponent: f32) -> Contour {
    Contour::new(
        Rect::around(Point::new(x, y), Size::new(width, height)),
        radius,
        exponent,
    )
}

#[test]
fn polygon_distance_scales_edges_before_projection_and_accepts_either_winding() {
    let c = shape(-50., 10., 80., 60., 30., 2.);
    let mut points = vec![Point::new(0., 0.), Point::new(1., 0.), Point::new(0., 1.)];
    for _ in 0..2 {
        let polygon = Polygon::new(points.clone()).unwrap();
        near(polygon.sdf(c, c.center), 0.);
        near(polygon.sdf(c, Point::new(-45., 10.)), 3.);
        near(polygon.sdf(c, Point::new(-55., 10.)), -3.);
        near(polygon.sdf(c, Point::new(-93., -24.)), 5.);
        assert_eq!(polygon.sdf(c, Point::new(f32::NAN, 0.)), f32::INFINITY);
        points.reverse();
    }
}

#[test]
fn compact_and_expanded_sdfs_match_the_straight_edges_and_all_four_corners() {
    for (width, height, radius, exponent) in [(216., 34., 17., 2.), (380., 144., 38., 3.6)] {
        let contour = shape(300., 90., width, height, radius, exponent);
        let distance = |x, y| contour.sdf(Point::new(300. + x, 90. + y));
        assert_eq!(distance(0., 0.), -height / 2.);
        assert_eq!(distance(0., -height / 2.), 0.);
        assert_eq!(distance(width / 2. + 3., 0.), 3.);
        assert!(distance(width / 2., height / 2.) > 0.);
        assert_eq!(distance(f32::NAN, 0.), f32::INFINITY);
        assert_eq!(distance(0., f32::INFINITY), f32::INFINITY);

        let diagonal = radius / 2.0_f32.powf(exponent.recip());
        let x = width / 2. - radius + diagonal;
        let y = height / 2. - radius + diagonal;
        for (sx, sy) in [(1., 1.), (-1., 1.), (1., -1.), (-1., -1.)] {
            assert!(distance(sx * x, sy * y).abs() < 0.001);
            assert!(distance(sx * (x - 0.1), sy * y) < 0.);
            assert!(distance(sx * (x + 0.1), sy * y) > 0.);
        }
    }
}

#[test]
fn signed_gap_covers_capsule_spines_corners_and_deep_containment() {
    let compact = shape(0., 0., 168., 34., 17., 2.);
    for (x, y, expected) in [
        (0., 0., -34.),
        (67., 0., -34.),
        (97., 40., 16.), // 30-40-50 diagonal measured from the right spine endpoint.
        (101., 0., 0.),
        (107.5, 0., 6.5),
        (113., 0., 12.),
        (0., 40., 6.),
    ] {
        let circle = shape(x, y, 34., 34., 17., 2.);
        near(contour_gap(compact, circle), expected);
        near(contour_gap(circle, compact), expected);
    }
    let expanded = shape(0., 0., 380., 204., 38., 3.6);
    near(contour_gap(expanded, compact), -34.);
}

#[test]
fn unlike_corner_exponents_and_inset_level_sets_match_the_minimax_definition() {
    let circle = |d| shape(d, d, 34., 34., 17., 2.);
    let concentric = shape(0., 0., 84., 84., 36., 3.6);
    // On the diagonal, the two contours' t-levels extend to
    // 6 + (36+t)/2^(1/3.6) and (17+t)/sqrt(2), respectively.
    let c = 2.0f32.powf(-1. / 3.6);
    let e = std::f32::consts::FRAC_1_SQRT_2;
    for t in [-14., -5., 0., 3., 19.] {
        let d = 6. + (36. + t) * c + (17. + t) * e;
        near(contour_gap(concentric, circle(d)), 2. * t);
        near(contour_gap(circle(d), concentric), 2. * t);
    }
    // Below the 3 DIP corner radius the inner t-level of the first contour is a square.
    let inset = shape(0., 0., 80., 80., 3., 3.6);
    for t in [-16., -10., -4.] {
        let d = 40. + t + (17. + t) * e;
        near(contour_gap(inset, circle(d)), 2. * t);
    }
}

#[test]
fn asymmetric_minimax_matches_an_independent_common_support_plane() {
    // Place t-level sets in contact at a prescribed normal. Convexity then gives
    // an exact minimax witness without using either contour_gap's solver or a grid.
    let support = |half: Point, r: f32, exponent: f32, level: f32, normal: Point| {
        let dual = exponent / (exponent - 1.);
        let norm = (normal.x.powf(dual) + normal.y.powf(dual)).powf(1. / dual);
        let axis = |h: f32, n: f32| {
            h - r + (r + level).min(0.) + (r + level).max(0.) * (n / norm).powf(dual - 1.)
        };
        Point::new(axis(half.x, normal.x), axis(half.y, normal.y))
    };
    for normal in [
        Point::new(1., 0.13),
        Point::new(0.7, 1.),
        Point::new(0.02, 1.),
    ] {
        for level in [-24., -10., -2., 0., 3., 27.] {
            let a = shape(0., 0., 250., 120., 18., 3.6);
            let extent_a = support(Point::new(125., 60.), 18., 3.6, level, normal);
            let extent_b = support(Point::new(42., 31.), 29., 2.15, level, normal);
            let b = shape(
                extent_a.x + extent_b.x,
                extent_a.y + extent_b.y,
                84.,
                62.,
                29.,
                2.15,
            );
            near(contour_gap(a, b), 2. * level);
            near(contour_gap(b, a), 2. * level);
        }
    }
}

#[test]
fn drag_hysteresis_and_direct_dock_coupling_have_distinct_thresholds() {
    assert_eq!((k_meta(6.), k_meta(7.75), k_meta(9.5)), (14., 7., 0.));
    assert_eq!(
        (k_attach(-24.), k_attach(-16.), k_attach(-8.)),
        (0., 10., 20.)
    );
    assert_eq!(smooth_min(3., 3., k_attach(6.)), -2.);
    assert_eq!(smooth_min(6., 6., 24.), 0.);
    assert_eq!(smooth_min(2., 5., 0.), 2.);
    let mut connected = false;
    for (gap, expected_connection, target) in [
        (13., false, 0.),
        (6.5, true, 24.),
        (11.999, true, 24.),
        (12., false, 0.),
        (9.5, false, 0.),
        (-8., true, 24.),
        (-16., true, 12.),
        (-24., true, 0.),
    ] {
        near(stretch(gap, &mut connected), target);
        assert_eq!(connected, expected_connection);
    }
}

fn restore(id: ActivityId, placement: Placement) -> Input {
    Input::Restore(DetachedGroup {
        members: vec![id],
        placement,
    })
}

fn left_down(p: Point) -> Input {
    Input::Down(p, Gesture::Left)
}

fn viewport() -> Viewport {
    let work = Rect::new(0., 0., 800., 600.);
    Viewport {
        monitor: work,
        work,
    }
}

#[test]
fn placement_projects_the_entire_capsule_out_of_the_dock_and_into_the_work_area() {
    let v = viewport();
    let size = Size::new(168., 34.);
    assert_eq!(v.dock_zone(), Rect::new(300., -8., 200., 66.));
    for (input, expected) in [
        (Point::new(-20., -30.), Point::new(92., 25.)),
        (Point::new(900., 700.), Point::new(708., 575.)),
        (Point::new(400., 59.), Point::new(400., 75.)),
        (Point::new(600., 59.), Point::new(600., 59.)),
        (Point::new(200., 300.), Point::new(200., 300.)),
    ] {
        assert_eq!(
            clamp_outside(v, v.dock_zone(), input, size, &[]),
            Some(expected)
        );
    }
    let wide_dock_zone = Rect::around(v.dock(), Size::new(400., 34.)).outset(16.);
    assert_eq!(
        clamp_outside(v, wide_dock_zone, Point::new(600., 59.), size, &[]),
        Some(Point::new(600., 75.))
    );
    assert_eq!(
        clamp_outside(v, v.dock_zone(), v.dock(), Size::new(800., 34.), &[]),
        None
    );
    let v = Viewport {
        monitor: Rect::new(-830., -40., 830., 640.),
        work: Rect::new(-830., 0., 830., 600.),
    };
    let p = Point::new(-207.5, 300.);
    assert_eq!(v.placement(p), Placement::clamped(0.75, 0.5));
    assert_eq!(v.restore(v.placement(p)), p);
}

#[test]
fn placement_uses_the_nearest_feasible_intersection_of_two_rounded_boundaries() {
    let v = viewport();
    let size = Size::new(168., 34.);
    let wanted = Point::new(400., 300.);
    let obstacles = [240., 560.].map(|x| Rect::around(Point::new(x, 300.), size));
    // The forbidden center regions have 134 DIP half-spines and 50 DIP end caps.
    // Their intersecting arcs are the nearest points satisfying both constraints.
    for order in [obstacles, [obstacles[1], obstacles[0]]] {
        let result = clamp_outside(v, v.dock_zone(), wanted, size, &order).unwrap();
        near(result.x, 400.);
        near(
            result.distance(wanted),
            (50.0f32.powi(2) - 26.0f32.powi(2)).sqrt(),
        );
        for rect in order {
            near(
                contour_gap(
                    Contour::new(Rect::around(result, size), 17., 2.),
                    Contour::new(rect, 17., 2.),
                ),
                16.,
            );
        }
        assert_eq!(
            clamp_outside(v, v.dock_zone(), result, size, &order),
            Some(result)
        );
    }
}

#[test]
fn attachment_flips_clamps_and_keeps_absorbed_top_edges() {
    let v = viewport();
    let size = Size::new(380., 144.);
    assert_eq!(
        v.attached_rect(Rect::new(0., 8., 34., 34.), 17., size, false),
        Rect::new(8., 48., 380., 144.)
    );
    assert_eq!(
        v.attached_rect(Rect::new(748., 510., 34., 34.), 765., size, false),
        Rect::new(412., 360., 380., 144.)
    );
    let parked = Rect::new(300., 240., 100., 34.);
    assert_eq!(
        v.attached_rect(parked, parked.midpoint().x, size, true),
        Rect::new(160., 240., 380., 144.)
    );
    assert_eq!(
        v.attached_rect(parked, 380., size, false),
        Rect::new(190., 280., 380., 144.)
    );
    assert_eq!(bucket_pixels(128., 1.5), 192);
    assert_eq!(bucket_pixels(128.01, 1.5), 256);
}

#[test]
fn frames_partition_all_blobs_and_only_couple_eligible_pairs() {
    let viewport = Viewport {
        monitor: Rect::new(0., 0., 1920., 1080.),
        work: Rect::new(0., 0., 1920., 1040.),
    };
    let mut stage = Stage::new(viewport, false, Monospace);
    for i in 0..14 {
        let id = ActivityId::new("qa", &i.to_string());
        if i < 12 {
            let p = Point::new(150. + (i % 4) as f32 * 490., 200. + (i / 4) as f32 * 280.);
            stage.handle(restore(id.clone(), viewport.placement(p)), Duration::ZERO);
        }
        let snapshot = ActivitySnapshot {
            id,
            channel: "default".into(),
            priority: 1,
            active: false,
            prevent_auto_hide: false,
            accent: None,
            views: ActivityViews::default(),
        };
        stage.handle(
            Input::Command(HostCommand::Upsert(Box::new(snapshot))),
            Duration::ZERO,
        );
    }
    let mut observed_bridge = false;
    for tick in 1..=1200 {
        let now = Duration::from_secs_f64(f64::from(tick) / 240.);
        stage.advance(1. / 240., now);
        let frame = stage.frame();
        let mut assigned = vec![false; frame.blobs.len()];
        for cluster in &frame.clusters {
            let indices = cluster.blobs();
            assert!((1..=8).contains(&indices.len()));
            assert!(indices.windows(2).all(|pair| pair[0] < pair[1]));
            let union = indices
                .iter()
                .map(|&i| {
                    assert!(!std::mem::replace(&mut assigned[i], true));
                    frame.blobs[i].contour.rect()
                })
                .reduce(Rect::union)
                .unwrap();
            let expected = union.outset(48.);
            near(cluster.bounds.x, expected.x);
            near(cluster.bounds.y, expected.y);
            near(cluster.bounds.width, expected.width);
            near(cluster.bounds.height, expected.height);
            for link in cluster.couplings() {
                observed_bridge |= link.k > 0.;
                let (a, b): (u8, u8) = (link.a, link.b);
                assert!(link.k >= 0. && a < b && usize::from(b) < indices.len());
                let ids = [a, b].map(|local| &frame.blobs[indices[usize::from(local)]].id);
                assert!(
                    ids.iter()
                        .any(|id| matches!(id, BlobId::Anchor(Anchor::Detached(_))))
                        && [a, b]
                            .into_iter()
                            .any(|slot| frame.blobs[indices[usize::from(slot)]].z.0 == 1)
                );
            }
        }
        assert!(assigned.into_iter().all(|b| b));
    }
    assert!(observed_bridge && stage.is_settled());
    let frame = stage.frame();
    assert_eq!((frame.blobs.len(), frame.clusters.len()), (13, 13));
    assert!(frame.clusters.iter().all(|c| c.couplings().is_empty()));
    assert!(frame.clusters.iter().all(|c| c.blobs().len() == 1));
    assert_eq!(stage.next_deadline(), None);
}

#[test]
fn sixteen_detached_blobs_move_together_and_idle_presents_stay_at_zero() {
    let monitor = Rect::new(0., 0., 1920., 1080.); // DIP for 4K at 200%.
    let viewport = Viewport {
        monitor,
        work: Rect::new(0., 0., 1920., 1040.),
    };
    let mut stage = Stage::new(viewport, false, Monospace);
    for i in 0..16 {
        let id = ActivityId::new("qa", &i.to_string());
        let placement =
            Placement::clamped(0.1 + (i % 4) as f32 * 0.25, 0.17 + (i / 4) as f32 * 0.21);
        stage.handle(restore(id.clone(), placement), Duration::ZERO);
        let views = ActivityViews {
            compact_leading: Some(View::hstack(
                6.,
                vec![
                    View::symbol("Clock"),
                    View::text("13:59", TextStyle::Metric),
                ],
            )),
            compact_trailing: Some(View::ring(0.5, None)),
            ..ActivityViews::default()
        };
        let snapshot = ActivitySnapshot {
            id,
            channel: "default".into(),
            priority: 1,
            active: false,
            prevent_auto_hide: false,
            accent: None,
            views,
        };
        stage.handle(
            Input::Command(HostCommand::Upsert(Box::new(snapshot))),
            Duration::ZERO,
        );
    }
    let dt = 1. / 240.;
    let mut ticks = 0;
    let now = |tick| Duration::from_secs_f64(f64::from(tick) / 240.);
    while !stage.is_settled() {
        ticks += 1;
        assert!(ticks < 4800);
        stage.advance(dt, now(ticks));
    }
    let centers = |s: &Stage<Monospace>| {
        s.frame()
            .blobs
            .iter()
            .filter_map(|b| match &b.id {
                BlobId::Anchor(Anchor::Detached(id)) => Some((*id, b.contour.center)),
                _ => None,
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let first = match stage.anchor_for(&ActivityId::new("qa", "0")).unwrap() {
        Anchor::Detached(k) => k,
        _ => panic!("saved group must detach"),
    };
    let before = centers(&stage);
    assert_eq!(before.len(), 16);
    let smaller = Viewport {
        monitor,
        work: Rect::new(0., 0., 1800., 980.),
    };
    let mut samples = Vec::new();
    for v in [smaller, viewport, smaller, viewport] {
        stage.handle(Input::Viewport(v), now(ticks));
        let target_placement = before[&first];
        while !stage.is_settled() {
            ticks += 1;
            assert!(ticks < 9600);
            let start = Instant::now();
            let dirty = stage.advance(dt, now(ticks));
            let mut draws = 0;
            stage.draw_commands(|cmd| {
                std::hint::black_box(cmd);
                draws += 1;
            });
            samples.push(start.elapsed());
            assert!(dirty && draws == 48);
            if samples.len() == 1 {
                let moving = centers(&stage);
                assert!(before.iter().all(|(id, center)| moving[id] != *center));
            }
        }
        if v == viewport {
            assert_eq!(centers(&stage)[&first], target_placement);
        }
    }
    assert!(samples.len() > 100);
    assert_eq!(stage.next_deadline(), None);
    let asleep_at = now(ticks);
    let idle_frames = (1..=600)
        .filter(|&s| stage.advance(dt, asleep_at + Duration::from_secs(s)))
        .count();
    assert_eq!(idle_frames, 0);
    samples.sort_unstable();
    let p99 = samples[(samples.len() * 99).div_ceil(100) - 1];
    eprintln!(
        "Detached=16, draws/frame=48, frequency=240 Hz, moving frames={}, advance+draw p99={p99:?}, frames in 600s simulated idle={idle_frames}",
        samples.len()
    );
}

#[test]
fn two_rounded_obstacles_keep_their_nearest_intersection_at_4k_coordinates() {
    let monitor = Rect::new(0., 0., 3840., 2160.);
    let v = Viewport {
        monitor,
        work: monitor,
    };
    let size = Size::new(168., 34.);
    for i in 0..40 {
        let middle = Point::new(3000.2 + i as f32 * 13.7, 1671.1 + i as f32 * 1.7);
        let x = 20.5 + 0.47 * i as f32;
        let y = 3.3 + 0.04 * i as f32;
        let obstacles = [-1., 1.].map(|s| {
            Rect::around(
                Point::new(middle.x + s * (134. + x), middle.y + s * y),
                size,
            )
        });
        // Radius 50 at the ends of the two 134 DIP half-spines, tilted center line.
        let half = x.hypot(y);
        let height = (50. * 50. - half * half).sqrt();
        let expected = Point::new(middle.x + height * y / half, middle.y - height * x / half);
        let wanted = Point::new(middle.x, middle.y - 0.5);
        let actual = clamp_outside(v, v.dock_zone(), wanted, size, &obstacles).unwrap();
        near(actual.distance(expected), 0.);
        for obstacle in obstacles {
            near(
                contour_gap(
                    Contour::new(Rect::around(actual, size), 17., 2.),
                    Contour::new(obstacle, 17., 2.),
                ),
                16.,
            );
        }
    }
}

struct GeometryHost {
    stage: Stage<Monospace>,
    now: Duration,
}

impl GeometryHost {
    fn new() -> Self {
        Self {
            stage: Stage::new(viewport(), false, Monospace),
            now: Duration::ZERO,
        }
    }
    fn handle(&mut self, input: Input) {
        self.stage.handle(input, self.now);
    }
    fn step(&mut self, ms: u64) {
        let elapsed = Duration::from_millis(ms);
        self.now += elapsed;
        self.stage.advance(elapsed.as_secs_f32(), self.now);
    }
    fn settle(&mut self) {
        for _ in 0..250 {
            self.step(5);
        }
        assert!(self.stage.is_settled());
    }
    fn publish(&mut self, id: &ActivityId, value: f32) {
        self.handle(Input::Command(HostCommand::Upsert(Box::new(
            ActivitySnapshot {
                id: id.clone(),
                priority: 10,
                channel: "default".into(),
                active: false,
                prevent_auto_hide: false,
                accent: None,
                views: ActivityViews {
                    compact_leading: Some(View::progress(value, None).key("progress")),
                    minimal: Some(View::symbol("Play")),
                    expanded: ExpandedViews {
                        center: Some(View::text("expanded", TextStyle::Title)),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            },
        ))));
    }
    fn blob(&self, id: &BlobId) -> &SceneBlob {
        self.stage
            .frame()
            .blobs
            .iter()
            .find(|b| &b.id == id)
            .unwrap()
    }
    fn bridge(&self, id: &BlobId) -> Option<f32> {
        let frame = self.stage.frame();
        for cluster in &frame.clusters {
            for link in cluster.couplings() {
                let [a, b] =
                    [link.a, link.b].map(|n| &frame.blobs[cluster.blobs()[usize::from(n)]].id);
                if (a == id && b == &BlobId::Anchor(Anchor::Dock))
                    || (b == id && a == &BlobId::Anchor(Anchor::Dock))
                {
                    return Some(link.k);
                }
            }
        }
        None
    }
    fn approach(&mut self) -> (ActivityId, BlobId, Point) {
        let id = ActivityId::new("qa", "dragged");
        self.handle(restore(id.clone(), Placement::clamped(0.5, 0.6)));
        self.publish(&id, 0.5);
        self.settle();
        let detached = BlobId::Anchor(self.stage.anchor_for(&id).unwrap());
        self.handle(left_down(self.blob(&detached).contour.center));
        // From outside the Dock, stop within the 6.5 DIP reattachment gap.
        let near = Point::new(viewport().dock().x, 55.);
        self.handle(Input::Move(near));
        self.settle();
        assert!(self.stage.capturing());
        assert!((self.bridge(&detached).unwrap() - 24.).abs() < 0.002);
        (id, detached, near)
    }
}

#[test]
fn theme_cutout_splits_the_hit_area_and_its_liquid_bridge_without_requesting_frames() {
    let mut h = GeometryHost::new();
    h.publish(&ActivityId::new("qa", "a"), 0.5);
    h.publish(&ActivityId::new("qa", "b"), 0.5);
    let dock = BlobId::Anchor(Anchor::Dock);
    let mut theme = island_core::theme::Theme {
        shader: Some(b"polygon".as_slice().into()),
        uniforms: vec![[0.; 4]].into(),
        shape: Polygon::new(vec![
            Point::new(0., 0.),
            Point::new(1., 0.),
            Point::new(1., 1.),
            Point::new(0.65, 1.),
            Point::new(0.65, 0.25),
            Point::new(0.35, 0.25),
            Point::new(0.35, 1.),
            Point::new(0., 1.),
        ]),
        expanded_shape: Polygon::new(vec![
            Point::new(0., 0.),
            Point::new(1., 0.),
            Point::new(1., 1.),
            Point::new(0., 1.),
        ]),
        ..Default::default()
    };
    h.handle(Input::Theme(Some(theme.clone().into())));
    h.settle();
    let c = h.blob(&dock).contour;
    assert!(h.stage.hit_test(c.center).is_none());
    let corner = Point::new(c.rect().x + 1., c.rect().y + 1.);
    assert!(h.stage.hit_test(corner).is_some());
    assert!(!h.stage.advance(0., h.now));
    let click = h.stage.segments(&dock).next().unwrap().rect.midpoint();
    h.handle(left_down(click));
    h.handle(Input::Up(click));
    h.settle();
    let body = h.blob(&BlobId::Expanded(Anchor::Dock));
    let r = body.contour.rect();
    near(body.sdf(Point::new(r.x + 1., r.y + 1.)), -1.);
    let anchor = h.blob(&dock);
    let c = anchor.contour;
    let y = c.rect().bottom().midpoint(r.y);
    let bridge = Point::new(c.rect().x + 0.2 * c.blob.width, y);
    assert!(anchor.sdf(bridge) > 0. && body.sdf(bridge) > 0.);
    assert!(h.stage.frame().hit(bridge).is_some());
    let cutout = Point::new(c.center.x, y);
    assert!(h.stage.frame().hit(cutout).is_none());
    // 设备回退和恢复都要立即覆盖静止帧，同一程序的参数更新不能重新启用失效的外形。
    h.stage.set_theme_shader_active(false);
    assert!(h.stage.frame().hit(cutout).is_some());
    assert!(h.stage.frame().blobs.iter().all(|b| b.shape.is_none()));
    theme.uniforms = vec![[1.; 4]].into();
    h.handle(Input::Theme(Some(theme.into())));
    assert!(h.stage.advance(0., h.now));
    assert!(!h.stage.advance(0., h.now));
    assert!(h.stage.frame().blobs.iter().all(|b| b.shape.is_none()));
    h.stage.set_theme_shader_active(true);
    assert!(h.stage.frame().hit(cutout).is_none());
    assert!(h.stage.frame().blobs.iter().all(|b| b.shape.is_some()));
    h.handle(Input::Theme(None));
    h.settle();
    assert!(h.stage.frame().hit(h.blob(&dock).contour.center).is_some());
}

#[test]
fn rejoining_the_dock_retains_the_coupled_contours_while_the_blob_flies_home() {
    let mut h = GeometryHost::new();
    let (_, detached, near) = h.approach();
    let before = h.blob(&detached).contour.center;
    h.handle(Input::Up(near));
    let events: Vec<_> = h.stage.drain_events().collect();
    assert!(events == [StageEvent::Placements(vec![])]);
    for _ in 0..5 {
        h.step(4);
        assert!(h.bridge(&detached).is_some_and(|k| k > 0.));
    }
    assert!(h.blob(&detached).contour.center.y < before.y);
    h.settle();
    assert!(h.stage.frame().blobs.iter().all(|b| b.id != detached));
}

#[test]
fn dragging_a_stretched_bridge_back_to_deep_overlap_keeps_a_nonnegative_union_edge() {
    let mut h = GeometryHost::new();
    let (_, lifted, _) = h.approach();
    h.handle(Input::Move(viewport().dock()));
    for _ in 0..750 {
        h.step(1);
        let k = h
            .bridge(&lifted)
            .expect("held Blob stays connected to the Dock");
        assert!(k >= 0., "negative union width during spring overshoot: {k}");
    }
    assert_eq!(h.bridge(&lifted), Some(0.));
}

#[test]
fn breaking_the_bridge_keeps_the_residual_coupling_after_release() {
    let mut h = GeometryHost::new();
    let (id, detached, contact) = h.approach();
    h.handle(Input::Move(Point::new(contact.x, 190.)));
    let mut crossed = false;
    for _ in 0..120 {
        h.step(1);
        let primary = h.blob(&BlobId::Anchor(Anchor::Dock)).contour;
        if contour_gap(primary, h.blob(&detached).contour) >= 12. {
            crossed = true;
            break;
        }
    }
    assert!(crossed);
    let before = h.bridge(&detached).unwrap();
    h.handle(Input::CaptureLost);
    assert!(
        h.stage
            .drain_events()
            .any(|e| matches!(e,StageEvent::Placements(groups) if groups.len()==1 && groups[0].members==[id.clone()]))
    );
    near(h.bridge(&detached).unwrap(), before);
    h.step(20);
    assert!(h.bridge(&detached).is_some_and(|k| k > 0. && k < before));
    h.settle();
    assert!(h.bridge(&detached).is_none());
}

#[test]
fn dirty_and_settled_and_drawing_belong_to_each_individual_cluster() {
    let mut h = GeometryHost::new();
    let a = ActivityId::new("qa", "left");
    let b = ActivityId::new("qa", "right");
    for (id, x) in [(&a, 0.25), (&b, 0.75)] {
        h.handle(restore(id.clone(), Placement::clamped(x, 0.5)));
        h.publish(id, 0.0);
    }
    h.settle();
    h.publish(&a, 1.);
    let mut previous = 0.;
    let mut animated = false;
    for _ in 0..220 {
        h.step(5);
        let frame = h.stage.frame();
        let mut total_draws = 0;
        for cluster in &frame.clusters {
            let mut sampled = None;
            h.stage.draw_cluster(cluster, |cmd| {
                assert!(
                    cluster
                        .blobs()
                        .iter()
                        .any(|&i| &frame.blobs[i].id == cmd.blob)
                );
                assert!(sampled.is_none(), "one progress per Detached Blob");
                sampled = Some((cmd.owner.clone(), cmd.progress.unwrap()));
                total_draws += 1;
            });
            if let Some((owner, value)) = sampled
                && owner == island_core::arbiter::Owner::Activity(a.clone())
            {
                if value != previous {
                    assert!(cluster.dirty);
                }
                if value > 0. && value < 1. {
                    animated = true;
                    assert!(!cluster.settled);
                }
                previous = value;
            } else {
                assert!(
                    cluster.settled && !cluster.dirty,
                    "unchanged Dock or Detached surface"
                );
            }
        }
        let mut global = 0;
        h.stage.draw_commands(|_| global += 1);
        assert_eq!((total_draws, global), (2, 2));
    }
    assert!(animated && previous == 1. && h.stage.is_settled());
}

#[test]
fn a_dock_expansion_and_concurrent_flights_partition_anchors_before_drag_targets() {
    let mut h = GeometryHost::new();
    let resident = ActivityId::new("qa", "resident");
    h.publish(&resident, 0.5);
    let held = ActivityId::new("qa", "held");
    h.handle(restore(held.clone(), Placement::clamped(0.75, 0.7)));
    h.publish(&held, 0.5);
    h.settle();
    let moving = BlobId::Anchor(h.stage.anchor_for(&held).unwrap());
    h.handle(left_down(h.blob(&moving).contour.center));
    let near = Point::new(viewport().dock().x, viewport().dock().y + 40.);
    h.handle(Input::Move(near));
    h.settle();
    assert!(h.stage.capturing() && h.bridge(&moving).is_some_and(|k| k > 0.));
    for (i, (x, y)) in [
        (0.18, 0.5),
        (0.47, 0.5),
        (0.75, 0.5),
        (0.51, 0.7),
        (0.2, 0.75),
    ]
    .into_iter()
    .enumerate()
    {
        let id = ActivityId::new("qa", &format!("restore-{i}"));
        h.handle(restore(id.clone(), Placement::clamped(x, y)));
        h.publish(&id, 0.5);
    }
    let dock = BlobId::Anchor(Anchor::Dock);
    let dock_cluster = h
        .stage
        .frame()
        .clusters
        .iter()
        .find(|c| {
            c.blobs()
                .iter()
                .any(|&i| h.stage.frame().blobs[i].id == dock)
        })
        .unwrap();
    assert_eq!(
        dock_cluster.blobs().len(),
        6,
        "Dock plus four simultaneous restores and one held Blob"
    );
    h.handle(Input::Command(HostCommand::Alert(Box::new(
        island_core::activity::AlertSnapshot::new(
            ActivityId::new("dock-only", "banner"),
            ActivityViews::default(),
        ),
    ))));
    let expanded = BlobId::Expanded(Anchor::Dock);
    for i in 0..400 {
        if i == 1 {
            h.handle(Input::Up(near));
        }
        h.step(2);
        let frame = h.stage.frame();
        let mut visited = vec![false; frame.blobs.len()];
        for c in &frame.clusters {
            assert!(c.blobs().len() <= 8);
            for &i in c.blobs() {
                assert!(!std::mem::replace(&mut visited[i], true));
            }
            for edge in c.couplings() {
                assert!(edge.a < edge.b && usize::from(edge.b) < c.blobs().len() && edge.k >= 0.);
            }
        }
        assert!(visited.into_iter().all(|v| v));
        let expanded_cluster = frame
            .clusters
            .iter()
            .find(|c| c.blobs().iter().any(|&i| frame.blobs[i].id == expanded))
            .unwrap();
        assert!(
            expanded_cluster
                .blobs()
                .iter()
                .any(|&i| frame.blobs[i].id == dock)
        );
    }
    h.settle();
    assert!(!h.stage.capturing());
}
