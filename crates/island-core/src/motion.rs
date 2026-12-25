use crate::{
    SpringPreset,
    geometry::Point,
    scene::{Anchor, Body, Presence},
    spring::{Limits, Morph, Spring, Springs},
    theme::Theme,
    view::{Rect, Size},
};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Transitions {
    pub max_speed_dip: f32,
    pub max_speed_normalized: f32,
    pub expand_tail_start: f32,
    pub expand_tail: f32,
    pub collapse_speed: f32,
    pub expanded_delay_ms: f32,
    pub activity_delay_ms: f32,
    pub blur_delay_ms: f32,
    pub idle_delay_ms: f32,
    pub spinner_period_ms: f32,
    pub sweep_period_ms: f32,
    pub expanded_scale: f32,
    pub activity_scale: f32,
    pub activity_exit_scale: f32,
    pub fade_scale: f32,
    pub blur_scale: f32,
    pub activity_blur: f32,
    pub activity_exit_blur: f32,
    pub blur: f32,
}

impl Transitions {
    const BUILTIN: Self = Self {
        max_speed_dip: Limits::DIP.max_speed,
        max_speed_normalized: Limits::NORMALIZED.max_speed,
        expand_tail_start: 250. / 420.,
        expand_tail: 18.,
        collapse_speed: 1.,
        expanded_delay_ms: 50.,
        activity_delay_ms: 60.,
        blur_delay_ms: 40.,
        idle_delay_ms: 20.,
        spinner_period_ms: 1200.,
        sweep_period_ms: 1600.,
        expanded_scale: 0.86,
        activity_scale: 0.88,
        activity_exit_scale: 0.90,
        fade_scale: 0.86,
        blur_scale: 0.94,
        activity_blur: 6.,
        activity_exit_blur: 4.,
        blur: 6.,
    };
}

impl Default for Transitions {
    fn default() -> Self {
        Self::BUILTIN
    }
}

pub(crate) struct Motion<'a> {
    pub springs: &'a Springs,
    pub transitions: &'a Transitions,
    pub dip: Limits,
    pub normalized: Limits,
    pub micro: SpringPreset,
    pub press: SpringPreset,
    pub speed: f32,
    pub reduced: bool,
}

impl<'a> Motion<'a> {
    pub fn new(theme: Option<&'a Theme>, reduced: bool) -> Self {
        let springs = theme.map_or(&Springs::BUILTIN, |t| &t.springs);
        let transitions = theme.map_or(&Transitions::BUILTIN, |t| &t.transitions);
        let speed = theme.and_then(|t| t.motion_scale).unwrap_or(1.);
        Self {
            springs,
            transitions,
            dip: Limits::DIP.with_motion(transitions.max_speed_dip, speed),
            normalized: Limits::NORMALIZED.with_motion(transitions.max_speed_normalized, speed),
            micro: theme.and_then(|t| t.micro).unwrap_or(springs.micro),
            press: theme.and_then(|t| t.press).unwrap_or(springs.press),
            speed,
            reduced,
        }
    }

    // 单次唤醒用真实时间；跨过期限的首帧只积分期限后的动效时间。
    pub fn deadline(&self, now: Duration, ms: f32) -> Option<Duration> {
        (ms > 0.).then(|| {
            let wait = Duration::try_from_secs_f64(f64::from(ms) / 1000. / f64::from(self.speed))
                .unwrap_or(Duration::MAX);
            now.saturating_add(wait)
        })
    }

    pub fn elapsed_ms(&self, now: Duration, at: Duration, delay: f32) -> f32 {
        (delay - at.saturating_sub(now).as_secs_f32() * self.speed * 1000.).max(0.)
    }

    pub fn period(&self) -> f32 {
        self.springs.morph_expand.response as f32
    }

    pub fn entry_in_period(&self) -> bool {
        // 周期外的正文按自己的期限唤醒，不依赖轮廓是否仍在运动。
        self.transitions.expanded_delay_ms / 1000. < self.period()
    }

    fn phase(&self, time: f32) -> f64 {
        // 将内置的 250 ms 原速段和二次加速尾段按新周期等比伸缩。
        let period = f64::from(self.period());
        let t = f64::from(time);
        // 限速使行程超过一个周期时，超出部分按原速推进，倒放也沿用这段相位。
        let tail = (t.min(period) - period * f64::from(self.transitions.expand_tail_start)).max(0.);
        t + f64::from(self.transitions.expand_tail) * tail * tail * 0.42 / period
    }
}

// 从静止起步的速度上界为 ω·行程，达不到上限时直接沿用原弹簧。
fn may_limit(length: f32, preset: SpringPreset, dip: Limits) -> bool {
    length * std::f32::consts::TAU > dip.max_speed * preset.response as f32
}

/// 展开和收起共用一条时间轴。记录实际走过的时间和迁移让行，反向不保存帧或旧视图。
pub(crate) struct Expansion {
    pub anchor: Anchor,
    pub departing: Option<AxisTransform>,
    narrow: bool,
    pub dt: f32,
    pub entry_dt: Option<f32>,
    pub rewind: Option<Rewind>,
    pub time: f32,
    held: f32,
    pub migration: Size,
    expanded_width: f32,
    exponent: f32,
}

impl Expansion {
    pub fn new(anchor: Anchor, narrow: bool) -> Self {
        Self {
            anchor,
            departing: None,
            narrow,
            dt: 0.,
            entry_dt: None,
            rewind: None,
            time: 0.,
            held: 0.,
            migration: Size::default(),
            expanded_width: 0.,
            exponent: 2.,
        }
    }

    pub fn retime(&mut self, old: &Motion<'_>, new: &Motion<'_>) {
        let ratio = f64::from(new.period()) / f64::from(old.period());
        let extra = (self.time - old.period()).max(0.);
        self.time = (f64::from(self.time.min(old.period())) * ratio) as f32 + extra;
        self.held = (f64::from(self.held) * ratio).min(new.phase(self.time)) as f32;
    }

    fn shape_settled(card: &Body) -> bool {
        card.geom.settled() && card.exponent.is_settled() && card.shadow.is_settled()
    }

    pub fn begin_close(&mut self, card: &Body, style: &Motion<'_>, settled: bool) {
        self.expanded_width = card.geom.width.target;
        self.exponent = card.exponent.target;
        // 轮廓和正文都可能提前静止。此时从完整周期倒放，不为补时唤醒宿主。
        if settled && Self::shape_settled(card) {
            self.time = self.time.max(style.period());
        }
    }

    pub fn advance(&mut self, dt: f32, card: &Body, style: &Motion<'_>) {
        let geom = &card.geom;
        let start = style.phase(self.time);
        let preset = style.springs.morph_expand;
        let delay = style
            .entry_in_period()
            .then(|| style.phase(style.transitions.expanded_delay_ms / 1000.));
        let speed = f64::from(style.dip.max_speed);
        if card.presence == Presence::Retiring {
            let next = self.time - dt * style.transitions.collapse_speed;
            // 正步长若被舍入吞掉，直接走末帧交还槽位。交接期限刚过时可能只剩几纳秒，
            // 等下一帧再判断停滞，零步长仍暂停。
            let stalled = next == self.time && card.wait_shape.is_none();
            self.time = if dt > 0. && (next < 1e-6 || stalled) {
                0.
            } else {
                next
            };
            let end = style.phase(self.time);
            let held = f64::from(self.held);
            let shape = ReturnCurve::new(preset, start, end, style.dip);
            let horizontal = if self.held == 0. {
                shape
            } else {
                ReturnCurve::new(preset, start - held, end - held, style.dip)
            };
            // 以整段行程换算限速，途中收起仍沿原路。中心与同轴尺寸共享较慢的进度。
            let mut card = [shape.travel; 4];
            for (center, extent) in [(0, 2), (1, 3)] {
                card[extent] = shape.for_distance(geom.distance[extent]);
                card[center] = if geom.distance[center] > geom.distance[extent] {
                    shape.for_distance(geom.distance[center])
                } else {
                    card[extent]
                };
            }
            let migration_x = if self.held == 0. {
                card[0]
            } else {
                horizontal.for_distance(self.expanded_width)
            };
            self.dt = dt;
            self.rewind = Some(Rewind {
                card,
                shape,
                horizontal,
                migration: [migration_x, card[1]],
                anchor: if self.narrow {
                    ReturnCurve::new(
                        style.springs.morph_anchor,
                        start - held,
                        end - held,
                        style.dip,
                    )
                } else {
                    horizontal
                },
                content: delay.map(|delay| {
                    ReturnCurve::new(
                        style.springs.content,
                        start - delay,
                        end - delay,
                        style.normalized,
                    )
                }),
                exponent: self.exponent,
                normalized: ReturnCurve::new(preset, start, end, style.normalized),
                done: self.time == 0.,
            });
            // 倒回让行区后再展开，只续走尚未经过的等待时间。
            self.held = self.held.min(end as f32);
            return;
        }
        self.rewind = None;
        let elapsed = self.time + dt;
        // 只记录首轮形变实际走过的时间；静止后的指示器、重排等不能拖长回程。
        let moving =
            elapsed > style.period() && card.shape == Morph::Expand && !Self::shape_settled(card);
        self.time = if moving {
            elapsed
        } else {
            elapsed.min(self.time.max(style.period()))
        };
        let end = style.phase(self.time);
        let extra = (elapsed - self.time).max(0.);
        self.dt = dt.max((end - start) as f32 + extra);
        self.entry_dt = delay
            .filter(|&delay| end >= delay)
            .map(|delay| (end - start.max(delay)) as f32 + extra);
        // 在推进轮廓之前取同一帧的剩余行程，迁移墨迹也要和轮廓同步限速。
        self.migration = geom.remaining();
        if self.departing.is_some() {
            self.held = (self.held + self.dt).min(end as f32);
        } else if self.held > 0.
            && !geom.width.is_settled()
            && may_limit(geom.width.target, preset, style.dip)
        {
            // 让行时轮廓已经展开，横向墨迹从解除冻结才起算，按整幅宽度采样。
            // 相位是双精度，记录让行时的单精度舍入可能让差值略小于零。
            let elapsed = (start - f64::from(self.held)).max(0.);
            self.migration.width = -preset
                .step(-f64::from(geom.width.target), 0., elapsed, speed)
                .0 as f32;
        }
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
    pub shape: ReturnCurve,
    pub horizontal: ReturnCurve,
    anchor: ReturnCurve,
    pub content: Option<ReturnCurve>,
    pub exponent: f32,
    pub normalized: ReturnCurve,
    pub done: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct ReturnCurve {
    preset: SpringPreset,
    start: f64,
    end: f64,
    speed: f64,
    travel: Travel,
    unit: Travel,
}

impl ReturnCurve {
    fn new(preset: SpringPreset, start: f64, end: f64, limits: Limits) -> Self {
        let travel = Travel::new(preset, start, end, f64::INFINITY);
        let speed = f64::from(limits.max_speed);
        Self {
            preset,
            start,
            end,
            speed,
            travel,
            // 通常所有图元都是 0 ↔ 1 的完整淡入，只需求解一次限速点。
            unit: if std::f64::consts::TAU > speed * preset.response {
                Travel::new(preset, start, end, speed)
            } else {
                travel
            },
        }
    }

    fn for_distance(&self, distance: f32) -> Travel {
        // 几何、透明度与缩放可能分别触发限速，按各自完整行程复用正向速度上限。
        let speed = self.speed;
        let distance = f64::from(distance.abs());
        if distance == 1. {
            self.unit
        } else if distance * std::f64::consts::TAU > speed * self.preset.response {
            Travel::new(self.preset, self.start, self.end, speed / distance)
        } else {
            self.travel
        }
    }

    pub fn apply(&self, spring: &mut Spring, distance: f32) {
        self.for_distance(distance).apply(spring);
    }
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
        // 极低限速或极长周期下，采样位移可能仍舍入为零。
        if previous == 0. {
            return Self::default();
        }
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
    // 中途收起时实帧只走过部分路程，倒放需要两端目标之间的完整距离。
    pub distance: [f32; 5],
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
            distance: [0.; 5],
            held_x: None,
        }
    }
    pub fn target(&mut self, rect: Rect, radius: f32) {
        self.target_at(rect, radius, None);
    }
    pub fn target_at(&mut self, rect: Rect, radius: f32, pivot: Option<Point>) {
        let center = pivot.unwrap_or_else(|| rect.midpoint());
        for (distance, (spring, target)) in self.distance.iter_mut().zip([
            (&mut self.x, center.x),
            (&mut self.y, center.y),
            (&mut self.width, rect.width),
            (&mut self.height, rect.height),
            (&mut self.radius, radius),
        ]) {
            if spring.target != target {
                *distance = (spring.target - target).abs();
                spring.target = target;
            }
        }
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
        dip: Limits,
    ) {
        let (x, width) = self.held_x.unwrap_or((self.x.target, self.width.target));
        for (to, center, length) in [
            (x, &mut self.x, remaining.width),
            (self.y.target, &mut self.y, remaining.height),
        ] {
            let mut limits = dip;
            if may_limit(length, position, dip) {
                // 尺寸触发限速时，中心若先到会拉断液桥。按位移比例限速，改目标时保留已有速度。
                let shift = (to - center.value).abs();
                limits.max_speed = (limits.max_speed * shift / length)
                    .max(center.velocity().abs())
                    .min(limits.max_speed);
            }
            center.advance_phase(to, dt, position, limits);
        }
        self.width.advance_phase(width, dt, shape, dip);
        for s in [&mut self.height, &mut self.radius] {
            s.advance_phase(s.target, dt, shape, dip);
        }
    }
    pub fn rewind(&mut self, r: &Rewind, expanded: bool) {
        let [x, y, width, height] = if expanded {
            r.card
        } else {
            [
                r.anchor.for_distance(self.distance[0]),
                r.shape.for_distance(self.distance[1]),
                r.anchor.for_distance(self.distance[2]),
                r.shape.for_distance(self.distance[3]),
            ]
        };
        x.apply(&mut self.x);
        y.apply(&mut self.y);
        width.apply(&mut self.width);
        height.apply(&mut self.height);
        r.shape.apply(&mut self.radius, self.distance[4]);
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
