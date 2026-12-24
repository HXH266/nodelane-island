//! Minimum-displacement projection of a Compact capsule's center (§2.6).
use crate::{
    geometry::{DockEdge, Point, TOP_MARGIN, Viewport},
    view::{Rect, Size},
};

// Boundary projections and intersections stay in double precision until the
// final screen DIP is selected, including the intermediate Dock push-out.
#[derive(Clone, Copy)]
struct Position {
    x: f64,
    y: f64,
}
impl Position {
    fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
    fn distance(self, other: Self) -> f64 {
        (self.x - other.x).hypot(self.y - other.y)
    }
}

#[derive(Clone, Copy)]
struct Obstacle {
    spine: Rect,
    radius: f32,
}
impl Obstacle {
    fn distance(self, p: Position) -> f64 {
        let nearest = Position::new(
            p.x.clamp(self.spine.x.into(), self.spine.right().into()),
            p.y.clamp(self.spine.y.into(), self.spine.bottom().into()),
        );
        nearest.distance(p) - f64::from(self.radius)
    }
    fn boundary(self, edges: &mut Vec<Edge>) {
        let r = self.spine;
        let d = f64::from(self.radius);
        let [left, top, right, bottom] = [r.x, r.y, r.right(), r.bottom()].map(f64::from);
        edges.extend([
            Edge::H(top - d, left, right),
            Edge::H(bottom + d, left, right),
            Edge::V(left - d, top, bottom),
            Edge::V(right + d, top, bottom),
        ]);
        if d > 0. {
            for x in [left, right] {
                for y in [top, bottom] {
                    edges.push(Edge::Circle(Position::new(x, y), d));
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Edge {
    H(f64, f64, f64),
    V(f64, f64, f64),
    Circle(Position, f64),
}
impl Edge {
    fn project(self, p: Position, mut test: impl FnMut(Position)) {
        match self {
            Self::H(y, a, b) => {
                for x in [a, p.x.clamp(a, b), b] {
                    test(Position::new(x, y));
                }
            }
            Self::V(x, a, b) => {
                for y in [a, p.y.clamp(a, b), b] {
                    test(Position::new(x, y));
                }
            }
            Self::Circle(c, r) => {
                let length = c.distance(p);
                if length > 0. {
                    test(Position::new(
                        c.x + (p.x - c.x) * r / length,
                        c.y + (p.y - c.y) * r / length,
                    ));
                }
            }
        }
    }
    fn intersect(self, other: Self, mut test: impl FnMut(Position)) {
        match (self, other) {
            (Self::V(x, a, b), Self::H(y, c, d)) | (Self::H(y, c, d), Self::V(x, a, b))
                if (a..=b).contains(&y) && (c..=d).contains(&x) =>
            {
                test(Position::new(x, y))
            }
            (Self::Circle(c, r), Self::H(y, a, b)) | (Self::H(y, a, b), Self::Circle(c, r)) => {
                let dy = y - c.y;
                let dx = (r * r - dy * dy).sqrt();
                for x in [c.x - dx, c.x + dx] {
                    if (a..=b).contains(&x) {
                        test(Position::new(x, y));
                    }
                }
            }
            (Self::Circle(c, r), Self::V(x, a, b)) | (Self::V(x, a, b), Self::Circle(c, r)) => {
                let dx = x - c.x;
                let dy = (r * r - dx * dx).sqrt();
                for y in [c.y - dy, c.y + dy] {
                    if (a..=b).contains(&y) {
                        test(Position::new(x, y));
                    }
                }
            }
            (Self::Circle(c, r), Self::Circle(b, s)) => {
                let d = c.distance(b);
                if d == 0. || d > r + s || d < (r - s).abs() {
                    return;
                }
                let u = 0.5 * (d + (r - s) * (r + s) / d);
                let v = ((r - u) * (r + u)).max(0.).sqrt();
                let dx = (b.x - c.x) / d;
                let dy = (b.y - c.y) / d;
                for v in [v, -v] {
                    test(Position::new(c.x + dx * u - dy * v, c.y + dy * u + dx * v));
                }
            }
            _ => {}
        }
    }
}

fn closest(p: Position, work: Rect, obstacles: &[Obstacle]) -> Option<Position> {
    let feasible = |c: Position| {
        (f64::from(work.x)..=f64::from(work.right())).contains(&c.x)
            && (f64::from(work.y)..=f64::from(work.bottom())).contains(&c.y)
            && obstacles.iter().all(|o| {
                // Roundoff of the projection and distance evaluation at screen coordinates.
                let scale = c.x.abs().max(c.y.abs()).max(f64::from(o.radius)).max(1.);
                o.distance(c) >= -8. * f64::EPSILON * scale
            })
    };
    if feasible(p) {
        return Some(p);
    }
    let mut best = None;
    let mut distance = f64::INFINITY;
    let mut consider = |c: Position| {
        let d = p.distance(c);
        if d < distance && feasible(c) {
            distance = d;
            best = Some(c);
        }
    };
    // A nearest feasible point is a projection onto a boundary or an intersection
    // of two boundaries. Independent successive push-outs can cycle in a tight corner.
    let mut edges = Vec::new();
    Obstacle {
        spine: work,
        radius: 0.,
    }
    .boundary(&mut edges);
    for o in obstacles {
        o.boundary(&mut edges);
    }
    for (i, e) in edges.iter().enumerate() {
        e.project(p, &mut consider);
        for other in &edges[..i] {
            e.intersect(*other, &mut consider);
        }
    }
    best
}

/// Project the center so the capsule clears the Dock attraction zone and stationary capsules.
/// The caller includes the attraction margin in `dock_zone`.
/// `None` means the work area has no feasible resting place. Callers can keep the
/// Activity in the Dock and retry its saved Placement on the next topology change.
pub fn clamp_outside(
    viewport: Viewport,
    dock_zone: Rect,
    wanted: Point,
    size: Size,
    stationary: &[Rect],
) -> Option<Point> {
    clamp_parked(viewport, dock_zone, wanted, size, stationary, None)
}

pub(crate) fn clamp_parked(
    viewport: Viewport,
    dock_zone: Rect,
    wanted: Point,
    size: Size,
    stationary: &[Rect],
    edge: Option<DockEdge>,
) -> Option<Point> {
    let half_x = size.width * 0.5;
    let half_y = size.height * 0.5;
    let work = viewport.work.outset(-TOP_MARGIN);
    let mut allowed = Rect::new(
        work.x + half_x,
        work.y + half_y,
        work.width - size.width,
        work.height - size.height,
    );
    if allowed.width < 0. || allowed.height < 0. {
        return None;
    }
    // 已吸附分组只沿边避让。把可行域收为线段，复用同一套最短投影和圆角间距。
    if let Some(edge) = edge {
        if edge.vertical() {
            if edge == DockEdge::Right {
                allowed.x = allowed.right();
            }
            allowed.width = 0.;
        } else {
            if edge == DockEdge::Bottom {
                allowed.y = allowed.bottom();
            }
            allowed.height = 0.;
        }
    }
    let inside = Position::new(
        wanted.x.clamp(allowed.x, allowed.right()).into(),
        wanted.y.clamp(allowed.y, allowed.bottom()).into(),
    );
    let r = half_x.min(half_y);
    let expand = |rect: Rect, x: f32, y: f32| {
        Rect::new(
            rect.x - x,
            rect.y - y,
            rect.width + 2. * x,
            rect.height + 2. * y,
        )
    };
    let mut obstacles = vec![Obstacle {
        spine: expand(dock_zone, half_x - r, half_y - r),
        radius: r,
    }];
    let outside = closest(inside, allowed, &obstacles)?;
    for rect in stationary {
        let other = rect.capsule_radius();
        obstacles.push(Obstacle {
            spine: expand(
                Rect::around(rect.midpoint(), Size::new(0., 0.)),
                half_x - r + rect.width * 0.5 - other,
                half_y - r + rect.height * 0.5 - other,
            ),
            radius: r + other + 16.,
        });
    }
    closest(outside, allowed, &obstacles).map(|p| Point::new(p.x as f32, p.y as f32))
}
