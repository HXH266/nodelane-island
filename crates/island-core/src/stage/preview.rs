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
    // 模拟工作区至少容纳 XL。自定义尺寸可扩大到 4K，避免极端请求撑爆离屏纹理。
    let (mut width, mut height, _) = ExpandedSize::Xl.dimensions(f32::MAX);
    let presentation = presentation.into();
    if level.is_none() && presentation == Mode::Standard(Presentation::Expanded) {
        let v = &response.views.expanded;
        width = v.width.unwrap_or(width).clamp(width, 3840.);
        height = v.height.unwrap_or(height).clamp(height, 2160.);
    }
    let width = width + 32.;
    let area = Rect::new(-width * 0.5, 0., width, 2. * TOP_MARGIN + 34. + 6. + height);
    let mut stage = Stage::new(
        Viewport {
            monitor: area,
            work: area,
        },
        false,
        measurer,
    );
    let presentation = match presentation {
        Mode::Standard(p) => p,
        Mode::Vertical => {
            if level.is_none() {
                stage.dock_position = DockPosition::LeftCenter;
            }
            Presentation::Compact
        }
    };
    stage.preview = Some(match level {
        Some(InterruptionLevel::Peek) => Presentation::Compact,
        Some(_) => Presentation::Expanded,
        None => presentation,
    });
    // 只冻结循环动效，保留完整动效下的锚点、液桥和形状。
    stage.content.static_preview = true;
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
