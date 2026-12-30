//! Key diff and interruptible offscreen content. Layout runs only when a target changes.
mod timing;

use crate::{
    SpringPreset as Preset,
    arbiter::{Arbiter, Decision, Owner},
    digits::Digits,
    geometry::{Contour, Point},
    layout::{Identity, Layout, NodeId, PagerLayout, Paint, Primitive, Slot, ViewPath},
    motion::{AxisTransform, BoxMotion, Expansion, Motion, scaled, translated},
    scene::{Anchor, BlobId, Body, Presence, SceneBlob},
    spring::{Morph, Spring},
    theme::{
        Theme,
        controls::Surface,
        palette::{Role, Usage},
    },
    view::{Canvas, CanvasBrush, CanvasOp, Color, ContentTransition, ImageFit, Rect, Size},
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

/// Draw in screen DIP, then mask by the owning cluster's SDF coverage. Cached text
/// uses layout_size and the target style, including during a font-size migration.
#[derive(Clone, Debug)]
pub struct DrawCommand<'a> {
    pub blob: &'a BlobId,
    pub owner: &'a Owner,
    /// 局部强调色，surface 标明当前底面。退出过渡沿用原快照。
    pub accent: Color,
    pub node: &'a NodeId,
    pub path: &'a ViewPath,
    pub paint: &'a Paint,
    pub rect: Rect,
    pub radius: f32,
    pub layout_size: Size,
    /// 整帧共用的单调时间；文字绘制不能自行读时钟。
    pub now: Duration,
    /// 单行原文向左平移的 DIP；None 使用原生截断。
    pub text_offset: Option<f32>,
    /// 只读正文首行相对可视区顶部已滚过的 DIP，尚未应用 scale。
    pub scroll_y: f32,
    pub opacity: f32,
    pub scale: f32,
    /// 符号的当前字号，或切换到降低动态效果时冻结的文本字号（DIP）。
    pub font_size: Option<f32>,
    pub blur: f32,
    /// 已完成比例；不确定态为短条在可用行程中的位置，不代表完成度。
    pub progress: Option<f32>,
    /// 循环指示器或滚动画布的相位（圈），与有终点的进度弹簧分开。
    pub phase: f32,
    /// 仅同形采样序列更新时有值，空切片直接使用快照。
    pub samples: &'a [Spring],
    pub buffer: Option<f32>,
    /// 进度末端的定位点半径，0 表示只绘制轨道。
    pub thumb_radius: f32,
    /// 按钮、开关、滑块和更多入口的反馈：0 常态，1 悬停，2 按下。
    pub button_feedback: f32,
    /// 仅自身的按压缩放，不含入场和父级变换。
    pub button_scale: f32,
    /// 按钮底从禁用（-1）经常态（0）到选中（1），与悬停和按下独立。
    pub button_state: f32,
    pub interactive: bool,
    /// 不可用控件、换入中的提醒控件和正文编辑框仍遮挡下层动作。
    pub blocks_input: bool,
    /// This element is being handed between its anchor and attached expansion.
    pub migrating: bool,
    /// A numeric glyph substitutes for the full run. The vertical mask fades over
    /// the top and bottom 4 DIP inside digit_window.
    pub glyph: Option<char>,
    pub digit_window: Option<Rect>,
    /// 翻页视口在屏幕上的实际位置。数字和模糊效果也不能溢出本页。
    pub page_clip: Option<Rect>,
}

fn font_size(paint: &Paint) -> Option<f32> {
    match paint {
        Paint::Text(run) => Some(run.metrics.size),
        Paint::Symbol(symbol) => symbol.size,
        _ => None,
    }
}

fn is_text(paint: &Paint) -> bool {
    matches!(
        paint,
        Paint::Text(_) | Paint::ScrollText(_) | Paint::Choice(_)
    )
}

pub(crate) fn more_opacity(body: &Body) -> f32 {
    // 液桥共用整簇裁剪，行高不足时先收回墨迹。退场时 Blob 缩向三点，单元仍保留完整行高。
    let Some(row) = body.segments.first() else {
        return 0.;
    };
    let scale = row.geom.height.target / crate::geometry::MIN_COMPACT.height;
    crate::geometry::smoothstep(22. * scale, 32. * scale, body.geom.height.value)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Effect {
    Activity,
    Expanded,
    Blur,
    Fade,
}
impl Effect {
    fn delay_ms(self, style: &Motion<'_>) -> f32 {
        match self {
            Self::Activity => style.transitions.activity_delay_ms,
            Self::Expanded => style.transitions.expanded_delay_ms,
            Self::Blur => style.transitions.blur_delay_ms,
            Self::Fade => 0.,
        }
    }

    fn values(self, enter: bool, style: &Motion<'_>, paint: &Paint) -> (f32, f32, Preset) {
        let s = style.springs;
        if style.reduced {
            return (1., 0., s.reduced_content);
        }
        let t = style.transitions;
        let (scale, blur, preset) = match (self, enter) {
            (Self::Activity, true) => (t.activity_scale, t.activity_blur, s.content),
            (Self::Activity, false) => {
                (t.activity_exit_scale, t.activity_exit_blur, s.content_exit)
            }
            (Self::Expanded, true) => (t.expanded_scale, 0., s.content),
            (Self::Expanded, false) => (1., 0., s.expand_fadeout),
            (Self::Blur, true) => (t.blur_scale, t.blur, s.content),
            (Self::Blur, false) => (t.blur_scale, t.blur, s.blur_exit),
            (Self::Fade, true) => (t.fade_scale, 0., s.content),
            (Self::Fade, false) => (t.fade_scale, 0., s.content_exit),
        };
        // 文字只随容器和字号变换，入退场保留透明度与时序，不叠加装饰缩放或高斯模糊。
        if is_text(paint) {
            (1., 0., preset)
        } else {
            (scale, blur, preset)
        }
    }
}

/// Reduced-motion migration has just one drawable representation. Switch its
/// layout at zero opacity, then fade in at the final screen position.
struct Handoff {
    blob: BlobId,
    item: Primitive,
    local: Rect,
    center: Point,
    source_font_size: Option<f32>,
}

pub(crate) struct Track {
    pub blob: BlobId,
    pub owner: Owner,
    pub item: Primitive,
    geom: BoxMotion,
    morph: Morph,
    alpha: Spring,
    scale: Spring,
    blur: Spring, // 保留内置 6 DIP 为归一化单位，主题可超过一个单位。
    font: Spring,
    pub progress: Spring,
    // 正文用 progress 表示相对目标的偏移，避免长文上的绝对坐标弹簧因舍入不能停帧。
    pub scroll_y: f32,
    // 一条轨道只绘制一种图元：画布存周期相位，单行文字存累计可见秒数。
    scroll_phase: f64,
    ink_visible: Option<bool>,
    buffer_visible: Option<bool>,
    scroll_since: Option<Duration>,
    text_offset: Option<f32>,
    samples: Vec<Spring>,
    buffer: Option<Spring>,
    effect: Effect,
    // 直切只能中断同一节点的内容替换，不能跳过入场或作者指定的透明度变化。
    replacing: bool,
    start: Option<Duration>,
    phase_entry: bool,
    digits: Digits,
    feedback: Spring,
    button_scale: Spring,
    live: bool,
    seen: bool,
    paint_order: usize,
    handoff: Option<Box<Handoff>>,
    fixed_center: Option<Point>,
    exit_clip: Option<Rect>,
    migrating: bool,
    merge_hidden: bool,
    // 回程图元已挂回锚点；保留展开槽位、终点行框和实时锚点中心，供展开体反向避让。
    return_route: Option<(Slot, Rect, Point)>,
}
fn value(p: &Paint) -> f32 {
    match p {
        Paint::Button(b) => {
            if b.disabled {
                -1.
            } else {
                f32::from(b.selected)
            }
        }
        Paint::Progress(p) | Paint::Slider(p) | Paint::Segmented(p, _) => p.value.clamp(0., 1.),
        Paint::Choice(option) => f32::from(option.selected),
        Paint::PageIndicator {
            index: Some(i),
            count,
        } => f32::from(*i) / f32::from(count - 1),
        Paint::Toggle(t) => f32::from(t.value),
        Paint::Series(s) => s.progress.clamp(0., 1.),
        Paint::Ring(ring) => ring.value.clamp(0., 1.),
        Paint::ProgressBar(b) if !b.indeterminate => b.progress.value.clamp(0., 1.),
        _ => 0.,
    }
}
fn buffer(p: &Paint) -> Option<f32> {
    match p {
        Paint::ProgressBar(b) if !b.indeterminate => b.buffer.map(|v| v.clamp(value(p), 1.)),
        _ => None,
    }
}
fn indeterminate(p: &Paint) -> bool {
    matches!(p, Paint::ProgressBar(b) if b.indeterminate)
}

pub(crate) fn canvas_has_ink(canvas: &Canvas, theme: Option<&Theme>) -> bool {
    let tile = Rect::new(0., 0., canvas.width, canvas.height);
    clipped_ink(&canvas.ops, tile, theme)
}

fn clipped_ink(ops: &[CanvasOp], clip: Rect, theme: Option<&Theme>) -> bool {
    if clip.width <= 0. || clip.height <= 0. {
        return false;
    }
    // shortcut: 曲线和路径用保守包围盒排除越界墨迹，需识别包围盒内的空洞时再做精确相交。
    let overlaps = |points: &[(f32, f32)], pad: f32| {
        points.iter().any(|p| p.0 + pad > clip.x)
            && points.iter().any(|p| p.0 - pad < clip.right())
            && points.iter().any(|p| p.1 + pad > clip.y)
            && points.iter().any(|p| p.1 - pad < clip.bottom())
    };
    ops.iter().any(|op| {
        let (brush, visible) = match *op {
            CanvasOp::Clip { rect, ref ops } => {
                return clipped_ink(ops, clip.intersection(rect), theme);
            }
            CanvasOp::Rect {
                rect, ref color, ..
            } => {
                let r = clip.intersection(rect);
                (color, r.width > 0. && r.height > 0.)
            }
            CanvasOp::Line {
                from,
                to,
                width,
                ref color,
            } => (color, overlaps(&[from, to], width * 0.5)),
            CanvasOp::Arc {
                center,
                radius,
                width,
                ref color,
                ..
            } => (color, overlaps(&[center], radius + width * 0.5)),
            CanvasOp::Bezier {
                from,
                to,
                control1,
                control2,
                width,
                ref color,
            } => (
                color,
                overlaps(
                    &[from, to, control1, control2.unwrap_or(control1)],
                    width * 0.5,
                ),
            ),
            // D2D 默认斜接上限为半线宽的十倍，不能漏掉穿入裁剪框的尖角。
            CanvasOp::Path {
                ref points,
                fill,
                width,
                ref color,
                ..
            } => (color, overlaps(points, if fill { 0. } else { width * 5. })),
        };
        if !visible {
            return false;
        }
        let usage = match op {
            CanvasOp::Rect { .. } | CanvasOp::Path { fill: true, .. } => Usage::Fill,
            _ => Usage::Stroke,
        };
        match brush {
            CanvasBrush::Solid(color) => color.resolve(theme, usage).a > 0,
            // 旧主题的纯色映射不影响渐变原色；显式颜色引用仍按实际画刷解析。
            CanvasBrush::Gradient(g) => g.stops.iter().any(|(_, color)| {
                if color.role == Role::Raw {
                    color.a > 0
                } else {
                    color.resolve(theme, usage).a > 0
                }
            }),
        }
    })
}

// 前景和缓冲可以是不同的画刷，分别缓存，换快照或换主题时一起失效。
fn surface_visible(
    surface: &Surface,
    rect: Rect,
    theme: Option<&Theme>,
    cache: &mut Option<bool>,
) -> bool {
    *cache.get_or_insert_with(|| match surface {
        Surface::Canvas(c) => c.scale_to(rect).is_some() && canvas_has_ink(c, theme),
        Surface::Color(c) => c.themed(theme.filter(|t| t.palette.is_none())).a > 0,
    })
}

// 自绘前景可能覆盖透明的业务色，也可能整幅透明；续帧按实际前景判断。
fn fill_visible(
    item: &Primitive,
    color: Color,
    theme: Option<&Theme>,
    cache: &mut Option<bool>,
) -> bool {
    let surface = theme.and_then(|t| match &item.paint {
        Paint::Spinner(_) => t.controls.spinner.fill.as_ref(),
        Paint::Ring(r) => t.controls.dial(r.gauge).fill.as_ref(),
        Paint::Progress(_) | Paint::ProgressBar(_) => t.controls.progress.fill.as_ref(),
        _ => None,
    });
    match surface {
        Some(s) => surface_visible(s, item.rect, theme, cache),
        // 进度条、圆环、加载弧和采样图的前景共用绘制端的数据配色。
        None => *cache.get_or_insert_with(|| color.resolve(theme, Usage::Series).a > 0),
    }
}

fn digits(p: &Paint, reduced: bool) -> Digits {
    match p {
        Paint::Text(t) if !reduced => Digits::new(t),
        _ => Digits::default(),
    }
}

impl Track {
    fn is_scroll(&self) -> bool {
        self.live && matches!(self.item.paint, Paint::ScrollText(_))
    }

    fn current_owner(&self, decision: &Decision) -> bool {
        match self.blob {
            BlobId::Anchor(a) => {
                self.owner == Owner::Overflow(a) || decision.members(a).contains(&self.owner)
            }
            BlobId::Expanded(a) => Some(&self.owner) == decision.expanded(a),
        }
    }

    fn alert_control(&self) -> bool {
        matches!(self.owner, Owner::Alert(_)) && self.item.paint.interactive()
    }

    fn opacity(&self, body: &Body, hit_test: bool) -> f32 {
        // 迁移墨迹跨越液桥，不随被吸收的锚点一起淡出。
        let fill = if self.migrating {
            1.
        } else {
            body.opacity.value
        };
        // 同节点画布淡换期间旧图尚未退场，悬停命中沿用目标不透明度，不因新轨从零起淡而闪断。
        let alpha = if hit_test
            && self.replacing
            && self.live
            && matches!(&self.item.paint, Paint::Canvas(c) if c.hover)
        {
            self.alpha.target
        } else {
            self.alpha.value
        };
        (fill * body.hidden.value * alpha).clamp(0., 1.)
    }

    fn center(&self, body: &Body, reduced: bool) -> Point {
        let live = body.transform(reduced).0;
        self.fixed_center.map_or(live, |fixed| {
            let base = body.geom.center();
            Point::new(fixed.x + (live.x - base.x), fixed.y + (live.y - base.y))
        })
    }
    fn new(
        plan: &ContentPlan<'_>,
        p: &Primitive,
        local: Rect,
        effect: Effect,
        now: Duration,
        style: &Motion<'_>,
    ) -> Self {
        // 全透明目标不需要入场缩放、模糊或延迟唤醒。
        let (scale, blur, delay) = if style.reduced || p.opacity == 0. {
            (1., 0., 0.)
        } else {
            let (scale, blur, _) = effect.values(true, style, &p.paint);
            (scale, blur, effect.delay_ms(style))
        };
        // 倒回入场延迟内再展开时，已回收的图元只补剩余的等待。
        let resume = plan.resume.filter(|_| effect == Effect::Expanded);
        let wait = delay - resume.unwrap_or_default() * 1000.;
        Self {
            blob: plan.blob,
            owner: plan.owner.clone(),
            item: p.clone(),
            geom: BoxMotion::new(local, p.radius),
            morph: Morph::Retarget,
            alpha: Spring::with_velocity(0., p.opacity, 0.),
            scale: Spring::with_velocity(scale, 1., 0.),
            blur: Spring::with_velocity(blur / 6., 0., 0.),
            font: Spring::new(font_size(&p.paint).unwrap_or_default()),
            progress: Spring::new(value(&p.paint)),
            scroll_y: 0.,
            scroll_phase: 0.,
            ink_visible: None,
            buffer_visible: None,
            scroll_since: None,
            text_offset: None,
            samples: Vec::new(),
            buffer: buffer(&p.paint).map(Spring::new),
            effect,
            replacing: false,
            start: style.deadline(now, wait),
            phase_entry: resume.is_some(),
            digits: digits(&p.paint, style.reduced),
            feedback: Spring::new(0.),
            button_scale: Spring::new(1.),
            live: true,
            seen: true,
            paint_order: 0,
            handoff: None,
            fixed_center: None,
            exit_clip: None,
            migrating: false,
            merge_hidden: false,
            return_route: None,
        }
    }
    fn exit(&mut self, effect: Effect, style: &Motion<'_>) {
        let (scale, blur, _) = effect.values(false, style, &self.item.paint);
        self.alpha.target = 0.;
        self.scale.target = scale;
        self.blur.target = blur / 6.;
        self.effect = effect;
        self.replacing = false;
        if style.reduced {
            self.geom = BoxMotion::new(self.geom.rect(), self.geom.radius.value);
        }
        self.start = None;
        self.live = false;
        self.scroll_since = None;
        self.handoff = None;
    }
    fn snap_appearance(&mut self) {
        self.replacing = false;
        self.start = None;
        self.alpha.snap(self.item.opacity);
        self.scale.snap(1.);
        self.blur.snap(0.);
    }
    fn target_geometry(&mut self, local: Rect, p: &Primitive) {
        self.geom.target(local, p.radius);
        if matches!(&p.paint, Paint::Button(b) if b.bounds) {
            // 同 Key 改为整框时立即交还四角，旧圆角的速度也不能继续驱动空帧。
            self.geom.radius.snap(0.);
        }
    }
    fn replace_text(&mut self) {
        // 同一轨道立即换字，再从次级文字亮度淡至原色。连续更新沿用当前进度，不反复压暗。
        if self.alpha.is_settled() && self.alpha.value > 0. {
            self.alpha.value *= 0.72;
            self.replacing = true;
        }
    }
    fn rebase(&mut self, old: &Body, new: &Body, reduced: bool) {
        self.return_route = (!reduced
            && old.presence == Presence::Retiring
            && matches!(old.id, BlobId::Expanded(_))
            && new.id == BlobId::Anchor(*old.id.anchor()))
        .then(|| {
            (
                self.item.path.slot,
                self.geom.target_rect(),
                new.geom.center(),
            )
        });
        self.geom.hold_horizontal(false);
        let [sx, sy] = old.axes(reduced);
        let [dx, dy] = new.axes(reduced);
        for (s, from, to) in [
            (&mut self.geom.x, sx, dx),
            (&mut self.geom.y, sy, dy),
            (&mut self.geom.width, sx.length(), dx.length()),
            (&mut self.geom.height, sy.length(), dy.length()),
            (&mut self.geom.radius, sy.length(), dy.length()),
            (&mut self.font, sy.length(), dy.length()),
        ] {
            from.rebase(s, to);
        }
    }
    fn waiting_for_destination(&self, bodies: &[Body]) -> bool {
        if self.fixed_center.is_none() || self.alpha.value != 0. || self.alpha.target <= 0. {
            return false;
        }
        let Some(body) = bodies
            .iter()
            .find(|b| b.id == self.blob && !b.geom.settled())
        else {
            return false;
        };
        // After a hot switch the same silhouette can cover the frozen source
        // first, then open around the destination. Start its fade when it fits.
        let center = self.center(body, true);
        let rect = translated(self.geom.rect(), center.x, center.y);
        body.contour(true).ink_distance(rect) > 0.
    }
    fn advance(
        &mut self,
        dt: f32,
        now: Duration,
        style: &Motion<'_>,
        motion: Option<&Expansion>,
        bodies: &[Body],
    ) {
        let reduced = style.reduced;
        let springs = style.springs;
        let morph = if reduced {
            springs.reduced_morph
        } else {
            self.morph.preset(springs)
        };
        let morph_dt = motion.map_or(dt, |m| m.dt);
        if self.migrating
            && let Some((_, _, center)) = &mut self.return_route
            && let Some(body) = bodies.iter().find(|b| b.id == self.blob)
        {
            *center = body.geom.center();
        }
        let remaining = motion
            .filter(|_| self.migrating)
            .map(|m| m.migration)
            .unwrap_or_default();
        self.geom
            .advance(morph_dt, morph, morph, remaining, style.dip);
        self.font.advance_scaled(morph_dt, morph, style.dip);
        for sample in &mut self.samples {
            sample.advance_scaled(dt, springs.drag, style.normalized);
        }
        let preset = if reduced {
            springs.reduced_content
        } else if matches!(
            self.item.paint,
            Paint::Toggle(_) | Paint::Segmented(..) | Paint::Choice(_)
        ) {
            style.micro
        } else if matches!(self.item.paint, Paint::Slider(_)) {
            springs.drag
        } else {
            springs.content
        };
        if matches!(self.item.paint, Paint::ScrollText(_)) {
            self.progress.advance_scaled(dt, springs.wheel, style.dip);
        } else {
            self.progress.advance_scaled(dt, preset, style.normalized);
        }
        if let Some(buffer) = &mut self.buffer {
            buffer.advance_scaled(dt, preset, style.normalized);
        }
        let micro = if reduced {
            springs.reduced_micro
        } else if self.feedback.target == 2. {
            springs.button_press
        } else {
            style.micro
        };
        self.feedback.advance_scaled(dt, micro, style.normalized);
        // 控件和子内容共用按压弹簧。两轴都足以铺满所在胶囊后无需继续放大，避免坐标溢出。
        if self.button_scale.target > 1.
            && let Some(body) = bodies.iter().find(|b| b.id == self.blob)
        {
            let x = body.geom.width.target / self.geom.width.target.max(1.);
            let y = body.geom.height.target / self.geom.height.target.max(1.);
            self.button_scale.target = self.button_scale.target.min(x.max(y).max(1.));
        }
        self.button_scale
            .advance_scaled(dt, micro, style.normalized);
        self.digits.advance(dt, springs.digit, style.dip);
        let mut dt = if self.effect == Effect::Expanded && (!self.live || style.entry_in_period()) {
            morph_dt
        } else {
            dt
        };
        if let Some(at) = self.start {
            if self.phase_entry
                && style.entry_in_period()
                && let Some(m) = motion
            {
                // 展开时期限只负责唤醒；跨过入场点的首帧与几何共用限幅、变速和尾段加速。
                let Some(entry_dt) = m.entry_dt else { return };
                dt = entry_dt;
            } else {
                if now < at {
                    return;
                }
                dt = dt.min(now.saturating_sub(at).as_secs_f32() * style.speed);
            }
            self.start = None;
        }
        let preset = self.effect.values(self.live, style, &self.item.paint).2;
        for s in [&mut self.alpha, &mut self.scale, &mut self.blur] {
            s.advance_phase(s.target, dt, preset, style.normalized);
        }
        if self.replacing && self.appearance_settled() {
            self.replacing = false;
        }
        if self.alpha.value == 0. && self.alpha.is_settled() {
            self.finish_handoff();
        }
    }
    fn finish_handoff(&mut self) {
        if let Some(next) = self.handoff.take() {
            self.ink_visible = None;
            self.buffer_visible = None;
            self.sync_scroll(&next.item.paint);
            self.geom = BoxMotion::new(next.local, next.item.radius);
            self.alpha.target = next.item.opacity;
            self.replacing = false;
            self.font
                .snap(font_size(&next.item.paint).unwrap_or_default());
            self.progress.snap(value(&next.item.paint));
            self.samples.clear();
            self.buffer = buffer(&next.item.paint).map(Spring::new);
            self.digits.columns.clear();
            self.item = next.item;
            self.blob = next.blob;
            self.fixed_center = Some(next.center);
        }
    }
    fn appearance_settled(&self) -> bool {
        [&self.alpha, &self.scale, &self.blur]
            .into_iter()
            .all(Spring::is_settled)
    }
    fn settled(&self) -> bool {
        self.handoff.is_none()
            && self.geom.settled()
            && self.digits.settled()
            && self.samples.iter().all(Spring::is_settled)
            && self.buffer.is_none_or(|b| b.is_settled())
            && [
                &self.font,
                &self.progress,
                &self.feedback,
                &self.button_scale,
            ]
            .into_iter()
            .all(Spring::is_settled)
            && (self.start.is_some() || self.appearance_settled())
    }
}

pub(crate) struct ContentPlan<'a> {
    pub blob: BlobId,
    pub resume: Option<f32>,
    pub owner: &'a Owner,
    pub layout: &'a Layout,
    pub center: Point,
}

impl ContentPlan<'_> {
    // 图元和分页裁剪都从布局左上角换算到同一支点，退场继续使用原布局的局部坐标。
    fn local(&self, rect: Rect) -> Rect {
        translated(
            rect,
            self.center.x - self.layout.size.width * 0.5,
            self.center.y - self.layout.size.height * 0.5,
        )
    }
}

/// 每个展开体的页内容和右侧指示器共用一个可打断的连续页坐标。
pub(crate) struct Pager {
    pub blob: BlobId,
    pub owner: Owner,
    pub layout: Arc<PagerLayout>,
    viewport: BoxMotion,
    pub index: u8,
    pub position: Spring,
    /// 起拖时的指针 Y（DIP）和连续页坐标。
    pub drag_origin: Option<(f32, f32)>,
}

struct PageSample {
    offset_y: f32,
    opacity: f32,
    clip: Option<Rect>,
    interactive: bool,
}

impl Pager {
    pub fn last(&self) -> u8 {
        self.layout.pages().len() as u8 - 1
    }

    pub fn travel(&self) -> f32 {
        self.viewport.height.value.max(0.) + 16.
    }

    fn settled(&self) -> bool {
        self.position.is_settled() && self.viewport.settled()
    }

    fn progress(&self) -> f32 {
        (self.position.value / f32::from(self.last().max(1))).clamp(0., 1.)
    }

    fn hidden(&self, item: &Primitive) -> bool {
        item.page
            .is_some_and(|i| (f32::from(i) - self.position.value).abs() >= 1.)
    }

    fn owns(&self, t: &Track) -> bool {
        self.blob == t.blob && self.owner == t.owner
    }

    // 收起、换主或可见页被拆散：只把本展开体两页的实时状态交回退场弹簧。
    fn detach(&self, tracks: &mut Vec<Track>, reduced: bool) {
        tracks.retain_mut(|t| {
            if !self.owns(t) {
                return true;
            }
            if let Some(page) = t.item.page.take() {
                let distance = f32::from(page) - self.position.value;
                if distance.abs() >= 1. {
                    return false;
                }
                let (offset, opacity) = self.sample(distance, reduced, &t.item.paint);
                t.alpha.value *= opacity;
                if offset != 0. {
                    let y = t.geom.y;
                    t.geom.y = Spring::with_velocity(
                        y.value + offset,
                        y.target + offset,
                        // 页位移是页距和实时行程的乘积，退场时两者的速度都要续接。
                        y.velocity() - self.position.velocity() * self.travel()
                            + distance * self.viewport.height.velocity(),
                    );
                    t.exit_clip = Some(self.viewport.rect());
                }
            }
            if t.live && matches!(t.item.paint, Paint::PageIndicator { index: None, .. }) {
                t.progress.snap(self.progress());
            }
            true
        });
    }

    // 画面采样和中途退出共用相同的位移与透明度曲线。
    fn sample(&self, distance: f32, reduced: bool, paint: &Paint) -> (f32, f32) {
        if reduced {
            // 降动效时两页原位交接，只绘制较近一页的文字；正中间归后一页。
            if is_text(paint) && (distance <= -0.5 || distance > 0.5) {
                return (0., 0.);
            }
            (0., 1. - distance.abs())
        } else {
            (distance * self.travel(), 1. - distance * distance)
        }
    }
}

#[derive(Default)]
pub(crate) struct Content {
    tracks: Vec<Track>,
    // 每条源轨道至多贡献一个行框，记录目标锚点、源轨道下标和屏幕坐标。
    merge_lines: Vec<(BlobId, usize, Rect)>,
    pub pagers: Vec<Pager>,
    pub changed_pages: Vec<BlobId>,
    timing: timing::Sampling,
    custom_composite: bool,
    paused_scroll: HashMap<(Owner, NodeId), timing::PausedScroll>,
    phase: f64,
    pub(crate) static_preview: bool,
    sweep_phase: f64,
    sweep: f32,
}

impl Content {
    pub fn begin_frame(&mut self, now: Duration, reduced: bool, custom_composite: bool) {
        self.timing.begin(now, reduced);
        self.custom_composite = custom_composite;
    }

    pub fn suspend_sampling(&mut self, now: Duration) -> bool {
        for t in &mut self.tracks {
            t.finish_visible_interval(now);
        }
        // 保留绝对时间的上次采样，亮屏后要画出已经结束的读数。
        self.timing.next.take().is_some()
    }

    pub fn scrolls(&self) -> impl Iterator<Item = &Track> {
        self.tracks.iter().filter(|t| t.is_scroll())
    }

    pub fn scroll(&mut self, owner: &Owner) -> Option<&mut Track> {
        self.tracks
            .iter_mut()
            .find(|t| t.is_scroll() && &t.owner == owner)
    }

    pub fn scroll_in(&mut self, blob: BlobId) -> Option<&mut Track> {
        self.tracks
            .iter_mut()
            .find(|t| t.blob == blob && t.is_scroll())
    }

    pub fn pager(&self, blob: BlobId) -> Option<&Pager> {
        self.pagers.iter().find(|p| p.blob == blob)
    }

    pub fn pager_mut(&mut self, blob: BlobId) -> Option<&mut Pager> {
        self.pagers.iter_mut().find(|p| p.blob == blob)
    }

    /// 只有页结构变化的展开体才撤销旧手势，其他展开体保留实时位置、速度和捕获。
    fn sync_pagers(
        &mut self,
        plans: &[ContentPlan<'_>],
        reduced: bool,
        open_page: &HashMap<BlobId, u8>,
    ) -> bool {
        self.changed_pages.clear();
        self.pagers.retain_mut(|old| {
            if let Some(plan) = plans
                .iter()
                .find(|p| p.blob == old.blob && p.owner == &old.owner)
                && let Some(layout) = &plan.layout.pager
                && layout.node == old.layout.node
                && layout.path == old.layout.path
                && layout.grid.is_some() == old.layout.grid.is_some()
            {
                old.viewport.target(plan.local(layout.viewport), 0.);
                // 同一网格重排时焦点优先。即使容量没变，换行或内框移动也要撤销旧手势。
                let focus = layout.grid.and_then(|_| open_page.get(&old.blob).copied());
                let unchanged = if layout.grid.is_some() {
                    old.layout == *layout && focus.is_none_or(|i| i == old.index)
                } else {
                    old.layout.items == layout.items
                };
                if unchanged {
                    old.layout = layout.clone();
                    return true;
                }
                self.changed_pages.push(old.blob);
                // 无焦点时优先保留原页中仍在的 Key，其次跟随首项路径，最后夹到有效页。
                let index = focus.unwrap_or_else(|| {
                    let target = usize::from(old.index);
                    let current = old.layout.pages().nth(target).expect("目标页存在");
                    let page_of = |id: &NodeId| layout.pages().position(|page| page.contains(id));
                    current
                        .iter()
                        .filter(|id| matches!(id, NodeId::Stable(Identity::Key(_))))
                        .find_map(page_of)
                        .or_else(|| page_of(&current[0]))
                        .unwrap_or_else(|| target.min(layout.pages().len() - 1))
                        as u8
                });
                // 可见页与目标页整体平移（例如首尾增页）时，仅换坐标原点，保留实时速度。
                let shift = isize::from(index) - isize::from(old.index);
                if old.layout.pages().enumerate().all(|(i, items)| {
                    (i as f32 - old.position.value).abs() >= 1.
                        || layout.pages().nth(i.wrapping_add_signed(shift)) == Some(items)
                }) {
                    self.tracks.retain_mut(|t| {
                        if !old.owns(t) {
                            return true;
                        }
                        if old.hidden(&t.item) {
                            return false;
                        }
                        if let Some(page) = &mut t.item.page {
                            *page = (isize::from(*page) + shift) as u8;
                        }
                        true
                    });
                    old.position.value += shift as f32;
                    old.position.target = f32::from(index);
                } else {
                    old.detach(&mut self.tracks, reduced);
                    old.position = Spring::new(f32::from(index));
                }
                old.index = index;
                old.drag_origin = None;
                old.layout = layout.clone();
                return true;
            }
            self.changed_pages.push(old.blob);
            old.detach(&mut self.tracks, reduced);
            false
        });
        for plan in plans {
            let Some(layout) = &plan.layout.pager else {
                continue;
            };
            if self.pager(plan.blob).is_some() {
                continue;
            }
            // 网格的焦点只在同一分页器内续接；换代、换根或重新打开都从首项开始。
            let index = if layout.grid.is_some() {
                0
            } else {
                open_page.get(&plan.blob).copied().unwrap_or(0)
            };
            self.changed_pages.push(plan.blob);
            self.pagers.push(Pager {
                blob: plan.blob,
                owner: plan.owner.clone(),
                layout: layout.clone(),
                viewport: BoxMotion::new(plan.local(layout.viewport), 0.),
                index,
                position: Spring::new(f32::from(index)),
                drag_origin: None,
            });
        }
        !self.changed_pages.is_empty()
    }

    pub fn current_page(&self, owner: &Owner, p: &Primitive) -> bool {
        p.page.is_none_or(|i| {
            self.pagers
                .iter()
                .any(|s| &s.owner == owner && s.index == i)
        })
    }

    pub fn same_visible_ink(&self, owner: &Owner, a: &Layout, b: &Layout) -> bool {
        // 比较排版后的实际墨迹；不可见节点仍会占位，不能直接从 View 树删掉。
        let pager = self.pagers.iter().find(|p| &p.owner == owner);
        let visible = |p: &&Primitive| p.opacity > 0. && pager.is_none_or(|pager| !pager.hidden(p));
        if a.size != b.size || a.radius != b.radius || a.pager != b.pager {
            return false;
        }
        let mut left = a.primitives.iter().filter(visible);
        let mut right = b.primitives.iter().filter(visible);
        loop {
            match (left.next(), right.next()) {
                (Some(x), Some(y)) if x.same_ink(y) => {}
                (None, None) => return true,
                _ => return false,
            }
        }
    }

    // 绘制、命中和续帧共用实时页坐标；停在两页之间时，另一页的画布不能遮住本页。
    fn page_sample(
        &self,
        t: &Track,
        body: &Body,
        reduced: bool,
        hit_test: bool,
    ) -> Option<PageSample> {
        let mut viewport = t.exit_clip;
        let mut offset_y = 0.;
        let mut opacity = t.opacity(body, hit_test);
        if body.id.more() {
            opacity *= more_opacity(body);
        }
        let mut interactive = true;
        if let Some(index) = t.item.page {
            let pager = self.pager(t.blob).filter(|p| p.owns(t))?;
            let distance = f32::from(index) - pager.position.value;
            if distance.abs() >= 1. {
                return None;
            }
            // 翻页中途的两页都不可点击，避免把一次点击交给经过指针的操作。
            interactive =
                index == pager.index && pager.drag_origin.is_none() && distance.abs() < 0.02;
            let (offset, alpha) = pager.sample(distance, reduced, &t.item.paint);
            opacity *= alpha;
            if offset != 0. {
                offset_y = offset;
                viewport = Some(pager.viewport.rect());
            }
        }
        let clip = viewport.map(|rect| {
            let (center, sx, sy) = body.transform(reduced);
            offset_y *= sy;
            let v = rect.outset(8.);
            Rect::new(
                center.x + v.x * sx,
                center.y + v.y * sy,
                v.width * sx,
                v.height * sy,
            )
        });
        Some(PageSample {
            offset_y,
            opacity,
            clip,
            interactive,
        })
    }

    pub fn has_background(&self, id: &BlobId) -> bool {
        self.tracks
            .iter()
            .any(|t| &t.blob == id && t.item.path.slot.is_background())
    }

    pub fn cycle_visible(
        &mut self,
        body: &Body,
        above: &[SceneBlob],
        background_covered: impl Fn() -> bool,
        monitor: Rect,
        dt: f32,
        theme: Option<&Theme>,
    ) -> bool {
        // 自定义合成可以透出下层或直接采样背景，只有回退到内置合成后才按不透明轮廓判定遮挡。
        let above = if self.custom_composite { &[] } else { above };
        let mut dirty = false;
        for i in 0..self.tracks.len() {
            let t = &mut self.tracks[i];
            if t.blob != body.id
                || t.item.path.slot.is_background()
                    && (!t.live || body.presence != Presence::Live || body.hidden.target <= 0.)
            {
                continue;
            }
            if t.live && t.timed() {
                if self.exposed(i, body, above, monitor, theme) {
                    dirty |= self.tracks[i].sample_time(&mut self.timing, theme);
                } else {
                    self.tracks[i].finish_visible_interval(self.timing.now);
                    self.tracks[i].text_offset = None;
                }
                continue;
            }
            if self.timing.reduced {
                continue;
            }
            let mut visible = |color| fill_visible(&t.item, color, theme, &mut t.ink_visible);
            let period = match &t.item.paint {
                Paint::Spinner(color) if visible(color.unwrap_or(t.item.accent)) => None,
                Paint::ProgressBar(b)
                    if b.indeterminate && visible(b.progress.color.unwrap_or(t.item.accent)) =>
                {
                    None
                }
                Paint::Canvas(c) => {
                    let Some(scroll) = c.scroll else { continue };
                    // 画布可能包含大量指令，只在快照或主题变化后重新判断一次。
                    if !self.custom_composite
                        && t.item.path.slot.is_background()
                        && background_covered()
                        || !*t
                            .ink_visible
                            .get_or_insert_with(|| canvas_has_ink(c, theme))
                    {
                        continue;
                    }
                    Some(scroll.period_ms)
                }
                _ => continue,
            };
            let phase = t.scroll_phase;
            if !self.exposed(i, body, above, monitor, theme) {
                continue;
            }
            dirty = true;
            self.timing.cycling = true;
            // 各画布周期独立，别处仍在续帧时也不推进被遮挡的图层。
            if let Some(ms) = period
                && dt.is_finite()
                && dt > 0.
            {
                self.tracks[i].scroll_phase =
                    (phase + f64::from(dt) * 1000. / f64::from(ms.get())).fract();
            }
        }
        dirty
    }

    fn exposed(
        &self,
        i: usize,
        body: &Body,
        above: &[SceneBlob],
        monitor: Rect,
        theme: Option<&Theme>,
    ) -> bool {
        let t = &self.tracks[i];
        let Some(page) = self.page_sample(t, body, self.timing.reduced, false) else {
            return false;
        };
        if page.opacity <= 0. {
            return false;
        }
        let (mut rect, scale) = self.sample(t, body, self.timing.reduced, false);
        rect.y += page.offset_y;
        if rect.width <= 0.
            || rect.height <= 0.
            || matches!(&t.item.paint, Paint::Canvas(c) if c.scale_to(rect).is_none())
        {
            return false;
        }
        // 前景端盖可能包住整圆而没包住外接矩形。内置线宽至少为 2 DIP，
        // 主题指定的线宽由 Ring::stroke 限至半径，小表盘仍能留下弧线。
        if matches!(t.item.paint, Paint::Spinner(_)) {
            let center = rect.midpoint();
            let radius = rect.width.min(rect.height) * 0.5;
            if (radius <= scale && theme.is_none_or(|t| t.controls.spinner.stroke_width.is_none()))
                || above
                    .iter()
                    .any(|b| b.opacity == 1. && b.contour.sdf(center) <= -radius)
            {
                return false;
            }
            rect = Rect::around(center, Size::new(2. * radius, 2. * radius));
        } else if above
            .iter()
            .any(|b| b.opacity == 1. && b.contour.ink_distance(rect) <= 0.)
        {
            return false;
        }
        // 与绘制入口一致，视口边缘保留三倍模糊半径和 1 DIP 抗锯齿余量。
        let pad = 18. * t.blur.value.max(0.) + 1.;
        rect.right() > monitor.x
            && rect.x < monitor.right()
            && rect.bottom() > monitor.y
            && rect.y < monitor.bottom()
            && page
                .clip
                .is_none_or(|v| rect.bottom() + pad > v.y && rect.y - pad < v.bottom())
            && (t.blur.value > 0.
                || !self.tracks[i + 1..]
                    .iter()
                    .any(|front| self.covers_ink(front, body, rect, t.item.path.slot, theme)))
    }

    fn covers_ink(
        &self,
        t: &Track,
        body: &Body,
        rect: Rect,
        slot: Slot,
        theme: Option<&Theme>,
    ) -> bool {
        let canvas = match &t.item.paint {
            Paint::Canvas(c) if c.scroll.is_none() => Some(c),
            Paint::Image(image, ImageFit::Cover | ImageFit::Stretch)
            | Paint::Template(image, ImageFit::Cover | ImageFit::Stretch, _)
                if image.opaque =>
            {
                None
            }
            Paint::Surface(_) => None,
            _ => return false,
        };
        // 翻页渐隐区不是实心遮挡；只有无页遮罩、完全不透明的图层能截停下层动画。
        if t.blob != body.id
            || t.blur.value > 0.
            // 着色器可单独采样背景切片，正文不能截停另一张纹理上的滚动。
            || self.custom_composite && slot.is_background() && !t.item.path.slot.is_background()
            || self
                .page_sample(t, body, self.timing.reduced, false)
                .is_none_or(|p| p.opacity != 1. || p.clip.is_some())
        {
            return false;
        }
        let (bounds, scale) = self.sample(t, body, self.timing.reduced, false);
        let Some(canvas) = canvas else {
            // 先排除互不覆盖的图元，只有完整覆盖时才需要解析模板或底面的透明度。
            if !t.item.path.slot.is_background() {
                let radius =
                    (t.geom.radius.value * scale).min(bounds.width.min(bounds.height) * 0.5);
                if Contour::new(bounds, radius, 2.).ink_distance(rect.outset(1.)) > 0. {
                    return false;
                }
            } else if !slot.is_background() {
                return false;
            }
            return match &t.item.paint {
                Paint::Template(_, _, color) => color.resolve(theme, Usage::Icon).a == 255,
                Paint::Surface(color) => color.resolve(theme, Usage::Fill).a == 255,
                _ => true,
            };
        };
        if canvas.scale_to(bounds).is_none() {
            return false;
        }
        // 背景各层共用同一轮廓裁剪，且始终在正文之后。
        if t.item.path.slot.is_background() {
            return slot.is_background()
                && covers(
                    &canvas.ops,
                    Rect::new(0., 0., canvas.width, canvas.height),
                    theme,
                );
        }
        // 先检查实际裁剪框，留出抗锯齿边缘；再按绘制时的两轴缩放反算局部墨迹。
        let r = rect.outset(1.);
        if !bounds.contains(r.x, r.y) || !bounds.contains(r.right(), r.bottom()) {
            return false;
        }
        let sx = canvas.width / bounds.width;
        let sy = canvas.height / bounds.height;
        let ink = Rect::new(
            (r.x - bounds.x) * sx,
            (r.y - bounds.y) * sy,
            r.width * sx,
            r.height * sy,
        );
        // 裁剪不移动原点。每一层都须包含全部墨迹，描边和路径的包围盒不能证明遮挡。
        fn covers(ops: &[CanvasOp], ink: Rect, theme: Option<&Theme>) -> bool {
            ops.iter().any(|op| match *op {
                CanvasOp::Clip { rect, ref ops } => {
                    rect.contains(ink.x, ink.y)
                        && rect.contains(ink.right(), ink.bottom())
                        && covers(ops, ink, theme)
                }
                CanvasOp::Rect {
                    rect,
                    corner,
                    color: CanvasBrush::Solid(color),
                } => {
                    color.resolve(theme, Usage::Fill).a == 255
                        && corner >= 0.
                        && 2. * corner <= rect.width.min(rect.height)
                        && Contour::new(rect, corner, 2.).ink_distance(ink) <= 0.
                }
                _ => false,
            })
        }
        covers(&canvas.ops, ink, theme)
    }

    pub fn move_to_monitor(&mut self, bodies: &[Body], moving: Option<Anchor>) {
        for pager in &mut self.pagers {
            if moving.is_none_or(|a| pager.blob.moves_with(a)) {
                pager.viewport.snap_to_target();
            }
        }
        self.tracks.retain_mut(|track| {
            if moving.is_some_and(|a| !track.blob.moves_with(a)) {
                return true;
            }
            let source_survives = bodies.iter().any(|b| b.id == track.blob);
            if let Some(next) = &mut track.handoff {
                let Some(dest) = bodies.iter().find(|b| b.id == next.blob) else {
                    return false;
                };
                next.center = dest.geom.center();
                if !source_survives {
                    // Only the incoming half of this reduced-motion fade survives the move.
                    track.alpha.snap(0.);
                    track.finish_handoff();
                }
            } else if !source_survives {
                return false;
            }
            track.geom.snap_to_target();
            track.fixed_center = None;
            true
        });
    }

    pub fn discard_expansion(&mut self) {
        self.pagers.clear();
        self.tracks.retain(|t| {
            !matches!(t.blob, BlobId::Expanded(_))
                && !t.blob.more()
                && !t.handoff.as_ref().is_some_and(|next| {
                    matches!(next.blob, BlobId::Expanded(_)) || next.blob.more()
                })
        });
    }

    pub fn forget_owner(&mut self, owner: &Owner) {
        self.tracks.retain(|t| &t.owner != owner);
        self.pagers.retain(|p| &p.owner != owner);
    }

    pub fn restore_sliders(&mut self, owner: &Owner) {
        for t in &mut self.tracks {
            if t.live && &t.owner == owner && matches!(t.item.paint, Paint::Slider(_)) {
                t.progress.target = value(&t.item.paint);
            }
        }
    }

    // 选中项仍可持有键盘焦点，但重复激活不产生点击。
    pub fn can_select(&self, owner: &Owner, node: &NodeId) -> bool {
        self.tracks.iter().any(|t| {
            t.live
                && &t.owner == owner
                && &t.item.id == node
                && matches!(&t.item.paint, Paint::Choice(o) if !o.selected && !o.disabled)
        })
    }

    // 用绘制时的实时几何换算指针，不能拿展开终点或上次的屏幕位置计算。
    pub fn slider(
        &mut self,
        body: &Body,
        reduced: bool,
        owner: &Owner,
        (node, path): &mut (NodeId, ViewPath),
    ) -> Option<(Rect, f32, &mut Spring)> {
        let i = self.tracks.iter().position(|t| {
            t.live
                && t.blob == body.id
                && &t.owner == owner
                && &t.item.id == node
                && self.current_page(owner, &t.item)
                && t.item.path.same_scope(path)
                && matches!(t.item.paint, Paint::Slider(_))
                && t.handoff.is_none()
                && t.alpha.target > 0.
        })?;
        let (rect, _) = self.sample(&self.tracks[i], body, reduced, true);
        let t = &mut self.tracks[i];
        // Key 可以随重排移动，松手事件须携带同代最新路径。
        if *path != t.item.path {
            path.clone_from(&t.item.path);
        }
        (rect.width > 0. && rect.height > 0.).then_some((
            rect,
            value(&t.item.paint),
            &mut t.progress,
        ))
    }

    pub fn retain_hidden_owners(&mut self, arbiter: &Arbiter) {
        self.tracks.retain(|t| match &t.owner {
            Owner::Overflow(_) => false,
            Owner::Activity(id) => arbiter.enabled(id),
            Owner::Alert(id) => arbiter.alert(id).is_some(),
        });
    }

    pub fn fullscreen_alert(&mut self, decision: &Decision) {
        // 后台常驻锚点仍接收快照；已移除的展开体和更多行不能在下一次穿透时闪回。
        self.tracks.retain(|t| match t.blob {
            BlobId::Expanded(_) => t.current_owner(decision),
            BlobId::Anchor(_) => {
                !t.blob.more()
                    && (!t.blob.fullscreen_visible(decision) || t.current_owner(decision))
            }
        });
    }

    pub fn sync(
        &mut self,
        plans: &[ContentPlan<'_>],
        bodies: &[Body],
        now: Duration,
        style: &Motion<'_>,
        blur: &[BlobId],
        open_page: HashMap<BlobId, u8>,
    ) -> bool {
        let reduced = style.reduced;
        let pages_changed = self.sync_pagers(plans, reduced, &open_page);
        let owners: HashSet<_> = self
            .tracks
            .iter()
            .filter(|t| t.live)
            .map(|t| t.owner.clone())
            .collect();
        let new_owners: HashSet<_> = plans.iter().map(|p| p.owner).collect();
        for (order, t) in self.tracks.iter_mut().enumerate() {
            t.seen = false;
            t.ink_visible = None;
            t.buffer_visible = None;
            t.paint_order = order;
        }
        let mut capsule_background = HashMap::new();
        // Moving existing tracks into paint order also preserves stack Z order after keyed reorders.
        let mut next = Vec::new();
        for plan in plans {
            let (blob, owner, layout) = (&plan.blob, plan.owner, plan.layout);
            let pager = self
                .pagers
                .iter()
                .find(|p| p.blob == *blob && &p.owner == owner);
            let morph = bodies.iter().find(|b| b.id == *blob).map(|b| b.shape);
            for p in &layout.primitives {
                // 按单元顺序选择每个胶囊的首个提供者，保留它的所有背景层。
                if p.path.slot == Slot::CapsuleBackground
                    && *capsule_background.entry(blob).or_insert(owner) != owner
                {
                    continue;
                }
                let local = plan.local(p.rect);
                // 路径包含 Slot，只能在同一 Presentation 内续接；跨呈现须有显式 Key。
                let into_page = pager.is_some_and(|page| p.page == Some(page.index));
                let scroll = matches!(p.paint, Paint::ScrollText(_));
                let same = |t: &Track| {
                    !t.seen
                        && t.owner == *owner
                        && matches!(t.item.paint, Paint::ScrollText(_)) == scroll
                        // 正文 Key 区分阅读位置；同代同一 bottom 视口换文档时不能叠画或重播入场。
                        && (t.item.id == p.id
                            || scroll && t.live && t.blob == *blob && t.item.path == p.path)
                        && (t.item.page == p.page
                            || into_page && t.item.page.is_none() && t.blob == *blob)
                        // 同一 Activity 可同时给停靠区和侧边读数铺底，背景只能在原 Blob 续接。
                        && (t.blob == *blob
                            || matches!(owner, Owner::Activity(_)) && !p.path.slot.is_background())
                };
                let index = self
                    .tracks
                    .iter()
                    .position(|t| same(t) && t.live)
                    .or_else(|| {
                        self.tracks
                            .iter()
                            .position(|t| same(t) && t.item.paint == p.paint)
                    });
                let fx = if blur.contains(blob) {
                    Effect::Blur
                } else if matches!(blob, BlobId::Expanded(_)) {
                    Effect::Expanded
                } else if owners.contains(owner) {
                    Effect::Fade
                } else {
                    Effect::Activity
                };
                // 隐藏页和全透明节点跳过入场；重交同一行时保留已经读过的时间。
                let hidden = pager.is_some_and(|pager| pager.hidden(p));
                if hidden
                    || p.opacity == 0.
                        && index.is_some_and(|i| {
                            let alpha = &self.tracks[i].alpha;
                            alpha.value == 0. && alpha.velocity() == 0.
                        })
                {
                    let mut t = Track::new(plan, p, local, fx, now, style);
                    if let Some(i) = index {
                        let mut old = self.tracks.swap_remove(i);
                        // 键盘翻页通知可能早于首帧，尚未露出的下一页也要和视口同步伸缩。
                        if hidden && pager.is_some_and(|p| !p.viewport.settled()) {
                            t.geom = old.geom;
                            t.target_geometry(local, p);
                            t.morph = morph.unwrap_or(t.morph);
                        }
                        old.finish_visible_interval(now);
                        old.sync_scroll(&p.paint);
                        t.scroll_phase = old.scroll_phase;
                    }
                    t.snap_appearance();
                    next.push(t);
                    continue;
                }
                if let Some(index) = index {
                    let t = &mut self.tracks[index];
                    let moved = t.blob != *blob;
                    let same_canvas = matches!((&t.item.paint, &p.paint),
                        (Paint::Canvas(a), Paint::Canvas(b)) if a.same_ink(b));
                    let changed = !same_canvas && p.paint != t.item.paint;
                    // 仅同类内容可由新快照指定直切；None 表示不参与，即使同 Key 也保留原过渡。
                    let direct = |old: &Paint| match (old, &p.paint) {
                        (Paint::Text(_), Paint::Text(b)) => {
                            Some(b.text.transition == Some(ContentTransition::Instant))
                        }
                        (Paint::ScrollText(_), Paint::ScrollText(_)) => Some(true),
                        // 底面和配套前景同帧换色，避免淡换时短暂露出错误的底色。
                        (Paint::Surface(_), Paint::Surface(_))
                        | (Paint::Spinner(_), Paint::Spinner(_)) => Some(true),
                        (Paint::Symbol(a), Paint::Symbol(b))
                            if a.id == b.id
                                && a.size == b.size
                                && a.badge.is_some() == b.badge.is_some() =>
                        {
                            Some(true)
                        }
                        (Paint::Template(a, x, _), Paint::Template(b, y, _))
                            if x == y && a.source_hash == b.source_hash =>
                        {
                            Some(true)
                        }
                        (Paint::Canvas(_), Paint::Canvas(b)) => Some(b.instant),
                        (Paint::Series(a), Paint::Series(b)) if a.kind == b.kind => Some(b.instant),
                        _ => None,
                    };
                    let instant = changed && direct(&t.item.paint) == Some(true);
                    let texts = match (&t.item.paint, &p.paint) {
                        (Paint::Text(a), Paint::Text(b)) => Some((a, b)),
                        _ => None,
                    };
                    let rolling = !reduced
                        && texts.is_some_and(|(a, b)| {
                            !a.cells.is_empty()
                                && !b.cells.is_empty()
                                && a.text.style == b.text.style
                                // 主题切换可能改变行高，旧字格的滚动距离不能沿用。
                                && a.metrics.line_height == b.metrics.line_height
                        });
                    let replace_text =
                        !moved && texts.is_some_and(|(a, b)| a.text.content != b.text.content);
                    // 降低动态效果时仅开关变值才淡换两端；按钮换色须沿用轨道，否则首帧会丢失松手命中。
                    let progress = match (&t.item.paint, &p.paint) {
                        (
                            Paint::Progress(_) | Paint::ProgressBar(_),
                            Paint::Progress(_) | Paint::ProgressBar(_),
                        ) => indeterminate(&t.item.paint) == indeterminate(&p.paint),
                        (Paint::PageIndicator { .. }, Paint::PageIndicator { .. })
                        | (Paint::Ring(_), Paint::Ring(_))
                        | (Paint::Slider(_), Paint::Slider(_))
                        | (Paint::Button(_), Paint::Button(_))
                        | (Paint::Segmented(..), Paint::Segmented(..))
                        | (Paint::Choice(_), Paint::Choice(_)) => true,
                        (Paint::Toggle(a), Paint::Toggle(b)) => !reduced || a.value == b.value,
                        _ => false,
                    };
                    // 默认只对同类、等长序列逐点跟随。直切和降动效都不移动采样点。
                    let series = !instant
                        && !reduced
                        && matches!((&t.item.paint, &p.paint),
                        (Paint::Series(a), Paint::Series(b))
                            if a.kind == b.kind && a.samples.len() == b.samples.len());
                    let migration = moved
                        && (matches!(t.blob, BlobId::Expanded(_))
                            || matches!(blob, BlobId::Expanded(_))
                            || reduced && t.blob.more() && blob.more());
                    let minimal_switch = !migration
                        && (t.item.path.slot == Slot::Minimal) != (p.path.slot == Slot::Minimal);
                    // 文字复用原轨道和字号弹簧，包括淡入、富文本和 Minimal 切换。
                    let replacement = texts.is_none()
                        && (minimal_switch || changed && !(instant || progress || series || moved));
                    if reduced && (migration || t.handoff.is_some()) {
                        let center = bodies
                            .iter()
                            .find(|b| b.id == *blob)
                            .expect("migration destination has a Body")
                            .geom
                            .target_rect()
                            .midpoint();
                        // A reversal can brighten the source again only if it is
                        // already the requested presentation at the same endpoint.
                        let returning = !moved
                            && !changed
                            && t.geom.rect() == local
                            && t.fixed_center == Some(center)
                            && t.handoff
                                .as_ref()
                                .is_some_and(|h| h.blob != *blob && h.source_font_size.is_none());
                        if !returning {
                            let mut t = self.tracks.swap_remove(index);
                            t.migrating = true;
                            if t.fixed_center.is_none()
                                && let Some(body) = bodies.iter().find(|b| b.id == t.blob)
                            {
                                t.fixed_center = Some(body.geom.center());
                            }
                            t.geom = BoxMotion::new(t.geom.rect(), t.geom.radius.value);
                            t.alpha.target = 0.;
                            t.start = None;
                            t.handoff = Some(Box::new(Handoff {
                                blob: *blob,
                                item: p.clone(),
                                local,
                                source_font_size: t
                                    .handoff
                                    .as_ref()
                                    .and_then(|previous| previous.source_font_size),
                                center,
                            }));
                            t.seen = true;
                            t.live = true;
                            self.tracks
                                .retain(|layer| layer.owner != *owner || layer.item.id != p.id);
                            next.push(t);
                            continue;
                        }
                    }
                    if replacement {
                        let replacing = !minimal_switch
                            && direct(&t.item.paint).is_some()
                            && (t.replacing || t.alpha.value >= t.item.opacity * 0.5);
                        let fx = Effect::Fade;
                        t.exit(fx, style);
                        t.fixed_center = None;
                        t.seen = true;
                        // A → B → A reverses the existing A layer at its live velocity.
                        let mut incoming = if let Some(i) = self.tracks.iter().position(|t| {
                            same(t) && !t.live && t.blob == *blob && t.item.paint == p.paint
                        }) {
                            let mut returning = self.tracks.swap_remove(i);
                            returning.target_geometry(local, p);
                            returning.item = p.clone();
                            returning.exit_clip = None;
                            returning.fixed_center = None;
                            returning.alpha.target = p.opacity;
                            returning.scale.target = 1.;
                            returning.blur.target = 0.;
                            returning.start = None;
                            returning.effect = fx;
                            returning.live = true;
                            returning
                        } else {
                            Track::new(plan, p, local, fx, now, style)
                        };
                        incoming.replacing = replacing;
                        next.push(incoming);
                        continue;
                    } else {
                        let mut t = self.tracks.swap_remove(index);
                        let keep_destination = reduced
                            && !moved
                            && t.handoff.is_none()
                            && bodies.iter().any(|b| {
                                b.id == *blob
                                    && t.fixed_center == Some(b.geom.target_rect().midpoint())
                            });
                        t.handoff = None;
                        if !keep_destination {
                            t.fixed_center = None;
                        }
                        if moved {
                            t.migrating = migration;
                            self.tracks
                                .retain(|layer| layer.owner != *owner || layer.item.id != p.id);
                            if let (Some(old), Some(new)) = (
                                bodies.iter().find(|b| b.id == t.blob),
                                bodies.iter().find(|b| b.id == *blob),
                            ) {
                                t.rebase(old, new, reduced);
                            }
                            t.morph = if !migration {
                                Morph::Merge
                            } else if matches!(blob, BlobId::Expanded(_)) {
                                // 换主时跟随当前展开体的重排弹簧，首次入场则随展开弹簧。
                                morph.unwrap_or(Morph::Expand)
                            } else {
                                Morph::Collapse
                            };
                            t.blob = *blob;
                        } else if let Some(morph) = morph {
                            t.morph = morph;
                        }
                        if moved || changed && matches!(p.paint, Paint::Text(_)) {
                            // 字号独立于徽标外框。直接续接 DIP 速度，极小目标字号不会放大弹簧行程。
                            let size = font_size(&p.paint).unwrap_or_default();
                            if reduced || size == 0. || t.font.target == 0. {
                                t.font.snap(size);
                            } else {
                                t.font.target = size;
                            }
                        }
                        // 同 Key 的非文字图元迁成文字时，不能继承上一个图元未结束的模糊或缩放。
                        if is_text(&p.paint) && !is_text(&t.item.paint) {
                            t.scale.snap(1.);
                            t.blur.snap(0.);
                        }
                        if t.alpha.target != p.opacity {
                            t.replacing = false;
                        }
                        if instant {
                            t.digits.columns.clear();
                            // 直切总要回收同类旧层；作者同时改透明度时仍保留独立的透明度弹簧。
                            self.tracks.retain(|old| {
                                old.live || !same(old) || direct(&old.item.paint).is_none()
                            });
                            if t.replacing {
                                t.snap_appearance();
                            }
                        } else if rolling
                            && changed
                            && let (Paint::Text(a), Paint::Text(b)) = (&t.item.paint, &p.paint)
                        {
                            t.digits.update(a, b);
                        } else if changed {
                            t.digits = digits(&p.paint, reduced);
                            if replace_text && t.alpha.target == p.opacity {
                                t.replace_text();
                            }
                        }
                        t.target_geometry(local, p);
                        if changed {
                            t.sync_scroll(&p.paint);
                        }
                        if p.paint.binding().is_some()
                            || instant && matches!(p.paint, Paint::Series(_))
                            || matches!(p.paint, Paint::Segmented(..)) && (reduced || !progress)
                        {
                            // 绑定值由帧时钟直接采样，不能再用弹簧追赶。直切波形与分段强调底同样直接落位。
                            t.progress.snap(value(&p.paint));
                        } else if changed || !t.live || !matches!(p.paint, Paint::Slider(_)) {
                            // 解除绑定后从当前读数续接数值弹簧；滑块等待回传时仍保留本地位置。
                            if let Some(binding) = t.item.paint.binding() {
                                t.progress.snap(binding.sample(now));
                            }
                            t.progress.target = value(&p.paint);
                        }
                        if changed {
                            if series
                                && let (Paint::Series(a), Paint::Series(b)) =
                                    (&t.item.paint, &p.paint)
                            {
                                // 首次变值才分配。后续快照仅改目标，保留中途打断时各点的速度。
                                if t.samples.is_empty() && a.samples != b.samples {
                                    t.samples.extend(a.samples.iter().copied().map(Spring::new));
                                }
                                for (point, target) in t.samples.iter_mut().zip(b.samples.iter()) {
                                    point.target = *target;
                                }
                            } else {
                                t.samples.clear();
                            }
                            // 首次出现的缓冲从当前进度端点接续，之后独立保留速度。
                            t.buffer = buffer(&p.paint).map(|target| {
                                let mut s = t.buffer.unwrap_or(t.progress);
                                s.target = target;
                                s
                            });
                        }
                        t.item = p.clone();
                        t.exit_clip = None;
                        if !t.live {
                            t.effect = fx;
                            t.start = None;
                        }
                        t.alpha.target = p.opacity;
                        t.scale.target = 1.;
                        t.blur.target = 0.;
                        t.live = true;
                        t.seen = true;
                        next.push(t);
                        continue;
                    }
                }
                next.push(Track::new(plan, p, local, fx, now, style));
            }
        }
        self.tracks.retain(|t| {
            let pager = self.pagers.iter().find(|p| p.blob == t.blob);
            if pager.is_some_and(|p| p.owns(t) && p.hidden(&t.item))
                || t.alpha.value == 0. && t.alpha.velocity() == 0.
            {
                return false;
            }
            // 换 Key、切换单元或 Alert 换主时不能迁移旧身份；新旧行框重合则由新文字直接接管。
            if matches!(t.item.paint, Paint::Text(_) | Paint::Choice(_)) {
                let r = t.geom.rect();
                for incoming in &mut next {
                    // 换分页器时旧可见页已脱离页坐标，只让新当前页接管，隐藏页不能吞掉退场文字。
                    let entering_page = t.item.page.is_none()
                        && pager.is_some_and(|p| {
                            p.owns(incoming) && incoming.item.page == Some(p.index)
                        });
                    if incoming.blob != t.blob
                        || incoming.item.page != t.item.page && !entering_page
                        || incoming.alpha.target == 0.
                        || incoming.migrating
                        || !matches!(incoming.item.paint, Paint::Text(_) | Paint::Choice(_))
                    {
                        continue;
                    }
                    let n = incoming.geom.rect();
                    if n.x < r.right() && n.right() > r.x && n.y < r.bottom() && n.bottom() > r.y {
                        if incoming.alpha.value == 0. {
                            incoming.snap_appearance();
                            incoming.replace_text();
                        }
                        return false;
                    }
                }
            }
            true
        });
        for t in &mut self.tracks {
            if !t.live {
                continue;
            }
            let fx = if blur.contains(&t.blob) {
                Effect::Blur
            } else if matches!(t.blob, BlobId::Expanded(_)) {
                if plans
                    .iter()
                    .any(|p| p.blob == t.blob && p.owner != &t.owner)
                {
                    Effect::Blur
                } else {
                    Effect::Expanded
                }
            } else if new_owners.contains(&t.owner) {
                Effect::Fade
            } else {
                Effect::Activity
            };
            t.exit(fx, style);
            t.fixed_center = if reduced && matches!(t.blob, BlobId::Expanded(_)) {
                bodies
                    .iter()
                    .find(|b| b.id == t.blob && b.presence == Presence::Retiring)
                    .map(|b| b.geom.center())
            } else {
                None
            };
        }
        // 续接时 swap_remove 会打乱剩余轨道；退场的多层背景须按上一帧的顺序淡出。
        self.tracks.sort_unstable_by_key(|t| t.paint_order);
        self.tracks.append(&mut next);
        // 起拖或合体时按轨道数预留上限，帧内只清空复用。
        if bodies
            .iter()
            .any(|b| b.id.detached() && (b.position == Morph::Drag || b.merge_into.is_some()))
        {
            self.merge_lines
                .reserve(self.tracks.len().saturating_sub(self.merge_lines.len()));
        }
        self.resume_visible_scroll(bodies);
        pages_changed
    }

    fn freeze_migrations(&mut self, bodies: &[Body]) {
        // Sample all ink before changing any parent Button's coordinate system.
        let samples: Vec<_> = self
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.migrating && t.live)
            .filter_map(|(i, t)| {
                let body = bodies.iter().find(|b| b.id == t.blob)?;
                Some((i, body, self.sample(t, body, false, false)))
            })
            .collect();
        for (i, body, (rect, scale)) in samples {
            let t = &mut self.tracks[i];
            t.handoff = Some(Box::new(Handoff {
                blob: t.blob,
                item: t.item.clone(),
                local: t.geom.target_rect(),
                center: body.geom.target_rect().midpoint(),
                source_font_size: font_size(&t.item.paint).map(|_| t.font.value.max(0.) * scale),
            }));
            // After the coupled mask splits, only the top containing Blob is visible.
            let source = bodies
                .iter()
                .filter(|other| {
                    other.id.anchor() == body.id.anchor()
                        && other.opacity.value > 0.
                        && other.contour(true).sdf(rect.midpoint()) <= 0.
                })
                .max_by_key(|other| other.z)
                .unwrap_or(body);
            let center = source.transform(true).0;
            t.blob = source.id;
            t.fixed_center = Some(source.geom.center());
            t.geom = BoxMotion::new(
                translated(rect, -center.x, -center.y),
                t.geom.radius.value * scale,
            );
            t.alpha.target = 0.;
        }
    }

    pub fn retime(
        &mut self,
        now: Duration,
        old: &Motion<'_>,
        new: &Motion<'_>,
        expansions: &[Expansion],
    ) {
        // 换主题只调整尚未兑现的期限，已经出场的墨迹从实时位置和速度续接。
        for t in &mut self.tracks {
            let Some(at) = t.start else { continue };
            let elapsed = if t.phase_entry
                && old.entry_in_period()
                && new.entry_in_period()
                && let Some(m) = expansions.iter().find(|m| m.anchor == *t.blob.anchor())
            {
                m.time * 1000.
            } else {
                old.elapsed_ms(now, at, t.effect.delay_ms(old))
            };
            t.start = new.deadline(now, t.effect.delay_ms(new) - elapsed);
        }
    }

    pub fn reduce(&mut self, style: &Motion<'_>, bodies: &[Body]) {
        let reduced = style.reduced;
        if reduced {
            self.freeze_migrations(bodies);
        }
        for t in &mut self.tracks {
            let body = bodies.iter().find(|b| b.id == t.blob);
            if reduced {
                if !t.live {
                    t.geom = BoxMotion::new(t.geom.rect(), t.geom.radius.value);
                    if let Some(b) = body.filter(|b| {
                        matches!(b.id, BlobId::Expanded(_)) && b.presence == Presence::Retiring
                    }) {
                        t.fixed_center = Some(b.geom.center());
                    }
                }
                t.font.snap(t.font.target);
                t.scale.snap(1.);
                t.blur.snap(0.);
                t.button_scale.snap(1.);
                if matches!(t.item.paint, Paint::Toggle(_) | Paint::ScrollText(_)) {
                    t.progress.snap(t.progress.target);
                }
                if let Paint::Series(s) = &mut t.item.paint {
                    // 降动效热切换时冻结屏幕上的形状。随后与目标快照做普通淡换，不能跳到终点。
                    if !t.samples.iter().all(Spring::is_settled) {
                        s.samples = t.samples.iter().map(|sample| sample.value).collect();
                    }
                    t.samples.clear();
                    s.progress = t.progress.value;
                    t.progress.snap(s.progress);
                }
                t.start = None;
                // 切换后数字不再位移，直接交给目标整行，避免把上下两字叠回同一格。
                if !t.digits.settled() {
                    t.replace_text();
                }
                t.digits.columns.clear();
            } else {
                if let Some(size) = t.handoff.take().and_then(|h| h.source_font_size)
                    && let Some(target) = font_size(&t.item.paint)
                {
                    t.font = Spring::with_velocity(size, target, 0.);
                }
                if let Some(fixed) = t.fixed_center.take()
                    && let Some(b) = body
                {
                    t.geom.x.value += fixed.x - b.geom.x.value;
                    t.geom.y.value += fixed.y - b.geom.y.value;
                }
                if t.digits.columns.is_empty() {
                    t.digits = digits(&t.item.paint, false);
                }
                if !t.live {
                    let (scale, blur, ..) = t.effect.values(false, style, &t.item.paint);
                    t.scale.target = scale;
                    t.blur.target = blur / 6.;
                }
            }
        }
    }
    pub fn feedback(
        &mut self,
        hover: Option<(&BlobId, &Owner, &NodeId)>,
        press: Option<(&BlobId, &Owner, &NodeId)>,
        reduced: bool,
        press_scale: f32,
    ) {
        // 只驱动会绘制反馈的控件；开关迁回只读锚点后也要释放原来的悬停和按压。
        for t in self.tracks.iter_mut().filter(|t| {
            matches!(
                t.item.paint,
                Paint::Button(_) | Paint::Toggle(_) | Paint::Choice(_) | Paint::Slider(_)
            )
        }) {
            let id = Some((&t.blob, &t.owner, &t.item.id));
            t.feedback.target = if !t.live || !t.item.paint.interactive() {
                0.
            } else if id == press {
                2.
            } else if id == hover {
                1.
            } else {
                0.
            };
            t.button_scale.target = if t.feedback.target == 2.
                && !reduced
                && matches!(
                    t.item.paint,
                    Paint::Button(_) | Paint::Toggle(_) | Paint::Choice(_)
                ) {
                press_scale
            } else {
                1.
            };
        }
    }
    pub fn deadline(&self, fullscreen: Option<&Decision>) -> Option<Duration> {
        self.tracks
            .iter()
            .filter(|t| fullscreen.is_none_or(|d| t.blob.fullscreen_visible(d)))
            .filter_map(|t| t.start)
            .chain(self.timing.next)
            .min()
    }
    pub fn settled(&self, fullscreen: Option<&Decision>) -> bool {
        !self.timing.cycling
            && self
                .pagers
                .iter()
                .filter(|p| fullscreen.is_none_or(|d| p.blob.fullscreen_visible(d)))
                .all(Pager::settled)
            && self
                .tracks
                .iter()
                .filter(|t| fullscreen.is_none_or(|d| t.blob.fullscreen_visible(d)))
                .all(Track::settled)
    }
    pub fn blob_settled(&self, blob: &BlobId, now: Duration) -> bool {
        self.pager(*blob).is_none_or(Pager::settled)
            && self
                .tracks
                .iter()
                .filter(|t| t.blob == *blob || t.handoff.as_ref().is_some_and(|h| h.blob == *blob))
                .all(|t| t.settled() && t.start.is_none_or(|at| now < at))
    }

    pub fn more_moving(&self, body: &Body) -> bool {
        // 调序时别行的墨迹也可能穿过当前行，不能把点击交给下面的新主人。
        self.tracks.iter().any(|t| {
            t.blob.more()
                && t.blob.anchor().parent() == body.id.anchor().parent()
                && (t.handoff.is_some()
                    || t.live && (t.geom.y.value - t.geom.y.target).abs() > 1.
                    || t.blob == body.id
                        && Some(&t.owner) != body.owner.as_ref()
                        && t.alpha.value > 0.01)
        })
    }

    /// Screen bounds which the moving source mask still needs to cover.
    pub fn fading_ink(&self, body: &Body) -> Option<Rect> {
        self.tracks
            .iter()
            .filter(|t| {
                t.blob == body.id
                    && t.alpha.value > 0.
                    && t.fixed_center.is_some()
                    && (t.handoff.is_some() || !t.live)
            })
            .map(|t| {
                let p = t.center(body, true);
                translated(t.geom.rect(), p.x, p.y)
            })
            .reduce(Rect::union)
    }

    /// Keep the departing ink over its original slot until it clears the row.
    /// A very short work area can place the destination in the row itself.
    pub fn crosses_anchor(&self, source: &Body, dest: &Body, reduced: bool) -> bool {
        if reduced {
            return self
                .tracks
                .iter()
                .any(|t| t.live && t.handoff.as_ref().is_some_and(|next| next.blob == dest.id));
        }
        // 只等墨迹离开单元行，不再等它穿过胶囊外缘的留白。竖排行合并后仍覆盖整列。
        let Some(band) = source
            .segments
            .iter()
            .map(|s| source.segment(s, false).rect)
            .reduce(Rect::union)
        else {
            return false;
        };
        let target = dest.geom.target_rect();
        if target.y < band.bottom() && target.bottom() > band.y {
            return false;
        }
        let (center, _, sy) = dest.transform(false);
        self.tracks
            .iter()
            .filter(|t| t.blob == dest.id && t.live && t.migrating)
            .any(|t| {
                let local = t.geom.rect();
                (!dest.geom.y.is_settled() || !t.geom.y.is_settled() || !t.geom.height.is_settled())
                    && center.y + local.y * sy < band.bottom()
                    && center.y + local.bottom() * sy > band.y
            })
    }

    pub fn advance(
        &mut self,
        frame_dt: f32,
        dt: f32,
        now: Duration,
        style: &Motion<'_>,
        bodies: &[Body],
        expansions: &[Expansion],
    ) {
        let reduced = style.reduced;
        let springs = style.springs;
        for p in &mut self.pagers {
            let preset = if reduced {
                springs.reduced_content
            } else if p.drag_origin.is_some() {
                springs.drag
            } else {
                springs.wheel
            };
            p.position
                .advance_scaled(frame_dt, preset, style.normalized);
            // 顶行重排时用与页内容相同的弹簧推进裁剪和行程，避免两页短暂重叠。
            if !p.viewport.settled() {
                let morph = if reduced {
                    springs.reduced_morph
                } else {
                    bodies
                        .iter()
                        .find(|b| b.id == p.blob)
                        .map_or(springs.morph_retarget, |b| b.shape.preset(springs))
                };
                let phase = expansions
                    .iter()
                    .find(|m| !reduced && m.anchor == *p.blob.anchor())
                    .map_or(frame_dt, |m| m.dt);
                p.viewport
                    .advance(phase, morph, morph, Size::default(), style.dip);
            }
        }
        // 合成器停帧时不补时；用有界双精度相位，长时间运行不损失高刷分辨率。
        if !reduced && self.timing.cycling && dt.is_finite() && dt > 0. {
            // 只累计圈数，换主题改周期时保留当前角度和短条位置。
            let step = |ms| f64::from(dt) * 1000. / f64::from(ms);
            self.phase = (self.phase + step(style.transitions.spinner_period_ms)).fract();
            self.sweep_phase = (self.sweep_phase + step(style.transitions.sweep_period_ms)).fract();
            self.sweep = Preset::sweep(self.sweep_phase);
        }
        for t in &mut self.tracks {
            if reduced && t.waiting_for_destination(bodies) {
                continue;
            }
            // 同帧可有多组墨迹离开原单元，横向冻结和坐标换算只跟随自己的锚点。
            let motion = expansions.iter().find(|m| m.anchor == *t.blob.anchor());
            let departure = motion.and_then(|m| m.departing);
            let departing_ink =
                if !reduced && t.live && t.migrating && matches!(t.blob, BlobId::Expanded(_)) {
                    departure.and_then(|before| {
                        bodies
                            .iter()
                            .find(|b| b.id == t.blob)
                            .map(|b| (before, b.axes(reduced)[0]))
                    })
                } else {
                    None
                };
            if let Some((before, _)) = departing_ink {
                before.rebase(&mut t.geom.x, AxisTransform::SCREEN);
            }
            let waiting = departure.is_some() && matches!(t.blob, BlobId::Anchor(_))
                || departing_ink.is_some();
            t.geom.hold_horizontal(waiting);
            t.advance(frame_dt, now, style, motion.filter(|_| !reduced), bodies);
            if let Some((_, after)) = departing_ink {
                AxisTransform::SCREEN.rebase(&mut t.geom.x, after);
            }
            if (t.migrating || t.fixed_center.is_some())
                && t.handoff.is_none()
                && departing_ink.is_none()
                && t.geom.settled()
            {
                let body_settled = bodies.iter().any(|b| b.id == t.blob && b.geom.settled());
                if reduced || body_settled {
                    t.migrating = false;
                }
                if t.live && body_settled {
                    t.fixed_center = None;
                }
            }
        }
        self.tracks
            .retain(|t| t.live || t.alpha.value != 0. || !t.alpha.is_settled());
    }

    /// 屏幕坐标下的墨迹范围和继承按钮、单元变换后的样式缩放。
    fn sample(&self, t: &Track, body: &Body, reduced: bool, hit_test: bool) -> (Rect, f32) {
        if t.item.path.slot.is_background() {
            return (body.contour(reduced).rect(), 1.);
        }
        let center = t.center(body, reduced);
        let (_, sx, sy) = body.transform(reduced);
        let local = t.geom.rect();
        let mut rect = Rect::new(
            center.x + local.x * sx,
            center.y + local.y * sy,
            local.width * sx,
            local.height * sy,
        );
        if hit_test && (t.item.paint.blocks_input() || t.alert_control()) {
            // 遮挡和接管使用同一块热区，入场缩放不能让边缘点击穿透到提醒本体。
            return (rect, sy);
        }
        // 欠阻尼缩放越过零时禁止镜像，命中与绘制使用同一正倍率。
        let appearance = t.scale.value.max(f32::EPSILON);
        if hit_test && matches!(t.item.paint, Paint::Button(_)) {
            // 沿用实时布局，但按钮和所在单元的按压收缩不能把静止指针挤出热区。
            return (scaled(rect, rect.midpoint(), appearance), appearance * sy);
        }
        if hit_test && matches!(&t.item.paint, Paint::Canvas(c) if c.hover) {
            let scale = if t.replacing { 1. } else { appearance };
            return (scaled(rect, rect.midpoint(), scale), scale * sy);
        }
        let mut ancestor = t.item.parent_button.as_ref();
        let mut inherited_scale = 1.;
        while let Some(parent) = ancestor
            && let Some(b) = self
                .tracks
                .iter()
                .find(|b| b.blob == t.blob && b.owner == t.owner && b.item.id == *parent && b.live)
        {
            let c = b.geom.center();
            rect = scaled(
                rect,
                Point::new(center.x + c.x * sx, center.y + c.y * sy),
                b.button_scale.value.max(f32::EPSILON),
            );
            inherited_scale *= b.button_scale.value.max(f32::EPSILON);
            ancestor = b.item.parent_button.as_ref();
        }
        let segment = body.segments.iter().find(|s| s.owner == t.owner);
        if let Some(segment) = segment.filter(|s| s.scale.value != 1.) {
            let segment = body.segment(segment, reduced);
            rect = scaled(rect, segment.rect.midpoint(), segment.scale);
            inherited_scale *= segment.scale;
        }
        // 开关和分段选项命中直接采样按压前的胶囊。逆算缩放会在像素中心恰落边界时丢失精度。
        let scale = if hit_test && matches!(t.item.paint, Paint::Toggle(_) | Paint::Choice(_)) {
            appearance
        } else {
            appearance * t.button_scale.value.max(f32::EPSILON)
        };
        let rect = scaled(rect, rect.midpoint(), scale);
        (rect, scale * sy * inherited_scale)
    }

    fn merge_line(&self, t: &Track, body: &Body) -> Option<Rect> {
        let Paint::Text(run) = &t.item.paint else {
            return None;
        };
        if run.natural_width <= 0.
            || run.text.scroll.is_some()
            || t.migrating
            || !matches!(t.owner, Owner::Activity(_))
            || t.opacity(body, false) <= 0.
        {
            return None;
        }
        // 与 DirectWrite 共用排版框左沿、字号倍率和行高裁剪；实时 View 宽度只决定中心。
        let (rect, scale) = self.sample(t, body, self.timing.reduced, false);
        let scale = scale * (t.font.value.max(0.) / run.metrics.size);
        let height = run.metrics.line_height.min(t.item.rect.height) * scale;
        let center = rect.midpoint();
        Some(Rect::new(
            center.x - t.item.rect.width * scale * 0.5,
            center.y - height * 0.5,
            run.natural_width.min(t.item.rect.width) * scale,
            height,
        ))
    }

    pub fn avoid_merge_text_overlap(&mut self, bodies: &mut [Body], visible: &[SceneBlob]) -> bool {
        let restore = !self.merge_lines.is_empty();
        self.merge_lines.clear();
        // 以吸附状态为准：深重叠和降动效仍相连，断桥后回缩的液锥不算连接。
        for b in bodies
            .iter()
            .filter(|b| b.id.detached() && b.bridge.connected)
        {
            let Some(target) = b.bridge.target else {
                continue;
            };
            if (b.position != Morph::Drag && b.merge_into != Some(target))
                || !visible.iter().any(|blob| blob.id == b.id)
                || !visible.iter().any(|blob| blob.id == BlobId::Anchor(target))
            {
                continue;
            }
            for (i, t) in self.tracks.iter().enumerate() {
                if t.blob == b.id
                    && let Some(line) = self.merge_line(t, b)
                {
                    self.merge_lines.push((BlobId::Anchor(target), i, line));
                }
            }
        }
        if !restore && self.merge_lines.is_empty() {
            return false;
        }
        let mut changed = false;
        for i in 0..self.tracks.len() {
            let t = &self.tracks[i];
            let mut lines = self
                .merge_lines
                .iter()
                .filter(|(id, ..)| *id == t.blob)
                .peekable();
            if !t.merge_hidden && lines.peek().is_none() {
                continue;
            }
            let Some(b) = bodies.iter_mut().find(|b| b.id == t.blob) else {
                self.tracks[i].merge_hidden = false;
                continue;
            };
            let hidden = b.accepts_drop()
                && self.merge_line(t, b).is_some_and(|rect| {
                    lines.any(|&(_, source, line)| {
                        let r = rect.intersection(line);
                        r.width > 0. && r.height > 0. && t.owner != self.tracks[source].owner
                    })
                });
            if t.merge_hidden != hidden {
                self.tracks[i].merge_hidden = hidden;
                // 降动效下两锚点独立缓存，源移动也可能改变静止目标的正文。
                b.invalidate_content();
                changed = true;
            }
        }
        changed
    }

    pub fn draw<'a>(&'a self, body: &'a Body, reduced: bool, draw: impl FnMut(DrawCommand<'a>)) {
        self.visit(body, reduced, false, draw);
    }

    pub fn visit<'a>(
        &'a self,
        body: &'a Body,
        reduced: bool,
        hit_test: bool,
        mut draw: impl FnMut(DrawCommand<'a>),
    ) {
        // 降动效下中断展开会冻结轮廓，退场仍需遮住尚未容纳的文字。
        let expanding = (matches!(body.id, BlobId::Expanded(_))
            && (!body.geom.settled() || reduced && body.presence == Presence::Retiring))
            .then(|| body.contour(reduced));
        // 按 Slot 预留迁移墨迹到目的地的路径；同一 Slot 的叠放仍由视图决定。
        let mut routes = [
            (Slot::Leading, None::<Rect>),
            (Slot::Center, None),
            (Slot::Trailing, None),
            (Slot::Bottom, None),
        ];
        if !reduced && expanding.is_some() {
            for t in self
                .tracks
                .iter()
                .filter(|t| t.migrating && t.live && t.alpha.value > 0.)
            {
                let (slot, area) = if t.blob == body.id {
                    (t.item.path.slot, t.geom.rect().union(t.geom.target_rect()))
                } else if body.presence == Presence::Retiring
                    && t.blob == BlobId::Anchor(*body.id.anchor())
                    && let Some((slot, dest, center)) = t.return_route
                {
                    let current = translated(
                        t.geom.rect(),
                        center.x - body.geom.x.value,
                        center.y - body.geom.y.value,
                    );
                    (slot, current.union(dest))
                } else {
                    continue;
                };
                if let Some((_, route)) = routes.iter_mut().find(|(s, _)| *s == slot) {
                    *route = Some(route.map_or(area, |r| r.union(area)));
                }
            }
        }
        for t in self.tracks.iter().filter(|t| t.blob == body.id) {
            if !hit_test && t.merge_hidden {
                continue;
            }
            let background = t.item.path.slot.is_background();
            let decoration = background || matches!(t.item.paint, Paint::Surface(_));
            if hit_test && decoration {
                continue;
            }
            let Some(page) = self.page_sample(t, body, reduced, hit_test) else {
                continue;
            };
            let mut alpha = page.opacity;
            let disabled = t.item.paint.blocks_input();
            let reserved =
                disabled || hit_test && (t.alert_control() || t.item.paint.editor().is_some());
            // 首帧淡入或跨 Slot 迁移暂时遮住正文时，保留命中占位以续接已获焦的编辑框。
            let keep_hit = hit_test && reserved && t.live && t.item.opacity > 0.;
            if alpha <= 0. && !keep_hit {
                continue;
            }
            let mut thumb_radius = 0.;
            let (mut rect, scale) = self.sample(t, body, reduced, hit_test);
            rect.y += page.offset_y;
            // 未迁移的字形随真实轮廓的内侧余量淡入淡出，底面仍按原有弹簧显现。
            let mut covered = true;
            if let Some(contour) = expanding
                && !background
                && !t.migrating
                && page.clip.is_none()
            {
                let mut coverage = crate::geometry::smoothstep(0., -8., contour.ink_distance(rect));
                for (slot, route) in &routes {
                    if let Some(r) = route
                        && *slot != t.item.path.slot
                    {
                        let local = t.geom.rect();
                        let gap = (local.x - r.right())
                            .max(r.x - local.right())
                            .max(local.y - r.bottom())
                            .max(r.y - local.bottom());
                        coverage = coverage.min(crate::geometry::smoothstep(4., 12., gap));
                    }
                }
                if matches!(
                    t.item.paint,
                    Paint::Text(_) | Paint::ScrollText(_) | Paint::Symbol(_)
                ) {
                    alpha *= coverage;
                    if alpha <= 0. && !keep_hit {
                        continue;
                    }
                }
                covered = coverage >= 0.5;
            }
            // 弹簧过冲可能把仍有目标尺寸的控件压至零；按滑块增厚前的实时面积判定。
            let has_area = rect.width > 0. && rect.height > 0.;
            // 滑块只沿中心线增厚，长度和命中映射不随按压缩放。
            let mut radius = t.geom.radius.value * scale;
            if matches!(t.item.paint, Paint::Slider(_)) {
                if !reduced {
                    let extra = t.feedback.value.clamp(0., 2.) * scale;
                    rect.y -= extra * 0.5;
                    rect.height += extra;
                    // 只有原本就是胶囊的轨道随增厚保持圆头，直角和小圆角保留布局采样。
                    if t.item.radius >= t.item.rect.height * 0.5 {
                        radius += extra * 0.5;
                    }
                }
                // 仅在拖动时长出定位点，松手即隐藏，避免悬停弹簧过冲或回落时露点。
                if t.live && t.feedback.target == 2. {
                    thumb_radius = scale
                        * if reduced {
                            5.
                        } else {
                            7. * (t.feedback.value - 1.).clamp(0., 1.)
                        };
                }
            }
            let frozen = t.handoff.as_ref().and_then(|h| h.source_font_size);
            let (font_size, type_ratio, ink_scale) = match &t.item.paint {
                Paint::Text(run) => {
                    let target = run.metrics.size;
                    match frozen {
                        Some(size) => (frozen, size / target, scale),
                        None => (None, 1., scale * (t.font.value.max(0.) / target)),
                    }
                }
                Paint::Symbol(_) => (Some(frozen.unwrap_or(t.font.value).max(0.)), 1., scale),
                _ => (None, 1., scale),
            };
            let visible = page.interactive
                && !decoration
                && has_area
                && t.live
                && t.handoff.is_none()
                && body.presence == Presence::Live
                && body.hidden.target > 0.;
            // 轮廓已容纳且淡入到目标的一半才接管，之前由控件遮挡提醒主操作。
            let interactive = visible
                && covered
                && !disabled
                && (!hit_test && !t.item.paint.interactive()
                    || t.item.opacity > 0. && alpha >= t.item.opacity * 0.5);
            let now = if self.static_preview {
                Duration::ZERO
            } else {
                self.timing.now
            };
            let progress = t.item.paint.binding().map_or_else(
                || t.progress.value.clamp(0., 1.),
                |binding| binding.sample(now),
            );
            let cmd = DrawCommand {
                blob: &body.id,
                owner: &t.owner,
                accent: t.item.accent,
                node: &t.item.id,
                path: &t.item.path,
                paint: &t.item.paint,
                now,
                text_offset: if reduced { None } else { t.text_offset },
                rect,
                // 换主题时圆角弹簧可能过冲，绘制和命中共用当前短边允许的范围。
                radius: radius.min(rect.capsule_radius()).max(0.),
                opacity: alpha,
                scale: ink_scale,
                font_size,
                blur: t.blur.value.max(0.) * 6.,
                layout_size: Size::new(
                    if matches!(t.item.paint, Paint::ScrollText(_)) {
                        t.item.rect.width - crate::layout::SCROLL_GUTTER
                    } else {
                        t.item.rect.width * type_ratio
                    },
                    t.item.rect.height * type_ratio,
                ),
                scroll_y: if let Paint::ScrollText(run) = &t.item.paint {
                    (t.scroll_y + t.progress.value).clamp(0., run.max_scroll(t.item.rect.height))
                } else {
                    0.
                },
                progress: match t.item.paint {
                    Paint::PageIndicator { index: None, .. } if t.live => self
                        .pager(t.blob)
                        .filter(|p| p.owns(t))
                        .map(Pager::progress),
                    Paint::ProgressBar(b) if b.indeterminate => {
                        Some(if reduced || self.static_preview {
                            0.5
                        } else {
                            self.sweep
                        })
                    }
                    Paint::Progress(_)
                    | Paint::ProgressBar(_)
                    | Paint::Slider(_)
                    | Paint::Ring(_)
                    | Paint::Toggle(_)
                    | Paint::Choice(_)
                    | Paint::Segmented(..)
                    | Paint::Series(_)
                    | Paint::PageIndicator { .. } => Some(progress),
                    _ => None,
                },
                phase: if matches!(t.item.paint, Paint::Canvas(_)) {
                    t.scroll_phase as f32
                } else {
                    self.phase as f32
                },
                samples: &t.samples,
                buffer: t.buffer.map(|b| b.value.clamp(progress, 1.)),
                thumb_radius,
                button_scale: t.button_scale.value.max(f32::EPSILON),
                button_feedback: if t.item.path.slot == Slot::Overflow {
                    body.segments
                        .iter()
                        .find(|s| s.owner == t.owner)
                        .map_or(0., |s| s.feedback.value.clamp(0., 2.))
                } else {
                    t.feedback.value.clamp(0., 2.)
                },
                button_state: if matches!(t.item.paint, Paint::Button(_)) {
                    t.progress.value.clamp(-1., 1.)
                } else {
                    0.
                },
                blocks_input: visible && !interactive && reserved && t.item.opacity > 0.,
                interactive,
                migrating: t.migrating,
                glyph: None,
                digit_window: None,
                page_clip: page.clip,
            };
            // 数字滚动只拆绘制，不拆命中；固定宽度读数的留白仍属于整段文字。
            let line = match cmd.paint {
                Paint::Text(run) if !hit_test && !t.digits.columns.is_empty() => {
                    run.metrics.line_height
                }
                _ => {
                    draw(cmd);
                    continue;
                }
            };
            let cell_scale = cmd.scale * type_ratio;
            let left = rect.midpoint().x - t.item.rect.width * cell_scale * 0.5;
            for col in &t.digits.columns {
                let window = Rect::new(
                    left + col.x * cell_scale,
                    rect.y,
                    col.width * cell_scale,
                    rect.height,
                );
                for g in [col.back, col.front].into_iter().flatten() {
                    let offset = g.offset.value;
                    let travel = offset.abs() / line;
                    if travel >= 1. {
                        continue;
                    }
                    draw(DrawCommand {
                        glyph: Some(g.ch),
                        rect: translated(window, 0., offset * cell_scale),
                        digit_window: (g.ch.is_ascii_digit()
                            && (col.back.is_some() || !g.offset.is_settled()))
                        .then_some(window),
                        opacity: cmd.opacity * (1. - travel),
                        ..cmd.clone()
                    });
                }
            }
        }
    }
}
