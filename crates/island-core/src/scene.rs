//! Animated Blob contours and their bounded SDF clusters.
use crate::{
    arbiter::{Decision, Owner},
    geometry::*,
    motion::{BoxMotion, Expansion, Motion, translated},
    spring::{Morph, Spring},
    view::{Color, Rect, Size},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Anchor {
    Dock,
    /// 更多的临时行不属于 Placement。父锚点为 Dock 时组号为空。
    More(Option<GroupId>, u8),
    Detached(GroupId),
}

impl Anchor {
    pub const fn parent(self) -> Self {
        match self {
            Self::More(None, _) => Self::Dock,
            Self::More(Some(id), _) => Self::Detached(id),
            _ => self,
        }
    }

    pub const fn row(self, index: u8) -> Self {
        let group = match self {
            Self::Dock => None,
            Self::Detached(id) => Some(id),
            Self::More(group, _) => group,
        };
        Self::More(group, index)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlobId {
    Anchor(Anchor),
    Expanded(Anchor),
}
/// Runtime identity of a capsule, independent of the lifetime or order of its Activities.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GroupId(pub(crate) u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegmentKind {
    Compact,
    Minimal,
    Overflow(usize),
    Selector,
}

#[derive(Clone, Copy, Debug)]
pub struct Segment<'a> {
    pub owner: &'a Owner,
    pub kind: SegmentKind,
    pub rect: Rect,
    pub scale: f32,
    pub surface_alpha: f32,
}

/// The host menu in screen DIP. Scale both the surface and its rows about the
/// center of the unscaled bounds. Labels live for the duration of the menu.
#[derive(Clone, Copy, Debug)]
pub struct MenuSnapshot<'a> {
    pub bounds: Rect,
    pub radius: f32,
    pub padding: f32,
    pub row_height: f32,
    pub scale: f32,
    pub opacity: f32,
    pub labels: &'a [std::sync::Arc<str>],
    pub selected: Option<usize>,
    pub pressed: Option<usize>,
}

impl MenuSnapshot<'_> {
    /// 行高亮与面板同心，命中也扣除高亮框外的四角。
    pub fn row_radius(&self) -> f32 {
        (self.radius - self.padding).max(0.)
    }

    pub fn row_rect(&self, index: usize) -> Rect {
        Rect::new(
            self.bounds.x + self.padding,
            self.bounds.y + self.padding + index as f32 * self.row_height,
            (self.bounds.width - 2. * self.padding).max(0.),
            self.row_height,
        )
    }

    /// The exact animated input contour, shared with the native input region.
    pub fn hit_contour(&self) -> Contour {
        Contour::new(
            crate::motion::scaled(self.bounds, self.bounds.midpoint(), self.scale),
            self.radius * self.scale,
            2.,
        )
    }

    pub(crate) fn row_at(&self, point: Point) -> Option<usize> {
        if self.hit_contour().sdf(point) > 0. {
            return None;
        }
        let center = self.bounds.midpoint();
        let x = center.x + (point.x - center.x) / self.scale;
        let y = center.y + (point.y - center.y) / self.scale;
        (0..self.labels.len()).find(|&i| {
            let row = self.row_rect(i);
            x >= row.x
                && x < row.right()
                && y >= row.y
                && y < row.bottom()
                && Contour::new(row, self.row_radius(), 2.).sdf(Point::new(x, y)) <= 0.
        })
    }
}

/// Centerline of the concentric keyboard focus stroke in screen DIP.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FocusRing {
    pub contour: Contour,
    pub monitor: Rect,
    pub taskbar_slot: Option<Rect>,
    /// Whole-Blob contours share that Blob's physical pixel alignment.
    pub outline_of: Option<BlobId>,
    pub color: Color,
    pub width: f32,
    pub opacity: f32,
}

pub(crate) struct SegmentMotion {
    pub owner: Owner,
    pub kind: SegmentKind,
    pub geom: BoxMotion,
    pub feedback: Spring,
    pub scale: Spring,
}

impl BlobId {
    pub fn anchor(&self) -> &Anchor {
        match self {
            Self::Anchor(a) | Self::Expanded(a) => a,
        }
    }
    pub(crate) fn fullscreen_visible(&self, decision: &Decision) -> bool {
        // 全屏时仲裁只保留准许穿透的强提醒；同簇退场中的更多行不能借此露出。
        let anchor = *self.anchor();
        !matches!(anchor, Anchor::More(..))
            && matches!(decision.expanded(anchor), Some(Owner::Alert(_)))
    }
    pub(crate) fn dock(&self) -> bool {
        matches!(self, Self::Anchor(Anchor::Dock))
    }
    pub(crate) fn more(&self) -> bool {
        matches!(self, Self::Anchor(Anchor::More(..)))
    }
    pub(crate) fn moves_with(&self, anchor: Anchor) -> bool {
        *self.anchor() == anchor || self.anchor().parent() == anchor
    }
    pub(crate) fn detached(&self) -> bool {
        matches!(self, Self::Anchor(Anchor::Detached(_)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub offset_y: f32,
    pub sigma: f32,
    pub opacity: f32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadows {
    pub key: Shadow,
    pub contact: Shadow,
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

// 贴角放大后仍须覆盖原轮廓，否则静止指针会反复进出。圆角增长 d 时，两侧余量 x、y
// 需满足 (d-x)² + (d-y)² ≤ d²（负项按零计）；幂次不足 2 时按斜切角保守估算。
fn fit_corners(scale: f32, work: Rect, base: Rect, radius: f32, exponent: f32) -> f32 {
    if scale <= 1. || radius <= 0. {
        return scale;
    }
    let x = (base.x - work.x).min(work.right() - base.right()).max(0.);
    let y = (base.y - work.y).min(work.bottom() - base.bottom()).max(0.);
    if (scale - 1.) * radius <= x + y {
        return scale;
    }
    let extra = if exponent >= 2. {
        (2. * x * y).sqrt()
    } else {
        0.
    };
    scale.min(1. + (x + y + extra) / radius)
}

fn shadows(t: f32) -> Shadows {
    let (a, b, t) = if t <= 1. {
        (
            [2., 4., 0.22, 1., 1., 0.16],
            [4., 7., 0.28, 1., 1.5, 0.20],
            t.max(0.),
        )
    } else {
        (
            [4., 7., 0.28, 1., 1.5, 0.20],
            [12., 16., 0.40, 2., 3., 0.25],
            (t - 1.).min(1.),
        )
    };
    let channel = |i| Shadow {
        offset_y: mix(a[i], b[i], t),
        sigma: mix(a[i + 1], b[i + 1], t),
        opacity: mix(a[i + 2], b[i + 2], t),
    };
    Shadows {
        key: channel(0),
        contact: channel(3),
    }
}

#[derive(Clone, Debug)]
pub struct SceneBlob {
    pub id: BlobId,
    pub owner: Option<Owner>,
    pub contour: Contour,
    /// 自定义外形沿用实时布局框，液桥宽度和吸附阈值仍由原轮廓驱动。
    pub shape: Option<Polygon>,
    /// 仅锚点本体可在这段实测空隙内接收工作区外的输入。
    pub taskbar_slot: Option<Rect>,
    /// 光栅参照（屏幕 DIP）：工作区锚点按支点对齐，其余按水平中心（Dock 取停靠端）和上沿对齐。
    pub raster_x: f32,
    pub raster_y: f32,
    pub opacity: f32,
    pub shadows: Shadows,
    pub stroke: Color,
    /// Top/bottom opacity of the inset stroke.
    pub stroke_alpha: (f32, f32),
    pub interactive: bool,
    /// Changes when local View content needs repainting, independent of Blob translation.
    pub content_revision: u64,
    pub z: (u8, u64),
}

impl SceneBlob {
    /// Blob 自身的实际距离场；包含液桥的命中由 Cluster 统一折叠。
    pub fn sdf(&self, p: Point) -> f32 {
        match &self.shape {
            Some(shape) => shape.sdf(self.contour, p),
            None => self.contour.sdf(p),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Bridge {
    pub target: Option<Anchor>,
    pub connected: bool,
    k: Spring,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Presence {
    Live,
    Absorbed,
    Retiring,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BridgeMotion {
    Resting,
    Stretching,
    Flying,
}

pub(crate) struct Body {
    pub id: BlobId,
    pub owner: Option<Owner>,
    pub geom: BoxMotion,
    // 位置弹簧与内容共用支点。记录从支点到轮廓中心的宽高比例，默认以中心为原点。
    pub center_offset: Point,
    pub shape: Morph,
    pub position: Morph,
    pub exponent: Spring,
    pub scale: Spring,
    pub scale_x: Spring,
    pub outline: Spring,
    pub surface_alpha: Spring,
    pub shadow: Spring,
    pub opacity: Spring,
    pub hidden: Spring,
    /// Dock 簇沿停靠边法向移入，Detached Blob 原地淡入。
    pub reveal_offset: f32,
    pub reveal_side: bool,
    pub taskbar_slot: Option<Rect>,
    pub scale_bounds: Option<Rect>,
    pub nudge: Spring,
    pub pressed: bool,
    pub presence: Presence,
    pub wait_shape: Option<std::time::Duration>,
    pub stroke: Option<Color>,
    pub z: (u8, u64),
    pub bridge_motion: BridgeMotion,
    pub drop_target: bool,
    pub in_expansion: bool,
    pub dirty: bool,
    pub content_revision: u64,
    pub bridge: Bridge,
    pub merge_into: Option<Anchor>,
    pub segments: Vec<SegmentMotion>,
}

impl Body {
    pub fn invalidate_content(&mut self) {
        self.dirty = true;
        self.content_revision = self.content_revision.wrapping_add(1);
    }

    pub fn remove_motion_effects(&mut self) {
        self.scale.snap(1.);
        self.scale_x.snap(1.);
        self.nudge.snap(0.);
        self.bridge.k.snap(0.);
        for segment in &mut self.segments {
            segment.scale.snap(1.);
        }
    }

    pub fn new(id: BlobId, geom: BoxMotion, shadow: f32) -> Self {
        Self {
            id,
            owner: None,
            geom,
            center_offset: Point::default(),
            shape: Morph::Retarget,
            position: Morph::Retarget,
            exponent: Spring::new(2.),
            scale: Spring::new(1.),
            scale_x: Spring::new(1.),
            outline: Spring::new(0.),
            surface_alpha: Spring::new(0.),
            shadow: Spring::new(shadow),
            opacity: Spring::new(1.),
            hidden: Spring::new(1.),
            reveal_offset: 0.,
            reveal_side: false,
            taskbar_slot: None,
            scale_bounds: None,
            nudge: Spring::new(0.),
            pressed: false,
            presence: Presence::Live,
            wait_shape: None,
            stroke: None,
            z: (0, 0),
            bridge_motion: BridgeMotion::Resting,
            drop_target: false,
            in_expansion: false,
            dirty: true,
            content_revision: 0,
            bridge: Bridge::default(),
            merge_into: None,
            segments: Vec::new(),
        }
    }

    fn scale_area(&self) -> Option<(Rect, bool)> {
        match self.taskbar_slot.filter(|r| self.geom.y.target >= r.y) {
            Some(slot) => Some((slot, true)),
            None => self.scale_bounds.map(|work| (work, false)),
        }
    }

    pub fn transform(&self, reduced: bool) -> (Point, f32, f32) {
        let mut center = self.geom.center();
        let visibility = self.hidden.value.clamp(0., 1.);
        let normal = if self.reveal_side {
            &mut center.x
        } else {
            &mut center.y
        };
        *normal -= (1. - visibility) * self.reveal_offset;
        let (scale, pulse) = if reduced {
            (1., 1.)
        } else {
            center.x += self.nudge.value;
            // 欠阻尼按压可越过零。保留弹簧速度，但绘制、命中和逆变换必须共用正倍率。
            let s = self.scale.value.max(f32::EPSILON) * mix(0.88, 1., visibility);
            (s, self.scale_x.value.max(f32::EPSILON))
        };
        let Some((r, taskbar)) = self
            .scale_area()
            .filter(|&(_, taskbar)| taskbar || scale > 1. || pulse > 1.)
        else {
            return (center, scale * pulse, scale);
        };
        // 先扣除横向脉冲再乘倍率，避免极大值相乘溢出。任务栏两轴独立，工作区保持等比。
        let w = self.geom.width.value.max(1.);
        let h = self.geom.height.value.max(1.);
        let x = scale.min(r.width / w / pulse);
        let y = scale.min(r.height / h);
        let (sx, sy) = if taskbar {
            (x * pulse, y)
        } else {
            let fit = fit_corners(
                x.min(y),
                r,
                self.surface_rect(self.geom.rect()),
                self.geom.radius.value,
                self.exponent.value,
            );
            (fit * pulse, fit)
        };
        // 工作区锚定的 Transient 以支点缩放；平移支点，让墨迹、单元和命中一起避让。
        let (w, h) = (w * sx, h * sy);
        let offset = self.center_offset;
        center.x = center
            .x
            .max(r.x + (0.5 - offset.x) * w)
            .min(r.right() - (0.5 + offset.x) * w);
        center.y = center
            .y
            .max(r.y + (0.5 - offset.y) * h)
            .min(r.bottom() - (0.5 + offset.y) * h);
        (center, sx, sy)
    }

    pub fn surface_rect(&self, r: Rect) -> Rect {
        translated(
            r,
            self.center_offset.x * r.width,
            self.center_offset.y * r.height,
        )
    }

    pub fn contour(&self, reduced: bool) -> Contour {
        let (center, sx, sy) = self.transform(reduced);
        let size = Size::new(
            self.geom.width.value.max(0.) * sx,
            self.geom.height.value.max(0.) * sy,
        );
        Contour::new(
            self.surface_rect(Rect::around(center, size)),
            (self.geom.radius.value * sy).max(0.),
            self.exponent.value.max(self.exponent.target.min(2.)),
        )
    }

    pub fn transform_velocity(&self, reduced: bool) -> (Point, f32, f32) {
        let mut v = Point::new(self.geom.x.velocity(), self.geom.y.velocity());
        let rate = if (0. ..=1.).contains(&self.hidden.value) {
            self.hidden.velocity()
        } else {
            0.
        };
        let normal = if self.reveal_side { &mut v.x } else { &mut v.y };
        *normal += self.reveal_offset * rate;
        if reduced {
            return (v, 0., 0.);
        }
        v.x += self.nudge.velocity();
        let reveal = mix(0.88, 1., self.hidden.value.clamp(0., 1.));
        let sy = self.scale.velocity() * reveal + self.scale.value * 0.12 * rate;
        (
            v,
            sy * self.scale_x.value + self.scale.value * reveal * self.scale_x.velocity(),
            sy,
        )
    }

    pub fn axes(&self, reduced: bool) -> [crate::motion::AxisTransform; 2] {
        let (p, sx, sy) = self.transform(reduced);
        let (v, vx, vy) = self.transform_velocity(reduced);
        [(p.x, v.x, sx, vx), (p.y, v.y, sy, vy)].map(|(origin, speed, scale, scale_speed)| {
            crate::motion::AxisTransform {
                origin,
                speed,
                scale,
                scale_speed,
            }
        })
    }

    pub fn snapshot(&self, reduced: bool) -> Option<SceneBlob> {
        let opacity = (self.opacity.value * self.hidden.value).clamp(0., 1.);
        // A reappearing anchor or a retiring reduced-motion migration source
        // can still clip visible ink after its own fill reaches zero.
        let clips_ink = self.opacity.target > 0. || reduced && self.presence == Presence::Retiring;
        if opacity == 0. && (self.hidden.value <= 0. || !clips_ink) {
            return None;
        }
        let hover = self.outline.value.clamp(0., 1.);
        let (stroke, stroke_alpha) = if let Some(accent) = self.stroke {
            let alpha = f32::from(accent.a) / 255.;
            (accent, (0.60 * alpha, 0.30 * alpha))
        } else {
            (
                Color::TEXT_PRIMARY,
                (mix(0.18, 0.24, hover), mix(0.08, 0.12, hover)),
            )
        };
        let contour = self.contour(reduced);
        Some(SceneBlob {
            id: self.id,
            owner: self.owner.clone(),
            contour,
            shape: None,
            taskbar_slot: self.taskbar_slot,
            raster_x: contour.center.x,
            raster_y: contour.rect().y,
            opacity,
            shadows: shadows(self.shadow.value),
            stroke,
            stroke_alpha,
            z: self.z,
            content_revision: self.content_revision,
            interactive: self.presence == Presence::Live && self.hidden.target != 0.,
        })
    }

    pub fn shape_dt(&self, dt: f32, now: std::time::Duration, speed: f32) -> f32 {
        self.wait_shape.map_or(dt, |at| {
            dt.min(now.saturating_sub(at).as_secs_f32() * speed)
        })
    }

    pub fn advance(
        &mut self,
        dt: f32,
        style: &Motion<'_>,
        now: std::time::Duration,
        fading_ink: Option<Rect>,
        motion: Option<&Expansion>,
    ) {
        let reduced = style.reduced;
        let springs = style.springs;
        let expanded = matches!(self.id, BlobId::Expanded(_));
        let rewind = motion.and_then(|m| m.rewind.as_ref());
        let morph_dt = motion.map_or(dt, |m| m.dt);
        let shape = if reduced {
            springs.reduced_morph
        } else {
            self.shape.preset(springs)
        };
        let position = if reduced && self.position != Morph::Drag {
            shape
        } else {
            self.position.preset(springs)
        };
        // 轮廓等待交接或仍在遮盖旧内容时，同步暂停退场淡出。
        let mut retire_dt = 0.;
        if self.wait_shape.is_none_or(|at| at <= now) {
            let shape_dt = self.shape_dt(morph_dt, now, style.speed);
            self.wait_shape = None;
            retire_dt = shape_dt;
            let source = fading_ink.map(|ink| {
                (
                    ink,
                    self.geom,
                    self.exponent,
                    self.contour(true).ink_distance(ink),
                )
            });
            if let Some(r) = rewind {
                self.geom.rewind(r, expanded);
                let distance = r.exponent - self.exponent.target;
                r.normalized.apply(&mut self.exponent, distance);
            } else {
                let remaining = if expanded {
                    self.geom.remaining()
                } else {
                    Size::default()
                };
                self.geom
                    .advance(shape_dt, shape, position, remaining, style.dip);
                self.exponent.advance_phase(
                    self.exponent.target,
                    shape_dt,
                    shape,
                    style.normalized,
                );
            }
            if let Some((ink, geom, exponent, previous)) = source
                && self.contour(true).ink_distance(ink) > previous.max(0.)
            {
                // Keep the last covering contour until the stationary source fades.
                self.geom = geom;
                self.exponent = exponent;
                retire_dt = 0.;
            }
        }
        let micro = if reduced {
            springs.reduced_micro
        } else if self.pressed {
            style.press
        } else {
            style.micro
        };
        for s in &mut self.segments {
            let preset = if reduced {
                springs.reduced_micro
            } else if s.feedback.target == 2. {
                style.press
            } else {
                style.micro
            };
            if !s.geom.settled() || !s.feedback.is_settled() || !s.scale.is_settled() {
                self.content_revision = self.content_revision.wrapping_add(1);
                // 单元坐标相对胶囊中心，须与外框同拍，才能抵消单侧收放时的中心位移。
                if let Some(r) = rewind {
                    s.geom.rewind(r, false);
                } else {
                    s.geom
                        .advance(morph_dt, shape, shape, Size::default(), style.dip);
                }
                s.feedback.advance_scaled(dt, preset, style.normalized);
                // 多单元按压只缩放本单元，两轴都能铺满胶囊后无需继续放大。
                if s.scale.target > 1. {
                    let x = self.geom.width.target / s.geom.width.target.max(1.);
                    let y = self.geom.height.target / s.geom.height.target.max(1.);
                    s.scale.target = s.scale.target.min(x.max(y).max(1.));
                }
                s.scale.advance_scaled(dt, preset, style.normalized);
            }
        }
        if !self.surface_alpha.is_settled() {
            self.content_revision = self.content_revision.wrapping_add(1);
            self.surface_alpha
                .advance_scaled(dt, springs.reduced_micro, style.normalized);
        }
        self.outline.advance_scaled(dt, micro, style.normalized);
        if !reduced {
            // 先缩短弹簧行程，避免极大倍率让速度溢出，或松手、撤销主题后仍需从屏外回程。
            if self.scale.target > 1.
                && let Some((r, taskbar)) = self.scale_area()
            {
                let x = r.width / self.geom.width.target.max(1.);
                let y = r.height / self.geom.height.target.max(1.);
                let limit = if taskbar {
                    x.max(y)
                } else {
                    fit_corners(
                        x.min(y),
                        r,
                        self.surface_rect(self.geom.target_rect()),
                        self.geom.radius.target,
                        self.exponent.target,
                    )
                };
                self.scale.target = self.scale.target.min(limit.max(1.));
            }
            self.scale.advance_scaled(
                dt,
                if self.presence == Presence::Retiring {
                    springs.content
                } else {
                    micro
                },
                style.normalized,
            );
            self.scale_x
                .advance_scaled(dt, springs.idle_pulse, style.normalized);
            self.nudge.advance_scaled(dt, springs.wheel, style.dip);
            if self.scale_x.target > 1. && self.scale_x.value >= self.scale_x.target {
                self.scale_x.target = 1.;
            }
            if self.nudge.target != 0.
                && self.nudge.value * self.nudge.target.signum() >= self.nudge.target.abs()
            {
                self.nudge.target = 0.;
            }
        }
        if let Some(r) = rewind {
            let distance = 2. - self.shadow.target;
            r.normalized.apply(&mut self.shadow, distance);
            if expanded {
                // 展开体从实色槽位生成，回到首帧才交还给胶囊，不叠加透明度动画。
                if r.done {
                    self.opacity.snap(0.);
                }
            } else {
                r.normalized.apply(&mut self.opacity, 1.);
            }
        } else {
            let shadow = if self.bridge_motion == BridgeMotion::Stretching {
                micro
            } else {
                shape
            };
            self.shadow
                .advance_phase(self.shadow.target, morph_dt, shadow, style.normalized);
            let retiring = self.presence == Presence::Retiring;
            let fade = if !reduced && retiring && self.id.detached() {
                springs.content
            } else {
                shape
            };
            let dt = if retiring { retire_dt } else { morph_dt };
            self.opacity
                .advance_phase(self.opacity.target, dt, fade, style.normalized);
        }
        // 退场或被吸收的锚点首次过零即结束，避免回弹后重新成为整簇的光栅参照。
        if self.opacity.target == 0. && self.opacity.value < 0. {
            self.opacity.snap(0.);
        }
        self.hidden.advance_scaled(
            dt,
            if reduced {
                springs.reduced_morph
            } else if self.hidden.target == 0. {
                springs.content
            } else {
                springs.hidden_reveal
            },
            style.normalized,
        );
    }

    pub fn segment<'a>(&self, s: &'a SegmentMotion, reduced: bool) -> Segment<'a> {
        let (center, sx, sy) = self.transform(reduced);
        let r = s.geom.rect();
        let t = s.feedback.value.clamp(0., 2.);
        let hover = f32::from(Color::SURFACE_HOVER.a);
        let pressed = f32::from(Color::SURFACE_PRESSED.a);
        let alpha = if t <= 1. {
            t * hover
        } else {
            mix(hover, pressed, t - 1.)
        };
        Segment {
            owner: &s.owner,
            kind: s.kind,
            rect: Rect::new(
                center.x + r.x * sx,
                center.y + r.y * sy,
                r.width * sx,
                r.height * sy,
            ),
            scale: s.scale.value.max(f32::EPSILON),
            surface_alpha: alpha / 255.
                * self.hidden.value.clamp(0., 1.)
                * self.opacity.value.clamp(0., 1.),
        }
    }

    pub fn settled(&self) -> bool {
        (self.wait_shape.is_some() || self.geom.settled() && self.exponent.is_settled())
            && [
                &self.scale,
                &self.scale_x,
                &self.shadow,
                &self.opacity,
                &self.outline,
                &self.surface_alpha,
                &self.hidden,
                &self.nudge,
            ]
            .into_iter()
            .all(Spring::is_settled)
            && self.bridge.k.is_settled()
            && self
                .segments
                .iter()
                .all(|s| s.geom.settled() && s.scale.is_settled() && s.feedback.is_settled())
    }
}

pub(crate) fn bridges(bodies: &mut [Body], dt: f32, style: &Motion<'_>) {
    let reduced = style.reduced;
    for i in 0..bodies.len() {
        let body = &bodies[i];
        let old = body.bridge;
        if body.bridge_motion == BridgeMotion::Resting && old.target.is_none() {
            continue;
        }
        let moving = body.contour(reduced);
        let closest = (body.bridge_motion != BridgeMotion::Resting)
            .then(|| {
                bodies
                    .iter()
                    .filter(|other| {
                        other.id != body.id
                            && match body.merge_into {
                                Some(a) => {
                                    other.id == BlobId::Anchor(a)
                                        && other.presence != Presence::Retiring
                                }
                                None => other.accepts_drop(),
                            }
                    })
                    .map(|other| {
                        (
                            *other.id.anchor(),
                            contour_gap(moving, other.contour(reduced)),
                        )
                    })
                    .min_by(|(a, ga), (b, gb)| {
                        ga.total_cmp(gb)
                            .then_with(|| (Some(*b) == old.target).cmp(&(Some(*a) == old.target)))
                    })
            })
            .flatten();
        let mut connected = false;
        let mut width = 0.;
        let mut target = old.target;
        if let Some((anchor, gap)) = closest {
            connected = old.target == Some(anchor) && old.connected;
            width = match body.bridge_motion {
                BridgeMotion::Stretching => stretch(gap, &mut connected),
                BridgeMotion::Flying => {
                    connected = if connected {
                        gap < BRIDGE_GAP
                    } else {
                        gap <= BRIDGE_GAP
                    };
                    k_meta(gap) * smoothstep(-24., -8., gap)
                }
                BridgeMotion::Resting => unreachable!(),
            };
            if connected || width > 0. {
                target = Some(anchor);
            }
        }
        let bridge = &mut bodies[i].bridge;
        if target != old.target {
            bridge.k.snap(0.);
        }
        bridge.target = target;
        bridge.connected = connected;
        if reduced {
            bridge.k.snap(0.);
        } else {
            bridge.k.target = width;
            bridge.k.advance_scaled(dt, style.micro, style.dip);
        }
        if !connected && bridge.k.is_settled() && bridge.k.target == 0. {
            bridge.target = None;
        }
    }
}

impl Body {
    pub fn accepts_drop(&self) -> bool {
        self.drop_target && self.presence == Presence::Live
    }
}

pub const MAX_CLUSTER_BLOBS: usize = 8;
#[derive(Clone, Copy, Debug, Default)]
pub struct Coupling {
    /// Local slots in Cluster::blobs(), in paint order.
    pub a: u8,
    pub b: u8,
    pub k: f32,
}

#[derive(Debug, Clone)]
pub struct Cluster {
    anchor: Anchor,
    pub bounds: Rect,
    pub taskbar_top: Option<f32>,
    /// 形变期间覆盖当前与目标轮廓的画布范围，含出血，不参与命中。
    pub morph_bounds: Option<Rect>,
    /// Geometry and offscreen content have no active springs in this cluster.
    pub settled: bool,
    /// 簇内各 Blob 的光栅参照已落位，可吸附物理像素。
    pub raster_stable: bool,
    /// Submit this cluster on this frame, including the final settled sample.
    pub dirty: bool,
    indices: [usize; MAX_CLUSTER_BLOBS],
    count: usize,
    links: [Coupling; MAX_CLUSTER_BLOBS * (MAX_CLUSTER_BLOBS - 1) / 2],
    nlinks: usize,
}
impl Cluster {
    /// Fold connected pairs in order. A zero-width edge uses the exact union. Each operation combines the fields
    /// at slots a and b and stores the result at b, the component's higher Z slot.
    pub fn folds(&self) -> impl Iterator<Item = Coupling> + '_ {
        self.fold_where(|_| true)
    }

    /// 退场的 Blob 仍参与绘制，但不能再用液桥扩张邻居的命中区。
    /// 必须在合并分量前剔除原始边，合并后的槽位可能已代表别的 Blob。
    pub fn hit_folds<'a>(&'a self, blobs: &'a [SceneBlob]) -> impl Iterator<Item = Coupling> + 'a {
        let live = |slot: u8| blobs[self.indices[usize::from(slot)]].interactive;
        self.fold_where(move |edge| live(edge.a) && live(edge.b))
    }

    fn fold_where<'a>(
        &'a self,
        include: impl Fn(&Coupling) -> bool + 'a,
    ) -> impl Iterator<Item = Coupling> + 'a {
        let mut roots = std::array::from_fn::<_, MAX_CLUSTER_BLOBS, _>(|i| i as u8);
        self.couplings().iter().filter_map(move |edge| {
            if !include(edge) {
                return None;
            }
            let left = roots[usize::from(edge.a)];
            let right = roots[usize::from(edge.b)];
            if left == right {
                return None;
            }
            let (a, b) = (left.min(right), left.max(right));
            for root in &mut roots {
                if *root == a {
                    *root = b;
                }
            }
            Some(Coupling { a, b, k: edge.k })
        })
    }

    /// Resolve the highest interactive Blob at p, including liquid bridges.
    pub fn hit<'a>(&self, blobs: &'a [SceneBlob], p: Point) -> Option<&'a SceneBlob> {
        if self.nlinks == 0 && self.taskbar_top.is_none_or(|y| p.y < y) {
            return self
                .blobs()
                .iter()
                .rev()
                .map(|&i| &blobs[i])
                .find(|b| b.interactive && b.sdf(p) <= 0.);
        }
        self.hit_field(blobs, p).1
    }

    /// 输入区按整簇距离跳过不跨边界的像素，指针仍按最高 Z 序选择命中对象。
    pub fn hit_field<'a>(&self, blobs: &'a [SceneBlob], p: Point) -> (f32, Option<&'a SceneBlob>) {
        // 与 Win32 输入区一致：进入任务栏后只允许槽内本体命中，液桥不能跨到系统按钮。
        if self.taskbar_top.is_some_and(|y| p.y >= y) {
            let mut distance = f32::INFINITY;
            let mut hit = None;
            for &i in self.blobs() {
                let b = &blobs[i];
                if b.interactive && b.taskbar_slot.is_some_and(|r| r.contains(p.x, p.y)) {
                    let d = b.sdf(p);
                    distance = distance.min(d);
                    if d <= 0. {
                        hit = Some(b);
                    }
                }
            }
            return (distance, hit);
        }
        let mut fields = [0.; MAX_CLUSTER_BLOBS];
        let mut nearest = [0; MAX_CLUSTER_BLOBS];
        let mut inside = [None; MAX_CLUSTER_BLOBS];
        let mut roots = 0u8;
        for (slot, &i) in self.blobs().iter().enumerate() {
            let b = &blobs[i];
            if !b.interactive {
                continue;
            }
            fields[slot] = b.sdf(p);
            nearest[slot] = slot;
            inside[slot] = (fields[slot] <= 0.).then_some(slot);
            roots |= 1 << slot;
        }
        let raw = fields;
        for fold in self.hit_folds(blobs) {
            let (a, b) = (usize::from(fold.a), usize::from(fold.b));
            fields[b] = smooth_min(fields[a], fields[b], fold.k);
            roots &= !(1 << a);
            inside[b] = inside[b].max(inside[a]);
            if raw[nearest[a]] < raw[nearest[b]] {
                nearest[b] = nearest[a];
            }
        }
        let mut distance = f32::INFINITY;
        let mut hit = None;
        for slot in 0..self.count {
            if roots & (1 << slot) != 0 {
                distance = distance.min(fields[slot]);
                if fields[slot] <= 0. {
                    hit = Some(&blobs[self.indices[inside[slot].unwrap_or(nearest[slot])]]);
                }
            }
        }
        (distance, hit)
    }
    pub fn blobs(&self) -> &[usize] {
        &self.indices[..self.count]
    }
    pub fn couplings(&self) -> &[Coupling] {
        &self.links[..self.nlinks]
    }
    pub fn bucket(&self, scale: f32) -> (u32, u32) {
        (
            bucket_pixels(self.bounds.width, scale),
            bucket_pixels(self.bounds.height, scale),
        )
    }
    fn new(anchor: Anchor) -> Self {
        Self {
            anchor,
            bounds: Rect::default(),
            taskbar_top: None,
            morph_bounds: None,
            settled: true,
            raster_stable: true,
            dirty: false,
            indices: [0; MAX_CLUSTER_BLOBS],
            count: 0,
            links: [Coupling::default(); 28],
            nlinks: 0,
        }
    }
    fn push(&mut self, i: usize) {
        debug_assert!(self.count < MAX_CLUSTER_BLOBS);
        let slot = self.blobs().partition_point(|&j| j < i);
        self.indices.copy_within(slot..self.count, slot + 1);
        self.indices[slot] = i;
        for link in &mut self.links[..self.nlinks] {
            link.a += u8::from(usize::from(link.a) >= slot);
            link.b += u8::from(usize::from(link.b) >= slot);
        }
        self.count += 1;
    }
    fn couple(&mut self, a: usize, b: usize, k: f32) {
        if self.nlinks < self.links.len()
            && let (Ok(a), Ok(b)) = (
                self.blobs().binary_search(&a),
                self.blobs().binary_search(&b),
            )
        {
            self.links[self.nlinks] = Coupling {
                a: a.min(b) as u8,
                b: a.max(b) as u8,
                // A spring may overshoot zero. Its sampled width is a length.
                k: k.max(0.),
            };
            self.nlinks += 1;
        }
    }
}

#[derive(Debug, Default)]
pub struct Frame {
    /// Low to high Z. Unconnected overlapping Blobs retain their own silhouettes.
    pub blobs: Vec<SceneBlob>,
    pub clusters: Vec<Cluster>,
}

impl Frame {
    pub(crate) fn rebuild(
        &mut self,
        bodies: &[Body],
        reduced: bool,
        fullscreen: Option<&Decision>,
    ) {
        self.blobs.clear();
        // 显隐首帧可能还没有可见轮廓，按实体预留后续采样及液桥断开所需的容量。
        self.blobs.reserve(bodies.len());
        self.blobs.extend(
            bodies
                .iter()
                .filter(|b| fullscreen.is_none_or(|d| b.id.fullscreen_visible(d)))
                .filter_map(|b| b.snapshot(reduced)),
        );
        self.blobs.sort_unstable_by_key(|b| b.z);
        self.clusters.clear();
        self.clusters.reserve(bodies.len());
        // Reserve each attachment with its anchor before admitting transient bridges.
        // An anchor can itself be in flight when an expansion starts.
        for (i, b) in self.blobs.iter().enumerate() {
            if let BlobId::Anchor(a) = b.id
                && !b.id.more()
            {
                let mut cluster = Cluster::new(a);
                cluster.push(i);
                self.clusters.push(cluster);
            }
        }
        for (i, b) in self.blobs.iter().enumerate() {
            let (a, above) = match b.id {
                BlobId::Expanded(a) => (a, a),
                BlobId::Anchor(row @ Anchor::More(_, index)) => {
                    let parent = row.parent();
                    let above = index.checked_sub(1).map_or(parent, |i| parent.row(i));
                    (parent, above)
                }
                _ => continue,
            };
            if let Some(c) = self.clusters.iter_mut().find(|c| c.anchor == a) {
                c.push(i);
                if !reduced
                    && let Some(&j) = c
                        .blobs()
                        .iter()
                        .find(|&&j| self.blobs[j].id == BlobId::Anchor(above))
                {
                    c.couple(
                        j,
                        i,
                        k_attach(contour_gap(b.contour, self.blobs[j].contour)),
                    );
                }
            } else {
                let mut cluster = Cluster::new(a);
                cluster.push(i);
                self.clusters.push(cluster);
            }
        }
        if !reduced {
            for (i, b) in self.blobs.iter().enumerate().rev() {
                let Some(body) = bodies
                    .iter()
                    .find(|body| body.id == b.id && body.id.detached())
                else {
                    continue;
                };
                let bridge = body.bridge;
                let Some(a) = bridge
                    .target
                    .filter(|_| bridge.connected || bridge.k.value > 0.)
                else {
                    continue;
                };
                let Some(j) = self.blobs.iter().position(|b| b.id == BlobId::Anchor(a)) else {
                    continue;
                };
                let group = |i: usize| {
                    self.clusters
                        .iter()
                        .position(|c| c.blobs().contains(&i))
                        .expect("every Blob has a cluster")
                };
                let from = group(i);
                let mut to = group(j);
                if from != to {
                    if self.clusters[from].count + self.clusters[to].count > MAX_CLUSTER_BLOBS {
                        continue;
                    }
                    let moving = self.clusters.swap_remove(from);
                    if to == self.clusters.len() {
                        to = from;
                    }
                    let target = &mut self.clusters[to];
                    for &idx in moving.blobs() {
                        target.push(idx);
                    }
                    for e in moving.couplings() {
                        target.couple(
                            moving.indices[e.a as usize],
                            moving.indices[e.b as usize],
                            e.k,
                        );
                    }
                }
                self.clusters[to].couple(i, j, bridge.k.value);
            }
        }
        for c in &mut self.clusters {
            let bounds = c
                .blobs()
                .iter()
                .map(|&i| self.blobs[i].contour.rect())
                .reduce(Rect::union)
                .expect("empty clusters were removed");
            // 由显示器边界裁掉屏外出血；提前截短画布会让贴顶平移触发换桶和重绘。
            c.bounds = bounds.outset(BLEED);
        }
        self.clusters
            .sort_unstable_by_key(|c| c.indices[c.count - 1]);
    }

    /// Liquid bridges participate in input with the same polynomial as the renderer.
    pub fn hit(&self, p: Point) -> Option<&SceneBlob> {
        self.clusters
            .iter()
            .rev()
            .find_map(|c| c.hit(&self.blobs, p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retiring_top_blob_does_not_steal_or_disconnect_another_bridge() {
        let mut cluster = Cluster::new(Anchor::Dock);
        let blobs = [0., 40., -40.].map(|y| {
            let mut b = Body::new(
                BlobId::Anchor(Anchor::Detached(GroupId(cluster.count as u64))),
                BoxMotion::new(Rect::new(0., y, 168., 34.), 17.),
                1.,
            );
            cluster.push(cluster.count);
            if y < 0. {
                b.presence = Presence::Retiring;
            }
            b.snapshot(false).unwrap()
        });
        // 绘制时首条边将 0 并入 2；命中时 0 仍须和 1 相连。
        cluster.couple(0, 2, k_attach(6.));
        cluster.couple(0, 1, k_attach(6.));
        assert_eq!(cluster.folds().count(), 2);
        assert!(cluster.hit(&blobs, Point::new(84., -3.)).is_none());
        assert!(cluster.hit(&blobs, Point::new(84., 37.)).is_some());
    }

    #[test]
    fn switching_modes_discards_bridge_width_and_velocity_but_keeps_the_drag_latch() {
        let capsule = |anchor, y| {
            Body::new(
                BlobId::Anchor(anchor),
                BoxMotion::new(Rect::new(0., y, 168., 34.), 17.),
                1.,
            )
        };
        let mut bodies = [
            capsule(Anchor::Dock, 0.),
            capsule(Anchor::Detached(GroupId(1)), 40.),
        ];
        bodies[0].drop_target = true;
        bodies[1].bridge_motion = BridgeMotion::Stretching;
        bridges(&mut bodies, 0.01, &Motion::new(None, false));
        assert!(bodies[1].bridge.k.velocity() > 0.);
        bodies[1].remove_motion_effects();

        for (gap, attached) in [(10., true), (12., false), (7., false), (6.5, true)] {
            bodies[1].geom.y.snap(bodies[0].geom.y.value + 34. + gap);
            bridges(&mut bodies, 0.01, &Motion::new(None, true));
            let bridge = bodies[1].bridge;
            assert_eq!(bridge.connected, attached);
            assert_eq!(bridge.target, attached.then_some(Anchor::Dock));
            assert_eq!(bridge.k, Spring::new(0.));
        }
        bridges(&mut bodies, 0.01, &Motion::new(None, false));
        assert!(bodies[1].bridge.k.value > 0.);
    }
}
