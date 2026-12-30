//! 偏好卡牌只消费独立 Stage 的静止帧，不向桌面或插件投递事件。
use super::*;
use crate::{TOP_MARGIN, prefs::PreviewResponse};

/// 仅预览选择方向，插件仍只接收三种 Presentation。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Standard(Presentation),
    Vertical,
}

impl From<Presentation> for Mode {
    fn from(p: Presentation) -> Self {
        Self::Standard(p)
    }
}

/// Alert 由打扰等级决定呈现；只有 Activity 使用指定的 Presentation。
pub fn settled<M: TextMeasurer>(
    response: &PreviewResponse,
    presentation: impl Into<Mode>,
    level: Option<InterruptionLevel>,
    measurer: M,
) -> Option<Stage<M>> {
    settled_with_theme(response, presentation, level, measurer, None)
}

/// 在排版前装入主题，让预览与桌面使用相同的字号、控件度量和局部配色。
pub fn settled_with_theme<M: TextMeasurer>(
    response: &PreviewResponse,
    presentation: impl Into<Mode>,
    level: Option<InterruptionLevel>,
    measurer: M,
    theme: Option<Arc<crate::theme::Theme>>,
) -> Option<Stage<M>> {
    let mode = presentation.into();
    let presentation = match (level, mode) {
        (None, Mode::Standard(p)) => p,
        (None, Mode::Vertical) | (Some(InterruptionLevel::Peek), _) => Presentation::Compact,
        (Some(_), _) => Presentation::Expanded,
    };
    // 保留内置 XL 的模拟工作区，只为本次展开体和锚点补足空间。
    let (mut width, xl_height, _) = ExpandedSize::Xl.dimensions(f32::MAX);
    let default = CapsuleMetrics::default();
    let default_reserve = 2. * TOP_MARGIN + default.compact_height + default.attachment_gap;
    let mut height = xl_height + default_reserve;
    if presentation == Presentation::Expanded {
        let v = &response.views.expanded;
        let layout = LayoutMetrics::get(theme.as_deref());
        let c = &layout.capsule;
        // 独立预览的 Alert 附着在 Idle 上，只有 Activity 能按轴覆盖档位尺寸。
        let (tier, anchor, w, h) = match level {
            None => (v.size, c.compact_height, v.width, v.height),
            Some(InterruptionLevel::Prominent) => (ExpandedSize::Xl, c.idle_height, None, None),
            Some(_) => (v.size, c.idle_height, None, None),
        };
        let metrics = layout.tier(tier);
        width = w.or(metrics.width).unwrap_or(width).clamp(width, 3840.);
        let body = match h {
            Some(_) => tier.preferred_size(w, h).height,
            None => metrics.height.unwrap_or(tier.dimensions(f32::MAX).1),
        };
        // 只向上取整主题的模拟工作区，避免分数 DIP 舍入后误判下方放不下。
        let reserve = 2. * TOP_MARGIN + anchor + c.attachment_gap;
        let mut needed = reserve + body;
        if theme.is_some() {
            needed = needed.ceil();
        }
        // 展开体限高 2160 DIP，极大的锚点或净距也不能突破原离屏纹理预算。
        height = needed.clamp(height, 2160. + reserve.min(default_reserve));
    }
    let width = width + 32.;
    let area = Rect::new(-width * 0.5, 0., width, height);
    let mut stage = Stage::new(
        Viewport {
            monitor: area,
            work: area,
        },
        false,
        measurer,
    );
    if level.is_none() && mode == Mode::Vertical {
        stage.dock_position = DockPosition::LeftCenter;
    }
    stage.preview = Some(presentation);
    // 只冻结循环动效，保留完整动效下的锚点、液桥和形状。
    stage.content.static_preview = true;
    if theme.is_some() {
        stage.set_theme(theme);
    }
    let id = ActivityId::new("preview", "preview");
    if let Some(level) = level {
        let mut alert = AlertSnapshot::new(id, response.views.clone());
        alert.accent = response.accent;
        let mut policy = PluginPolicy::default();
        policy.channels.insert(
            alert.channel.clone(),
            ChannelPolicy::Alert {
                level,
                enabled: true,
            },
        );
        stage.arbiter.apply_policy(alert.id.plugin.clone(), policy);
        stage
            .arbiter
            .command(HostCommand::Alert(Box::new(alert)), Duration::ZERO);
    } else {
        stage.arbiter.command(
            HostCommand::Upsert(Box::new(ActivitySnapshot {
                id: id.clone(),
                channel: DEFAULT_ACTIVITY_CHANNEL.into(),
                priority: 50,
                active: false,
                prevent_auto_hide: false,
                accent: response.accent,
                views: response.views.clone(),
            })),
            Duration::ZERO,
        );
        if presentation == Presentation::Expanded {
            stage.arbiter.click_activity(&id, Duration::ZERO);
        }
    }
    stage.sync(None);

    // 只推进本地弹簧，跳过绘制。须等延迟入场结束，但不能等 Alert 到期后误截 Idle。
    const STEP: Duration = Duration::from_millis(50);
    while stage.now + STEP < PEEK_DURATION {
        stage.advance(STEP.as_secs_f32(), stage.now + STEP);
        if stage.is_settled() && stage.animation_start().is_none() {
            return Some(stage);
        }
    }
    None
}
