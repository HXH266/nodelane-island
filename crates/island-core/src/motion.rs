use crate::{
    SpringPreset,
    geometry::Point,
    spring::{Limits, Spring},
    view::{Rect, Size},
};

/// One axis of a moving coordinate system. Reparenting preserves both the
/// screen position and its derivative, including the parent scale velocity.
#[derive(Clone, Copy)]
pub(crate) struct AxisTransform {
    pub origin: f32,
    pub speed: f32,
    pub scale: f32,
    pub scale_speed: f32,
}

impl AxisTransform {
    pub const SCREEN: Self = Self {
        origin: 0.,
        speed: 0.,
        scale: 1.,
        scale_speed: 0.,
    };

    pub fn length(self) -> Self {
        Self {
            origin: 0.,
            speed: 0.,
            ..self
        }
    }

    pub fn rebase(self, s: &mut Spring, to: Self) {
        let local = (self.origin - to.origin + s.value * self.scale) / to.scale;
        let speed =
            (self.speed - to.speed + s.value * self.scale_speed + s.velocity() * self.scale
                - local * to.scale_speed)
                / to.scale;
        *s = Spring::with_velocity(local, s.target, speed);
    }
}

/// Centers and extents have independent velocity, including during a reversal.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BoxMotion {
    pub x: Spring,
    pub y: Spring,
    pub width: Spring,
    pub height: Spring,
    pub radius: Spring,
    // The normal target stays live while departing ink clears the anchor band.
    held_x: Option<(f32, f32)>,
}

impl BoxMotion {
    pub fn new(rect: Rect, radius: f32) -> Self {
        Self::new_at(rect, radius, None)
    }
    pub fn new_at(rect: Rect, radius: f32, pivot: Option<Point>) -> Self {
        let center = pivot.unwrap_or_else(|| rect.midpoint());
        Self {
            x: Spring::new(center.x),
            y: Spring::new(center.y),
            width: Spring::new(rect.width),
            height: Spring::new(rect.height),
            radius: Spring::new(radius),
            held_x: None,
        }
    }
    pub fn target(&mut self, rect: Rect, radius: f32) {
        self.target_at(rect, radius, None);
    }
    pub fn target_at(&mut self, rect: Rect, radius: f32, pivot: Option<Point>) {
        let center = pivot.unwrap_or_else(|| rect.midpoint());
        self.x.target = center.x;
        self.y.target = center.y;
        self.width.target = rect.width;
        self.height.target = rect.height;
        self.radius.target = radius;
    }
    pub fn center(self) -> Point {
        Point::new(self.x.value, self.y.value)
    }
    pub fn rect(self) -> Rect {
        Rect::around(
            self.center(),
            Size::new(self.width.value.max(0.), self.height.value.max(0.)),
        )
    }
    pub fn target_rect(self) -> Rect {
        Rect::around(
            Point::new(self.x.target, self.y.target),
            Size::new(self.width.target, self.height.target),
        )
    }
    pub fn snap_to_target(&mut self) {
        *self = Self::new(self.target_rect(), self.radius.target);
    }
    pub fn hold_horizontal(&mut self, hold: bool) {
        if hold {
            self.held_x.get_or_insert((self.x.value, self.width.value));
        } else {
            self.held_x = None;
        }
    }

    pub fn advance(&mut self, dt: f32, shape: SpringPreset, position: SpringPreset) {
        let (x, width) = self.held_x.unwrap_or((self.x.target, self.width.target));
        self.x.advance_towards(x, dt, position, Limits::DIP);
        self.width.advance_towards(width, dt, shape, Limits::DIP);
        self.y.advance(dt, position, Limits::DIP);
        for s in [&mut self.height, &mut self.radius] {
            s.advance(dt, shape, Limits::DIP);
        }
    }
    pub fn settled(&self) -> bool {
        [&self.x, &self.y, &self.width, &self.height, &self.radius]
            .into_iter()
            .all(Spring::is_settled)
    }
}

pub(crate) fn translated(rect: Rect, x: f32, y: f32) -> Rect {
    Rect {
        x: rect.x + x,
        y: rect.y + y,
        ..rect
    }
}
pub(crate) fn scaled(rect: Rect, center: Point, scale: f32) -> Rect {
    Rect::new(
        center.x + (rect.x - center.x) * scale,
        center.y + (rect.y - center.y) * scale,
        rect.width * scale,
        rect.height * scale,
    )
}
