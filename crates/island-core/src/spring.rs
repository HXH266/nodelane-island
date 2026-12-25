use std::f64::consts::{PI, TAU};

const MAX_FRAME_DT: f32 = 0.05;

pub(crate) fn frame_dt(dt: f32) -> f32 {
    if dt > 0. { dt.min(MAX_FRAME_DT) } else { 0. }
}

/// Unit-mass spring parameters from the visual and motion specification.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringPreset {
    /// Natural period in seconds.
    pub response: f64,
    /// Damping ratio. A value of one is critically damped.
    pub damping_fraction: f64,
}

// 预设常量、主题默认值和 Lua 名称共用一份表。只在提交主题时查名字，帧内直接读字段。
macro_rules! presets {
    ($($field:ident: $name:ident($response:literal, $damping:literal)),+ $(,)?) => {
        impl SpringPreset {
            $(pub const $name: Self = Self::new($response, $damping);)+
        }

        #[derive(Clone, Debug)]
        pub struct Springs {
            $(pub $field: SpringPreset,)+
        }

        impl Springs {
            pub(crate) const BUILTIN: Self = Self { $($field: SpringPreset::$name,)+ };

            pub fn named_mut(&mut self, name: &str) -> Option<&mut SpringPreset> {
                match name {
                    $(stringify!($field) => Some(&mut self.$field),)+
                    _ => None,
                }
            }
        }

        impl Default for Springs {
            fn default() -> Self {
                Self::BUILTIN
            }
        }
    };
}

presets! {
    morph_elastic: MORPH_ELASTIC(0.46, 0.74),
    morph_expand: MORPH_EXPAND(0.42, 0.78),
    morph_anchor: MORPH_ANCHOR(0.26, 1.00),
    morph_retarget: MORPH_RETARGET(0.38, 0.82),
    morph_merge: MORPH_MERGE(0.36, 0.86),
    morph_collapse: MORPH_COLLAPSE(0.34, 0.88),
    digit: DIGIT(0.30, 0.90),
    content: CONTENT(0.28, 1.00),
    micro: MICRO(0.22, 0.85),
    menu: MENU(0.20, 1.00),
    focus: FOCUS(0.16, 1.00),
    drag: DRAG(0.10, 1.00),
    hidden_reveal: HIDDEN_REVEAL(0.40, 0.86),
    blur_exit: BLUR_EXIT(0.20, 1.00),
    content_exit: CONTENT_EXIT(0.18, 1.00),
    expand_fadeout: EXPAND_FADEOUT(0.16, 1.00),
    press: PRESS(0.16, 0.90),
    button_press: BUTTON_PRESS(0.14, 0.92),
    idle_pulse: IDLE_PULSE(0.26, 0.65),
    wheel: WHEEL(0.28, 0.85),
    reduced_morph: REDUCED_MORPH(0.12, 1.00),
    reduced_content: REDUCED_CONTENT(0.10, 1.00),
    reduced_micro: REDUCED_MICRO(0.08, 1.00),
}

// 轨道保存形变用途，换主题时可原位续接；两个同参数预设也不能混淆拖动和收窄。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Morph {
    Elastic,
    Expand,
    Anchor,
    Retarget,
    Merge,
    Collapse,
    Drag,
    Content,
}

impl Morph {
    pub fn preset(self, s: &Springs) -> SpringPreset {
        match self {
            Self::Elastic => s.morph_elastic,
            Self::Expand => s.morph_expand,
            Self::Anchor => s.morph_anchor,
            Self::Retarget => s.morph_retarget,
            Self::Merge => s.morph_merge,
            Self::Collapse => s.morph_collapse,
            Self::Drag => s.drag,
            Self::Content => s.content,
        }
    }
}

impl SpringPreset {
    const fn new(response: f64, damping_fraction: f64) -> Self {
        Self {
            response,
            damping_fraction,
        }
    }

    /// 不确定态用无阻尼弹簧在两端平滑折返。按周期直接采样，长期运行也不累积振幅误差。
    pub(crate) fn sweep(phase: f64) -> f32 {
        (0.5 + Self::new(1., 0.).sample(-0.5, 0., phase).0) as f32
    }

    fn frequency(self) -> f64 {
        let ratio = self.damping_fraction;
        TAU / self.response * ((1.0 - ratio) * (1.0 + ratio)).abs().sqrt()
    }

    /// Displacement from target and its derivative after t seconds of free motion.
    fn sample(self, x: f64, v: f64, t: f64) -> (f64, f64) {
        let omega = TAU / self.response;
        let decay = self.damping_fraction * omega;
        let (c, s) = if self.damping_fraction > 1.0 {
            let b = self.frequency();
            // Use two decaying modes so cosh(b*t) cannot overflow at high damping.
            let slow = (-(omega * omega / (decay + b)) * t).exp();
            let difference = -(-2.0 * b * t).exp_m1();
            (
                slow * (1.0 - 0.5 * difference),
                slow * difference / (2.0 * b),
            )
        } else {
            let envelope = (-decay * t).exp();
            if self.damping_fraction == 1.0 {
                (envelope, envelope * t)
            } else {
                let b = self.frequency();
                let (sin, cos) = (b * t).sin_cos();
                (envelope * cos, envelope * sin / b)
            }
        };
        (
            x * c + (v + decay * x) * s,
            v * c - (omega * omega * x + decay * v) * s,
        )
    }

    pub(crate) fn step(self, x: f64, v: f64, dt: f64, limit: f64) -> (f64, f64) {
        let omega = TAU / self.response;
        let ratio = self.damping_fraction;
        let acceleration = -omega * (omega * x + 2.0 * ratio * v);
        // Mechanical energy bounds every future speed, even between samples.
        if (omega * x).powi(2) + v * v <= limit * limit || acceleration == 0.0 {
            return self.sample(x, v, dt);
        }

        // Velocity is monotone up to the first acceleration zero. Later peaks can only decay.
        let b = self.frequency();
        let denominator = omega * (omega * v + ratio * acceleration);
        let extremum = if ratio < 1.0 {
            (acceleration * b).atan2(denominator).rem_euclid(PI) / b
        } else if ratio == 1.0 {
            acceleration / denominator
        } else {
            (acceleration * b / denominator).atanh() / b
        };
        let end = if extremum > 0.0 && extremum < dt {
            extremum
        } else {
            dt
        };
        let peak = self.sample(x, v, end);
        if peak.1.abs() <= limit {
            return if end == dt {
                peak
            } else {
                self.sample(x, v, dt)
            };
        }

        let speed = limit.copysign(peak.1);
        let mut hit = 0.0;
        if v != speed {
            let mut lo = 0.0;
            hit = end;
            for _ in 0..24 {
                let mid = (lo + hit) * 0.5;
                if self.sample(x, v, mid).1.abs() > limit {
                    hit = mid;
                } else {
                    lo = mid;
                }
            }
        }
        let (at_limit, _) = self.sample(x, v, hit);
        // Stay at the speed limit until the restoring force starts to decelerate it.
        let release = -2.0 * ratio * speed / omega;
        let hold = ((release - at_limit) / speed).clamp(0.0, dt - hit);
        self.sample(at_limit + speed * hold, speed, dt - hit - hold)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub(crate) displacement: f32,
    pub(crate) speed: f32,
    pub(crate) max_speed: f32,
    pub(crate) max_frame_dt: f32,
}

impl Limits {
    pub const DIP: Self = Self {
        displacement: 0.05,
        speed: 0.5,
        max_speed: 4000.0,
        max_frame_dt: MAX_FRAME_DT,
    };
    pub const NORMALIZED: Self = Self {
        displacement: 0.001,
        speed: 0.01,
        max_speed: 15.0,
        max_frame_dt: MAX_FRAME_DT,
    };

    pub(crate) fn with_motion(self, max_speed: f32, motion_scale: f32) -> Self {
        // 主题用 0 取消限速。精度检查和采样必须用同一时间轴，极慢倍率会同时缩短可走行程。
        Self {
            max_speed: if max_speed == 0. {
                f32::INFINITY
            } else {
                max_speed
            },
            max_frame_dt: MAX_FRAME_DT * motion_scale,
            ..self
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spring {
    pub value: f32,
    pub target: f32,
    velocity: f32,
    // 慢弹簧在远端显示器上可能每帧都舍入到原坐标；累计首次停滞后的尾差，确保最终停帧。
    remainder: f32,
}

impl Spring {
    pub const fn new(value: f32) -> Self {
        Self {
            value,
            target: value,
            velocity: 0.0,
            remainder: 0.,
        }
    }

    pub const fn with_velocity(value: f32, target: f32, velocity: f32) -> Self {
        Self {
            value,
            target,
            velocity,
            remainder: 0.,
        }
    }

    pub const fn velocity(&self) -> f32 {
        self.velocity
    }

    pub fn snap(&mut self, value: f32) {
        *self = Self::new(value);
    }

    pub fn is_settled(&self) -> bool {
        self.value == self.target && self.velocity == 0.0
    }

    pub fn advance(&mut self, dt: f32, preset: SpringPreset, limits: Limits) {
        self.advance_towards(self.target, dt, preset, limits);
    }

    pub fn advance_towards(&mut self, target: f32, dt: f32, preset: SpringPreset, limits: Limits) {
        self.advance_phase(target, frame_dt(dt), preset, limits);
    }

    // Stage 已对真实帧间隔限幅；再限幅会把主题的最高速度绑定到屏幕刷新率。
    pub(crate) fn advance_scaled(&mut self, dt: f32, preset: SpringPreset, limits: Limits) {
        self.advance_phase(self.target, dt, preset, limits);
    }

    // 展开时间轴先钳制真实帧间隔，再换算弹簧相位。重复钳制相位会让低刷新率下的回程错拍。
    pub(crate) fn advance_phase(
        &mut self,
        target: f32,
        dt: f32,
        preset: SpringPreset,
        limits: Limits,
    ) {
        if (self.value == target && self.velocity == 0.) || dt <= 0.0 {
            return;
        }
        // 入场首帧可能只剩极短的一段。连完整帧都无法扣减周期或剩余行程时才收尾，
        // 不按屏幕绝对坐标判定，普通慢速仍能靠尾差累积。
        let frame = dt.max(limits.max_frame_dt);
        let period = preset.response as f32;
        let remaining = (self.value - target).abs();
        if period - frame == period || remaining - limits.max_speed * frame == remaining {
            *self = Self::with_velocity(target, self.target, 0.);
            return;
        }
        let (offset, velocity) = preset.step(
            f64::from(self.value) - f64::from(target) + f64::from(self.remainder),
            f64::from(self.velocity.clamp(-limits.max_speed, limits.max_speed)),
            f64::from(dt),
            f64::from(limits.max_speed),
        );
        if offset.abs() < f64::from(limits.displacement) && velocity.abs() < f64::from(limits.speed)
        {
            self.value = target;
            self.velocity = 0.0;
            self.remainder = 0.;
        } else {
            let next = f64::from(target) + offset;
            if self.remainder != 0. || next as f32 == self.value {
                self.remainder = (next - f64::from(next as f32)) as f32;
            }
            self.value = next as f32;
            self.velocity = velocity as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} vs {expected}");
    }

    #[test]
    fn named_presets_match_the_specified_period_and_damping_ratio() {
        for (preset, response, damping) in [
            (SpringPreset::MORPH_ELASTIC, 0.46, 0.74),
            (SpringPreset::MORPH_EXPAND, 0.42, 0.78),
            (SpringPreset::MORPH_ANCHOR, 0.26, 1.00),
            (SpringPreset::MORPH_RETARGET, 0.38, 0.82),
            (SpringPreset::MORPH_MERGE, 0.36, 0.86),
            (SpringPreset::MORPH_COLLAPSE, 0.34, 0.88),
            (SpringPreset::DIGIT, 0.30, 0.90),
            (SpringPreset::CONTENT, 0.28, 1.00),
            (SpringPreset::MICRO, 0.22, 0.85),
            (SpringPreset::MENU, 0.20, 1.00),
            (SpringPreset::FOCUS, 0.16, 1.00),
            (SpringPreset::DRAG, 0.10, 1.00),
            (SpringPreset::HIDDEN_REVEAL, 0.40, 0.86),
            (SpringPreset::BLUR_EXIT, 0.20, 1.00),
            (SpringPreset::CONTENT_EXIT, 0.18, 1.00),
            (SpringPreset::EXPAND_FADEOUT, 0.16, 1.00),
            (SpringPreset::PRESS, 0.16, 0.90),
            (SpringPreset::BUTTON_PRESS, 0.14, 0.92),
            (SpringPreset::IDLE_PULSE, 0.26, 0.65),
            (SpringPreset::WHEEL, 0.28, 0.85),
            (SpringPreset::REDUCED_MORPH, 0.12, 1.00),
            (SpringPreset::REDUCED_CONTENT, 0.10, 1.00),
            (SpringPreset::REDUCED_MICRO, 0.08, 1.00),
        ] {
            assert_eq!(
                (preset.response, preset.damping_fraction),
                (response, damping)
            );
        }
    }

    #[test]
    fn closed_forms_match_known_position_and_velocity_in_all_three_regimes() {
        let t = 0.8_f64;
        let check = |damping, time, position, velocity| {
            let (x, v) = SpringPreset::new(TAU, damping).sample(1.0, 0.0, time);
            near(x, position);
            near(v, velocity);
        };
        check(0.0, PI * 0.5, 0.0, -1.0);
        let period = TAU / 0.75_f64.sqrt();
        check(0.5, period, (-0.5 * period).exp(), 0.0);
        check(1.0, t, (1.0 + t) * (-t).exp(), -t * (-t).exp());
        let slow = (-0.5 * t).exp();
        let fast = (-2.0 * t).exp();
        check(
            1.25,
            t,
            (4.0 * slow - fast) / 3.0,
            2.0 * (fast - slow) / 3.0,
        );
    }

    #[test]
    fn critical_limit_is_continuous_and_large_overdamping_stays_finite() {
        let critical = SpringPreset::new(0.42, 1.0).sample(-3.0, 4.0, 0.035);
        for damping in [1.0 - 1e-12, 1.0 + 1e-12] {
            let (x, v) = SpringPreset::new(0.42, damping).sample(-3.0, 4.0, 0.035);
            near(x, critical.0);
            near(v, critical.1);
        }
        let (x, v) = SpringPreset::new(0.12, 1e5).sample(1.0, 0.0, 0.05);
        assert!(x > 0.0 && x < 1.0);
        assert!(v.is_finite() && v < 0.0);
    }

    #[test]
    fn retarget_and_preset_change_preserve_position_and_velocity() {
        let mut spring = Spring::new(34.0);
        spring.target = 144.0;
        spring.advance(0.03, SpringPreset::MORPH_EXPAND, Limits::DIP);
        let (x, v) = (spring.value, spring.velocity);
        assert!(v > 0.0);
        spring.target = 34.0;
        assert_eq!((spring.value, spring.velocity), (x, v));
        let dt = 0.001_f32;
        let expected =
            SpringPreset::MORPH_COLLAPSE.sample(f64::from(x) - 34.0, f64::from(v), f64::from(dt));
        spring.advance(dt, SpringPreset::MORPH_COLLAPSE, Limits::DIP);
        assert_eq!(spring.value, (34.0 + expected.0) as f32);
        assert_eq!(spring.velocity, expected.1 as f32);
        assert!(spring.value > x);
    }

    #[test]
    fn stalled_frame_advances_only_50ms_and_invalid_time_does_not_move() {
        let step = |dt| {
            let mut spring = Spring::new(0.0);
            spring.target = 100.0;
            spring.advance(dt, SpringPreset::MORPH_EXPAND, Limits::DIP);
            (spring.value, spring.velocity)
        };
        for dt in [-1.0, 0.0, f32::NAN] {
            assert_eq!(step(dt), (0.0, 0.0));
        }
        assert_eq!(step(3600.0), step(0.05));
        assert_eq!(step(f32::INFINITY), step(0.05));
        assert!(step(0.05).0 > step(0.025).0);
    }

    #[test]
    fn speed_limits_bound_both_displacement_and_velocity_in_either_direction() {
        for (limits, target) in [(Limits::DIP, 10_000.0), (Limits::NORMALIZED, 10.0)] {
            for sign in [-1.0, 1.0] {
                let mut spring = Spring::new(0.0);
                spring.target = sign * target;
                let dt = 0.025;
                spring.advance(dt, SpringPreset::REDUCED_MORPH, limits);
                assert_eq!(spring.velocity, sign * limits.max_speed);
                assert!(spring.value.abs() <= limits.max_speed * dt);
                let previous = spring.value;
                spring.advance(dt, SpringPreset::REDUCED_MORPH, limits);
                assert!((spring.value - previous - sign * limits.max_speed * dt).abs() < 0.0001);
            }
        }
    }

    #[test]
    fn a_speed_peak_between_frames_gives_the_same_motion_as_short_steps() {
        for damping in [0.85, 1.0, 1.25] {
            let preset = SpringPreset::new(0.08, damping);
            let whole = preset.step(-1.0, 0.0, 0.05, 15.0);
            let mut split = (-1.0, 0.0);
            for _ in 0..12 {
                split = preset.step(split.0, split.1, 0.05 / 12.0, 15.0);
            }
            assert!((whole.0 - split.0).abs() < 1e-7);
            assert!((whole.1 - split.1).abs() < 1e-6);
            assert!(whole.0 < 0.0 && whole.1 <= 15.0);
        }
    }

    #[test]
    fn slow_theme_settles_even_when_a_single_step_rounds_to_the_same_dip() {
        let mut spring = Spring::new(8192.);
        spring.target += 0.25;
        for _ in 0..1800 {
            spring.advance(1. / 240., SpringPreset::new(2., 4.), Limits::DIP);
        }
        assert!(spring.is_settled());
    }

    #[test]
    fn slow_limit_accumulates_subpixel_steps_even_after_a_short_entry_frame() {
        let mut spring = Spring::new(8192.);
        spring.target += 0.25;
        let limits = Limits::DIP.with_motion(0.01, 1.);
        spring.advance(1e-9, SpringPreset::MICRO, limits);
        assert_eq!(spring.value, 8192.);
        for _ in 0..100 {
            spring.advance(0.01, SpringPreset::MICRO, limits);
        }
        assert_eq!(spring.value, 8192.01);
        assert_eq!(spring.velocity(), 0.01);
    }

    #[test]
    fn sleep_requires_both_strict_thresholds_and_snaps_exactly_once() {
        for limits in [Limits::DIP, Limits::NORMALIZED] {
            for (position, velocity, sleeps) in [
                (0.9, 0.9, true),
                (1.0, 0.0, false),
                (0.0, 1.0, false),
                (1.1, 0.9, false),
                (0.9, 1.1, false),
            ] {
                let mut spring = Spring::with_velocity(
                    -position * limits.displacement,
                    0.,
                    velocity * limits.speed,
                );
                spring.advance(f32::MIN_POSITIVE, SpringPreset::MORPH_EXPAND, limits);
                assert_eq!(spring.is_settled(), sleeps);
                if sleeps {
                    spring.advance(0.05, SpringPreset::MORPH_EXPAND, limits);
                    assert_eq!((spring.value, spring.velocity), (0.0, 0.0));
                }
            }
        }
    }
}
