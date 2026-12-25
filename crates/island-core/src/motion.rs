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
        // 限速使行程超过一个周期时，超出部分按原速推进。
        let tail = (t.min(period) - period * f64::from(self.transitions.expand_tail_start)).max(0.);
        t + f64::from(self.transitions.expand_tail) * tail * tail * 0.42 / period
    }
}

// 从静止起步的速度上界为 ω·行程，达不到上限时直接沿用原弹簧。
fn may_limit(length: f32, preset: SpringPreset, dip: Limits) -> bool {
    length * std::f32::consts::TAU > dip.max_speed * preset.response as f32
}

/// 同一锚点的轮廓与迁移共用步长。收起从实帧续接，主题仍能读取递减的展开时间。
pub(crate) struct Expansion {
    pub anchor: Anchor,
    pub departing: Option<AxisTransform>,
    pub dt: f32,
    pub entry_dt: Option<f32>,
    pub closing: Option<f32>,
    pub time: f32,
    held: f32,
    pub migration: Size,
}

impl Expansion {
    pub fn new(anchor: Anchor) -> Self {
        Self {
            anchor,
            departing: None,
            dt: 0.,
            entry_dt: None,
            closing: None,
            time: 0.,
            held: 0.,
            migration: Size::default(),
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

    pub fn advance(&mut self, dt: f32, card: &Body, style: &Motion<'_>) {
        let geom = &card.geom;
        self.migration = geom.remaining();
        if card.presence == Presence::Retiring {
            // 直接向槽位积分，不重播展开尾段的静止、回弹和横向让行。
            let speed = style.transitions.collapse_speed;
            // 按完整帧判断极慢倍率，避免高刷或交接短帧误回退。双重加速也须给弹簧有限步长。
            let step = if style.period() - style.dip.max_frame_dt * speed == style.period() {
                dt
            } else {
                (dt * speed).min(f32::MAX)
            };
            self.time = (self.time - step).max(0.);
            // 与展开共用尾段加速，从收起首帧独立计时，半途折返也不跳过起步段。
            let start = self.closing.unwrap_or_default();
            let end = (start + step).min(f32::MAX);
            self.dt = step
                .max((style.phase(end) - style.phase(start)) as f32)
                .min(f32::MAX);
            self.closing = Some(end.min(style.period()));
            self.held = 0.;
            self.entry_dt = None;
            return;
        }
        self.closing = None;
        let start = style.phase(self.time);
        let preset = style.springs.morph_expand;
        let delay = style
            .entry_in_period()
            .then(|| style.phase(style.transitions.expanded_delay_ms / 1000.));
        let speed = f64::from(style.dip.max_speed);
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
        self.closing = None;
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
