//! Activities, Alerts, Channel policies and Placements exchanged between plugin threads and
//! the UI thread.
//!
//! Display rules follow ADR-0008 and ADR-0010: plugins publish intent, users override per Channel,
//! and the Arbiter decides what is shown.

use crate::{
    geometry::Point,
    view::{Color, Key, Size, View},
};
use std::{
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// Default stay of a `banner` Alert. Hovering the Expanded Blob pauses it.
pub const BANNER_DURATION: Duration = Duration::from_millis(3000);
/// Fixed stay of a `peek` Alert.
pub const PEEK_DURATION: Duration = Duration::from_millis(1500);
/// Longest wait of a `prominent` Alert for a user action.
pub const PROMINENT_MAX_DURATION: Duration = Duration::from_secs(30);
/// Default time a `banner` may wait in the queue before it expires.
pub const DEFAULT_ALERT_TTL: Duration = Duration::from_secs(10);
/// Remaining stay granted when the pointer leaves a paused `banner`.
pub const HOVER_RESUME_FLOOR: Duration = Duration::from_millis(450);
/// Time after the pointer leaves the Dock before a temporary `on_demand` Activity leaves the Dock.
pub const ON_DEMAND_LEAVE_DELAY: Duration = Duration::from_millis(3000);

/// Name of the implicit Activity Channel of plugins that declare none (`resident = "always"`).
pub const DEFAULT_ACTIVITY_CHANNEL: &str = "default";
/// Name of the implicit Alert Channel of plugins that declare none (`level = "banner"`).
pub const DEFAULT_ALERT_CHANNEL: &str = "alert";
/// 偏好试发共用真实渠道策略，使用独立前缀隔离业务 Alert 身份与回调。
pub const PREVIEW_ALERT_PREFIX: &str = "\0island/preview/";
/// Reserved Alert Channel used by the host itself (plugin error, watchdog, Safe Mode).
pub const HOST_ALERT_CHANNEL: &str = "host";

/// Plugin id plus a plugin-local id. Used for both Activities and Alerts.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ActivityId {
    pub plugin: Arc<str>,
    pub id: Arc<str>,
}

impl ActivityId {
    pub fn new(plugin: &str, id: &str) -> Self {
        Self {
            plugin: plugin.into(),
            id: id.into(),
        }
    }
}

/// Alerts share the identity shape of Activities but live in a separate namespace.
pub type AlertId = ActivityId;

/// The effective Presentation of a visible Activity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Presentation {
    Compact,
    Minimal,
    Expanded,
}

impl Presentation {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Minimal => "minimal",
            Self::Expanded => "expanded",
        }
    }
}

/// Plugin id plus Channel name. Channel names are unique within a plugin across kinds.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChannelId {
    pub plugin: Arc<str>,
    pub channel: Arc<str>,
}

impl ChannelId {
    pub fn new(plugin: &str, channel: &str) -> Self {
        Self {
            plugin: plugin.into(),
            channel: channel.into(),
        }
    }
}

/// Persisted center of a Detached Blob in normalized work-area coordinates `[0, 1]²`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    /// 宿主分配的显示器标识；旧记录没有标识时按主屏恢复。
    pub monitor: Option<u32>,
    /// 旧记录没有停靠边，恢复时仍按自由停放处理。
    pub edge: Option<crate::DockEdge>,
    /// 任务栏沿用底边两角的停放位置（fx 为 0 或 1），空隙失效时直接按原位置避让。
    pub taskbar: bool,
    pub fx: f32,
    pub fy: f32,
}

impl Placement {
    /// 任务栏的侧别和回退位置共用底边两角，读取旧坐标时也归到最近的一侧。
    pub fn on_taskbar(monitor: Option<u32>, fx: f32) -> Self {
        Self {
            monitor,
            edge: Some(crate::DockEdge::Bottom),
            taskbar: true,
            ..Self::clamped(fx.round(), 1.)
        }
    }

    pub fn clamped(fx: f32, fy: f32) -> Self {
        Self {
            monitor: None,
            edge: None,
            taskbar: false,
            fx: fx.clamp(0.0, 1.0),
            fy: fy.clamp(0.0, 1.0),
        }
    }
}

/// One Detached Blob's saved Placement, including members which have not republished yet.
#[derive(Clone, Debug, PartialEq)]
pub struct DetachedGroup {
    pub members: Vec<ActivityId>,
    pub placement: Placement,
}

/// How persistently an Activity Channel may occupy the Dock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Residency {
    /// Takes part in Dock arbitration and may be dragged out as a Detached Blob.
    #[default]
    Always,
    /// 活跃时自动参与 Dock 仲裁，其余时间可临时唤出。显示期间可拖出。
    OnDemand,
    /// Never shown and cannot be dragged out.
    Off,
}

/// Interruption level of an Alert Channel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum InterruptionLevel {
    /// 横排占所属胶囊的首单元，竖排向内附着，固定停留 1.5 秒。
    Peek,
    /// Attached Expanded Blob in the size tier the plugin chooses.
    #[default]
    Banner,
    /// Attached Expanded-XL Blob that waits for a user action (up to 30 s).
    Prominent,
}

/// Channel defaults declared in the plugin Header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelPolicy {
    Activity {
        resident: Residency,
    },
    Alert {
        level: InterruptionLevel,
        enabled: bool,
    },
}

impl ChannelPolicy {
    pub const DEFAULT_ACTIVITY: Self = Self::Activity {
        resident: Residency::Always,
    };
    pub const DEFAULT_ALERT: Self = Self::Alert {
        level: InterruptionLevel::Banner,
        enabled: true,
    };

    pub(crate) const IMPLICIT_ACTIVITY: (&str, Self) =
        (DEFAULT_ACTIVITY_CHANNEL, Self::DEFAULT_ACTIVITY);
    pub(crate) const IMPLICIT_ALERT: (&str, Self) = (DEFAULT_ALERT_CHANNEL, Self::DEFAULT_ALERT);
    pub const IMPLICIT: [(&str, Self); 2] = [Self::IMPLICIT_ACTIVITY, Self::IMPLICIT_ALERT];

    pub fn is_prominent(self) -> bool {
        match self {
            Self::Alert { level, .. } => level == InterruptionLevel::Prominent,
            Self::Activity { .. } => false,
        }
    }
}

/// 分栏展开体的视觉档位，决定默认尺寸、圆角和控件度量。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ExpandedSize {
    /// No `bottom` Slot.
    S,
    #[default]
    M,
    L,
    /// 用户展开的 Activity 可选 XL；Alert 的 XL 由打扰等级决定。
    Xl,
}

impl ExpandedSize {
    /// `(width, height, radius)` in DIP from visual spec §1.1, with narrow-monitor fallback.
    pub fn dimensions(self, monitor_width_dip: f32) -> (f32, f32, f32) {
        let (width, height, radius) = match self {
            Self::S => (380.0_f32, 84.0, 36.0),
            Self::M => (380.0, 144.0, 38.0),
            Self::L => (380.0, 204.0, 38.0),
            Self::Xl => (480.0, 260.0, 40.0),
        };
        (
            width.min(Self::width_limit(monitor_width_dip)),
            height,
            radius,
        )
    }

    pub(crate) fn width_limit(monitor_width: f32) -> f32 {
        (monitor_width - 32.).max(0.)
    }

    /// 分栏至少容纳一个标准按钮，纵向沿用矮屏下限。静态背景滤镜也按这份设计尺寸计算。
    pub fn preferred_size(self, width: Option<f32>, height: Option<f32>) -> Size {
        let (w, h, _) = self.dimensions(f32::MAX);
        Size::new(
            width.unwrap_or(w).max(36.),
            height.unwrap_or(h).max(h.min(100.)),
        )
    }
}

/// 分栏展开体的 Slot、视觉档位和首选尺寸。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExpandedViews {
    pub size: ExpandedSize,
    /// Activity 和分栏 Transient 可按轴覆盖外形尺寸（DIP），省略的轴沿用档位。
    pub width: Option<f32>,
    pub height: Option<f32>,
    /// M/L/XL 的首选顶行高度（DIP）。省略沿用档位，零让 bottom 独占内边距以内的空间。
    pub header_height: Option<f32>,
    pub leading: Option<View>,
    pub trailing: Option<View>,
    pub center: Option<View>,
    /// Ignored for [`ExpandedSize::S`].
    pub bottom: Option<View>,
    /// 仅装饰，贴合展开体实时轮廓，不参与正文排版和命中。
    pub background: Option<View>,
}

/// One View per Slot of every Presentation. Missing Slots stay empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActivityViews {
    pub compact_leading: Option<View>,
    pub compact_trailing: Option<View>,
    pub compact_vertical: Option<View>,
    /// 仅在侧边没有可用呈现时使用，不参与横向精简。
    pub plugin_icon: Option<View>,
    pub minimal: Option<View>,
    /// 胶囊主体背景，铺满该 Activity 所在胶囊的实时轮廓；多单元胶囊取首个提供者。
    pub background: Option<View>,
    /// 窄胶囊（侧边竖排、Minimal）专用主体背景；缺省回退 `background`。
    pub background_vertical: Option<View>,
    pub expanded: ExpandedViews,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActivitySnapshot {
    pub id: ActivityId,
    /// Channel name within the plugin (defaults to `"default"`).
    pub channel: Arc<str>,
    /// From 0 to 100. Higher values retain the full Compact presentation first.
    pub priority: u8,
    /// 插件声明的当前状态，仅影响按需显示，不覆盖渠道策略或 Placement。
    pub active: bool,
    /// 单元可见时请求其所在胶囊暂停自动隐藏，不改变仲裁或展开状态。
    pub prevent_auto_hide: bool,
    /// 插件指定的强调色，缺省时使用 `Color::ACCENT_DEFAULT`。
    pub accent: Option<Color>,
    pub views: ActivityViews,
}

/// 锚点在首发时解析，更新内容不会重新采样指针或跟随前台窗口。
#[derive(Clone, Debug, Default, PartialEq)]
pub enum TransientAnchor {
    #[default]
    Pointer,
    Activity(ActivityId),
    Dock,
    /// 工作区的定位点与窗口自身的支点，均按各自宽高归一化。
    WorkArea {
        align: Point,
        pivot: Point,
    },
    /// 外部应用提供的虚拟桌面物理像素边界；窗口层选屏后才转换为本屏 DIP。
    ScreenRect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    },
}

impl TransientAnchor {
    /// 支点与定位点取相同比例时，等价于按剩余空间对齐。
    pub fn work_area(x: f32, y: f32) -> Self {
        let align = Point::new(x, y);
        Self::WorkArea {
            align,
            pivot: align,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TransientStart {
    #[default]
    Compact,
    /// 岛上操作的序号。用户已关闭或切换界面时，迟到的首帧失效。
    Expanded(u64),
    /// 快捷命令异步返回时仍需窗口层核销该次操作。
    Command { generation: u64, serial: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Extent {
    Fit,
    Dip(f32),
    Fraction(f32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TransientRoot {
    pub view: View,
    pub width: Extent,
    pub height: Extent,
    pub min: Size,
    pub max: Size,
}

/// 已出箱的请求仍可撤销。只观察代次、目标发布和可选的 Activity 锚点，不延长其寿命。
#[derive(Clone, Debug, Default)]
pub struct PublicationLifetime {
    retired: Option<Arc<AtomicBool>>,
    target: Option<Weak<()>>,
    source: Option<Weak<()>>,
}

impl PublicationLifetime {
    pub fn new(retired: Arc<AtomicBool>, target: Weak<()>, source: Option<Weak<()>>) -> Self {
        Self {
            retired: Some(retired),
            target: Some(target),
            source,
        }
    }

    pub fn active(&self) -> bool {
        self.retired
            .as_ref()
            .is_none_or(|flag| !flag.load(Ordering::Acquire))
            && self.target.as_ref().is_none_or(|t| t.strong_count() != 0)
            && self.source.as_ref().is_none_or(|s| s.strong_count() != 0)
    }
}

impl PartialEq for PublicationLifetime {
    fn eq(&self, other: &Self) -> bool {
        self.retired.as_ref().map(Arc::as_ptr) == other.retired.as_ref().map(Arc::as_ptr)
            && self.target.as_ref().map(Weak::as_ptr) == other.target.as_ref().map(Weak::as_ptr)
            && self.source.as_ref().map(Weak::as_ptr) == other.source.as_ref().map(Weak::as_ptr)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TransientSnapshot {
    pub id: ActivityId,
    pub lifetime: PublicationLifetime,
    pub channel: Arc<str>,
    pub accent: Option<Color>,
    pub anchor: TransientAnchor,
    pub initial: TransientStart,
    pub notify_layout: bool,
    /// 复用胶囊和旧版分栏。自由根独占整个展开体，不经过分栏布局。
    pub views: ActivityViews,
    pub root: Option<Box<TransientRoot>>,
    /// 在插件线程登记唯一的编辑文档，收件箱无需遍历自由根。
    pub editor: Option<(Key, u64)>,
}

impl TransientSnapshot {
    pub fn new(id: ActivityId, views: ActivityViews) -> Self {
        Self {
            id,
            lifetime: PublicationLifetime::default(),
            channel: DEFAULT_ACTIVITY_CHANNEL.into(),
            accent: None,
            anchor: TransientAnchor::Pointer,
            initial: TransientStart::Compact,
            notify_layout: false,
            views,
            root: None,
            editor: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AlertSnapshot {
    pub id: AlertId,
    /// Echoed when this publication ends so a later use of the same id stays live.
    pub revision: u64,
    /// 点击提醒本体触发主操作；子控件仍独立命中。
    pub clickable: bool,
    /// Channel name within the plugin (defaults to `"alert"`). The Channel decides the level.
    pub channel: Arc<str>,
    /// `None` uses the default of the effective level (`peek` is always fixed at 1.5 s).
    pub duration: Option<Duration>,
    /// Longest queueing time behind a user expansion or earlier `banner`.
    pub ttl: Duration,
    /// 插件指定的强调色，也用于 `prominent` 展开体的描边。
    pub accent: Option<Color>,
    /// `peek` 使用 Compact，`banner` 和 `prominent` 使用 Expanded；缺失的 Slot 留空。
    pub views: ActivityViews,
}

impl AlertSnapshot {
    /// Unspecified Alert timing uses its effective Channel level and the original 10 s queue TTL.
    pub fn new(id: AlertId, views: ActivityViews) -> Self {
        Self {
            id,
            revision: 0,
            clickable: false,
            channel: DEFAULT_ALERT_CHANNEL.into(),
            duration: None,
            ttl: DEFAULT_ALERT_TTL,
            accent: None,
            views,
        }
    }
}

/// Why an Alert ended. Reported back to the plugin through `on_end` (`dismiss()` and unload do
/// not trigger `on_end`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AlertEndReason {
    /// Stay duration elapsed (including the 30 s upper bound of `prominent`).
    Timeout,
    /// 用户主动关闭提醒或点击提醒中的按钮。
    User,
    /// 明确激活提醒本体，不能用关闭回执代替。
    Activated(u64),
    /// A `peek` Alert was replaced in place by a new `peek` on the same Channel with a different `id`.
    Preempted,
    /// Dropped because the Channel is disabled, display is paused, fullscreen suppresses the Alert,
    /// or an Expanded Blob already exists when a `peek` arrives.
    Suppressed,
    /// Waited in the queue longer than its `ttl`.
    Expired,
}

/// Plugin thread to UI thread, merged per Activity or Alert.
#[derive(Clone, Debug, PartialEq)]
pub enum HostCommand {
    Upsert(Box<ActivitySnapshot>),
    /// 首次发布锁定锚点；更新不得重开已退出的临时岛。
    Transient(Box<TransientSnapshot>),
    UpdateTransient(Box<TransientSnapshot>),
    End(ActivityId),
    Alert(Box<AlertSnapshot>),
    Dismiss(AlertId),
}
