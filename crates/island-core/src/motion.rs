use crate::{
    SpringPreset,
    geometry::Point,
    scene::Anchor,
    spring::{Limits, Spring},
    view::{Rect, Size},
};

// 从静止起步的速度上界为 ω·行程，达不到上限时直接沿用原弹簧。
fn may_limit(length: f32, preset: SpringPreset) -> bool {
    length * std::f32::consts::TAU > Limits::DIP.max_speed * preset.response as f32
}

/// 展开和收起共用一条时间轴。记录实际走过的时间和迁移让行，反向不保存帧或旧视图。
pub(crate) struct Expansion {
    pub anchor: Anchor,
    pub departing: Option<AxisTransform>,
    narrow: bool,
    pub dt: f32,
    pub rewind: Option<Rewind>,
    pub time: f32,
    held: f32,
    pub migration: Size,
    expanded: [f32; 4],
}

impl Expansion {
    const END: f32 = SpringPreset::MORPH_EXPAND.response as f32;
    pub const CONTENT_DELAY_MS: u64 = 50;

    pub fn new(anchor: Anchor, narrow: bool) -> Self {
        Self {
            anchor,
            departing: None,
            narrow,
            dt: 0.,
            rewind: None,
            time: 0.,
            held: 0.,
            migration: Size::default(),
            expanded: [0.; 4],
        }
    }

    // 前 250 ms 原速。把几乎静止的弹簧尾段压进同一周期，避免倒放时先停顿数百毫秒。
    fn phase(t: f32) -> f64 {
        let t = f64::from(t);
        t + 18. * (t - 0.25).max(0.).powi(2)
    }

    pub fn begin_close(&mut self, geom: &BoxMotion) {
        self.expanded = geom.targets();
        // 弹簧可能提前静止。此时从完整周期倒放，不为补时唤醒宿主。
        if geom.settled() {
            self.time = Self::END;
        }
    }

    pub fn advance(&mut self, dt: f32, geom: &BoxMotion, closing: bool) {
        let start = Self::phase(self.time);
        let preset = SpringPreset::MORPH_EXPAND;
        let speed = f64::from(Limits::DIP.max_speed);
        if closing {
            self.time -= dt;
            // 消除逐帧相减的舍入残差，末帧直接交还槽位。
            if self.time < 1e-6 {
                self.time = 0.;
            }
            let end = Self::phase(self.time);
            let travel = |preset, delay: f32| {
                let delay = f64::from(delay);
                Travel::new(preset, start - delay, end - delay, f64::INFINITY)
            };
            let shape = travel(preset, 0.);
            let horizontal = if self.held == 0. {
                shape
            } else {
                travel(preset, self.held)
            };
            // 以整段行程换算限速，途中收起仍沿原路。中心与同轴尺寸共享较慢的进度。
            let origin = geom.targets();
            let distance = |i: usize| (self.expanded[i] - origin[i]).abs();
            let limited = |length, delay: f32, fallback| {
                if may_limit(length, preset) {
                    let delay = f64::from(delay);
                    Travel::new(
                        preset,
                        start - delay,
                        end - delay,
                        speed / f64::from(length),
                    )
                } else {
                    fallback
                }
            };
            let mut card = [shape; 4];
            for (center, extent) in [(0, 2), (1, 3)] {
                card[extent] = limited(distance(extent), 0., shape);
                card[center] = if distance(center) > distance(extent) {
                    limited(distance(center), 0., shape)
                } else {
                    card[extent]
                };
            }
            let migration_x = if self.held == 0. {
                card[0]
            } else {
                limited(self.expanded[2], self.held, horizontal)
            };
            self.dt = dt;
            self.rewind = Some(Rewind {
                card,
                shape,
                horizontal,
                migration: [migration_x, card[1]],
                anchor: if self.narrow {
                    travel(SpringPreset::MORPH_ANCHOR, self.held)
                } else {
                    horizontal
                },
                content: travel(SpringPreset::CONTENT, Self::CONTENT_DELAY_MS as f32 / 1000.),
                done: self.time == 0.,
            });
            // 倒回让行区后再展开，只续走尚未经过的等待时间。
            self.held = self.held.min(self.time);
            return;
        }
        self.rewind = None;
        // 在推进轮廓之前取同一帧的剩余行程，迁移墨迹也要和轮廓同步限速。
        self.migration = geom.remaining();
        if self.departing.is_some() {
            self.held += dt;
        } else if self.held > 0. && !geom.width.is_settled() && may_limit(geom.width.target, preset)
        {
            // 让行时轮廓已经展开，横向墨迹从解除冻结才起算，按整幅宽度采样。
            let elapsed = start - f64::from(self.held);
            self.migration.width = -preset
                .step(-f64::from(geom.width.target), 0., elapsed, speed)
                .0 as f32;
        }
        self.time = (self.time + dt).min(Self::END);
        self.dt = dt.max((Self::phase(self.time) - start) as f32);
    }

    // 同组换主沿用实帧轮廓，但新单元的横向让行和入场延迟独立计时。
    pub fn change_owner(&mut self) {
        self.held = 0.;
        self.rewind = None;
    }
}

pub(crate) struct Rewind {
    card: [Travel; 4],
    pub migration: [Travel; 2],
    pub shape: Travel,
    pub horizontal: Travel,
    anchor: Travel,
    pub content: Travel,
    pub done: bool,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Travel {
    ratio: f32,
    rate: f32,
}

impl Travel {
    fn new(preset: SpringPreset, start: f64, end: f64, speed: f64) -> Self {
        // 倒回入场延迟内时已到起点，不再对零行程求比值。
        if end <= 1e-6 {
            return Self::default();
        }
        // 用正向求解器采样相邻相位，按行程比例从实帧返回最新目标。
        let previous = 1. + preset.step(-1., 0., start, speed).0;
        let (x, v) = preset.step(-1., 0., end, speed);
        Self {
            ratio: ((1. + x) / previous) as f32,
            // 保存对正向相位的导数，重新展开时从这一帧直接向前积分。
            rate: (v / previous) as f32,
        }
    }

    pub fn apply(self, spring: &mut Spring) {
        let delta = spring.value - spring.target;
        *spring = Spring::with_velocity(
            spring.target + delta * self.ratio,
            spring.target,
            delta * self.rate,
        );
    }

    // 回程墨迹已挂回锚点，但展开时横向让行发生在屏幕坐标系里。
    pub fn migrate(self, s: &mut Spring, before: f32, after: &Spring) {
        let delta = (s.value - s.target) + (before - after.target);
        *s = Spring::with_velocity(
            s.target + (after.target - after.value) + delta * self.ratio,
            s.target,
            delta * self.rate - after.velocity(),
        );
    }
}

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

    pub fn remaining(&self) -> Size {
        Size::new(
            (self.width.target - self.width.value).abs(),
            (self.height.target - self.height.value).abs(),
        )
    }
    pub fn advance(
        &mut self,
        dt: f32,
        shape: SpringPreset,
        position: SpringPreset,
        remaining: Size,
    ) {
        let (x, width) = self.held_x.unwrap_or((self.x.target, self.width.target));
        for (to, center, length) in [
            (x, &mut self.x, remaining.width),
            (self.y.target, &mut self.y, remaining.height),
        ] {
            let mut limits = Limits::DIP;
            if may_limit(length, position) {
                // 尺寸触发限速时，中心若先到会拉断液桥。按位移比例限速，改目标时保留已有速度。
                let shift = (to - center.value).abs();
                limits.max_speed = (limits.max_speed * shift / length)
                    .max(center.velocity().abs())
                    .min(limits.max_speed);
            }
            center.advance_phase(to, dt, position, limits);
        }
        self.width.advance_phase(width, dt, shape, Limits::DIP);
        for s in [&mut self.height, &mut self.radius] {
            s.advance_phase(s.target, dt, shape, Limits::DIP);
        }
    }
    fn targets(&self) -> [f32; 4] {
        [
            self.x.target,
            self.y.target,
            self.width.target,
            self.height.target,
        ]
    }
    pub fn rewind(&mut self, r: &Rewind, expanded: bool) {
        let [x, y, width, height] = if expanded {
            r.card
        } else {
            [r.anchor, r.shape, r.anchor, r.shape]
        };
        x.apply(&mut self.x);
        y.apply(&mut self.y);
        width.apply(&mut self.width);
        height.apply(&mut self.height);
        r.shape.apply(&mut self.radius);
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
