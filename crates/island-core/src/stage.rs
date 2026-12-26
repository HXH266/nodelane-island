//! UI-thread entry point. Commands, pointer input and deadlines use one monotonic
//! clock. After handling input, call advance; present only when it returns true.
mod auto_hide;
mod button;
mod composition;
mod menu;
mod navigation;
mod pager;
mod parking;
mod pointer;
mod positioning;
mod presentations;
pub mod preview;
mod scroll;
mod segments;
mod selector;
mod slider;
mod transient;
mod visibility;

use auto_hide::AutoHide;
use button::ButtonPress;
pub use button::ButtonRepeat;
use menu::Menu;
pub use menu::MenuAction;
use navigation::Navigation;
pub use navigation::NavigationKey;
pub use pager::PageChange;
pub use positioning::PositionTarget;
use presentations::Presentations;
use selector::Selector;
pub use visibility::{Foreground, HidePolicy, WindowMode};

use crate::{
    COLLAPSE_DELAY, HOVER_DELAY, LEAVE_MARGIN,
    activity::*,
    arbiter::{Arbiter, Notice, Owner, PluginPolicy, Visibility, WheelSeat},
    content::{Content, ContentPlan, DrawCommand},
    geometry::{
        BLEED, BRIDGE_GAP, Contour, DROP_MARGIN, DockEdge, DockPosition, MIN_COMPACT, Point,
        Taskbar, Viewport, contour_gap, rounding_error, smoothstep,
    },
    layout::{self, CompactKind, Layout, NodeId, Paint, TextMeasurer, ViewPath},
    motion::{BoxMotion, Expansion, Motion},
    placement::{clamp_outside, clamp_parked},
    prefs::window::Target as PreferencesTarget,
    scene::{
        self, Anchor, BlobId, Body, BridgeMotion, Cluster, Frame, GroupId, Presence, Segment,
        SegmentKind, SegmentMotion,
    },
    spring::Morph,
    theme::{CapsuleMetrics, LayoutMetrics, Theme},
    view::{ButtonHold, Color, EditorEvent, Rect, Size, TextSelection},
};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::Duration,
};

const WHEEL_INTERVAL: Duration = Duration::from_millis(140);
const IDLE_SIZE: Size = Size::new(96., 24.);
const DWELL_DELAY: Duration = Duration::from_millis(300);
const SWITCH_DELAY: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    Left,
    AltLeft,
    Right,
}

/// 只选择 Dock 的目标显示器，脱离 Blob 按各自的 Placement 停放。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MonitorPolicy {
    Primary,
    #[default]
    Cursor,
    Foreground,
    /// 宿主按显示器接口路径或设备名计算的固定摘要。
    Monitor(u32),
}

/// 缺省跟随所在显示器；手动百分比以 96 DPI 为基准，不与系统缩放相乘。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IslandScale(Option<u8>);

impl IslandScale {
    // 首项表示跟随系统，配置和进程间协议均不接受显式的 0%。
    pub fn options() -> [Self; 9] {
        [0, 75, 100, 125, 150, 175, 200, 225, 250].map(|p| Self((p != 0).then_some(p)))
    }

    pub fn fixed(percent: u8) -> Option<Self> {
        let scale = Self(Some(percent));
        Self::options().contains(&scale).then_some(scale)
    }

    pub fn percent(self) -> Option<u8> {
        self.0
    }
}

/// 多单元胶囊开始精简的工作区主轴长度占比。缺省只在超出可用长度时精简。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MinimalThreshold(Option<u8>);

impl MinimalThreshold {
    pub fn options() -> [Self; 20] {
        std::array::from_fn(|i| Self((i != 0).then_some(i as u8 * 5)))
    }

    pub fn fixed(percent: u8) -> Option<Self> {
        let threshold = Self(Some(percent));
        Self::options().contains(&threshold).then_some(threshold)
    }

    pub fn percent(self) -> Option<u8> {
        self.0
    }
}

/// 自动隐藏的移出延迟，0 秒表示立即收起，开关单独保存。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoHideDelay(u8);

impl Default for AutoHideDelay {
    fn default() -> Self {
        Self(3)
    }
}

impl AutoHideDelay {
    const MAX_SECONDS: u8 = 10;

    pub fn options() -> impl Iterator<Item = Self> {
        (0..=Self::MAX_SECONDS).map(Self)
    }

    pub fn from_secs(seconds: u8) -> Option<Self> {
        (seconds <= Self::MAX_SECONDS).then_some(Self(seconds))
    }

    pub fn seconds(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReducedMotionPolicy {
    #[default]
    System,
    Reduced,
    Full,
}

impl ReducedMotionPolicy {
    pub fn effective(self, system_reduced: bool) -> bool {
        match self {
            Self::System => system_reduced,
            Self::Reduced => true,
            Self::Full => false,
        }
    }
}

/// 宿主只在系统设置变化时发送。任务栏跟随系统外观，独立于应用窗口的明暗。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeEnvironment {
    pub system_light: bool,
    pub high_contrast: bool,
    pub reduce_transparency: bool,
    pub system_accent: Option<Color>,
    pub text_scale_percent: u32,
}

#[derive(Clone, Debug)]
pub enum Input {
    Command(HostCommand),
    Theme(Option<Arc<Theme>>),
    ThemeEnvironment(ThemeEnvironment),
    Configure(Arc<str>, PluginPolicy),
    SilenceAlertLoops,
    Reload(Arc<str>),
    Unload(Arc<str>),
    /// A previously persisted Placement, including before the first Upsert.
    Restore(DetachedGroup),
    /// Return an entire Detached Blob, including saved members that are currently absent.
    ReturnToDock(GroupId),
    /// 偏好窗口按成员指定一个或多个完整 Placement，避免依赖本次运行的 GroupId。
    ReturnMembers(Vec<ActivityId>),
    /// 只清理宿主已核实插件卸载的成员，混合组保留其余成员与原停放位置。
    PruneMembers(Vec<ActivityId>),
    /// Consumed by the window host, which sends the resulting Viewport to the Stage.
    MonitorPolicy(MonitorPolicy),
    DockPosition(DockPosition),
    Scale(IslandScale),
    MinimalThreshold(MinimalThreshold),
    /// Registration is owned by the window host.
    Hotkeys(crate::hotkey::Bindings),
    /// 初始化后发布本代操作和正在发布的 Activity；空表撤销全部路由。
    Commands(Arc<str>, u64, Arc<crate::hotkey::CommandTargets>),
    /// 操作回调申请展开；窗口线程核对代次、触发序号和发布身份。
    ExpandCommand(ActivityId, u64, u64, PublicationLifetime),
    /// 岛上操作没有快捷键授权，仍须核销操作序号和发布身份。
    ExpandActivity(ActivityId, u64, PublicationLifetime),
    /// 自动入口切换展开状态，插件操作只展开；两者都不启动键盘导航。
    OpenActivity(ActivityId, bool),
    Viewport(Viewport),
    /// 每次定位权交接都撤销旧代的临时落点。
    PositionProvider(Option<(Arc<str>, u64)>),
    TemporaryPositions {
        generation: u64,
        revision: u64,
        points: Vec<(u64, Point)>,
    },
    /// The current Windows animation setting, retained under either override.
    ReducedMotion(bool),
    ReducedMotionPolicy(ReducedMotionPolicy),
    /// 手动暂停优先于前台窗口策略。
    Hidden(bool),
    Foreground(Foreground),
    /// 平台在转发配置时补入按新名单重新判定的前台状态。
    HidePolicy(HidePolicy, Option<Foreground>),
    AutoHideDock(bool),
    AutoHideDelay(AutoHideDelay),
    ExpandOnHover(bool),
    BeginNavigation,
    EndNavigation,
    /// 撤销胶囊拖动、菜单或导航，不代替用户关闭展开体。
    CancelInteraction,
    Key(NavigationKey),
    /// Release of a menu or button activation key (Enter or Space).
    KeyUp(NavigationKey),
    Move(Point),
    /// The pointer left the input window (WM_MOUSELEAVE).
    Leave,
    Down(Point, Gesture),
    Up(Point),
    CaptureLost,
    OutsideDown,
    Wheel {
        point: Point,
        delta: i32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum StageEvent {
    PositionContext {
        plugin: Arc<str>,
        generation: u64,
        revision: u64,
        context: Arc<[PositionTarget]>,
    },
    Command {
        plugin: Arc<str>,
        generation: u64,
        id: Arc<str>,
        serial: u64,
    },
    TogglePause,
    HostAlertShown(Arc<str>),
    /// 只有声明循环的渠道附带持有播放权的提醒 ID。
    AlertShown(ChannelId, InterruptionLevel, Option<AlertId>),
    AlertLoopEnded(AlertId),
    AlertEnded(AlertId, u64, AlertEndReason),
    TransientExpanded(ActivityId),
    TransientLayout(ActivityId, Size),
    TransientEnded(ActivityId),
    TransientReplaced(ActivityId),
    UndeclaredChannel(ChannelId),
    Click {
        serial: u64,
        owner: Owner,
        node: NodeId,
        path: ViewPath,
        /// 普通按钮无参数，开关请求切换到指定状态。
        toggle: Option<bool>,
    },
    ButtonHold {
        serial: u64,
        owner: Owner,
        node: NodeId,
        path: ViewPath,
        hold: ButtonHold,
        repeat: Option<ButtonRepeat>,
    },
    SliderCommit {
        serial: u64,
        owner: Owner,
        node: NodeId,
        path: ViewPath,
        value: f32,
    },
    CanvasHover(CanvasHover),
    TextEditor(TextEdit),
    PageChanged(PageChange),
    Placements(Vec<DetachedGroup>),
    Menu(MenuAction),
}

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasHover {
    pub owner: Owner,
    pub node: NodeId,
    pub path: ViewPath,
    /// 归一化画布坐标 `0..=1`，移出或失活时为 `None`。
    pub point: Option<(f32, f32)>,
}

#[derive(Clone, Debug)]
struct HoveredCanvas {
    blob: BlobId,
    owner: Owner,
    node: NodeId,
    path: ViewPath,
    point: (f32, f32),
}

impl HoveredCanvas {
    fn same_target(&self, other: &Self) -> bool {
        self.blob == other.blob
            && self.owner == other.owner
            && self.node == other.node
            && self.path.same_scope(&other.path)
    }

    fn belongs_to(&self, plugin: &str) -> bool {
        matches!(&self.owner, Owner::Activity(id) | Owner::Alert(id) if id.plugin.as_ref() == plugin)
    }

    fn event(&self, point: Option<(f32, f32)>) -> StageEvent {
        StageEvent::CanvasHover(CanvasHover {
            owner: self.owner.clone(),
            node: self.node.clone(),
            path: self.path.clone(),
            point,
        })
    }

    fn into_leave(self) -> StageEvent {
        StageEvent::CanvasHover(CanvasHover {
            owner: self.owner,
            node: self.node,
            path: self.path,
            point: None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    pub id: ActivityId,
    pub node: NodeId,
    pub path: ViewPath,
    pub text: Arc<str>,
    pub selection: TextSelection,
    pub kind: EditorEvent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Form {
    Compact(CompactKind, u32),
    Vertical(u32),
    Icon,
    Minimal,
    Overflow(usize),
    Selector,
    Expanded(ExpandedSize),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct LayoutKey {
    owner: Owner,
    form: Form,
    omit: Option<ExpandedSize>,
    expanded_limits: [u32; 2],
    capsule_limits: [u32; 2],
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Flight {
    #[default]
    Queued,
    Restoring,
    Parked,
    Release,
    Drag,
}
#[derive(Default)]
struct Park {
    temporary: Option<Point>,
    members: Vec<ActivityId>,
    slot: Option<(DockPosition, Rect)>,
    hide: AutoHide,
    flight: Flight,
    order: u64,
    center: Point,
    size: Size,
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub blob: BlobId,
    pub owner: Option<Owner>,
    /// 编辑框和开关复用按钮的命中路径；开关额外记录请求值。
    pub button: Option<(NodeId, ViewPath)>,
    pub toggle: Option<bool>,
    pub slider: Option<(NodeId, ViewPath)>,
    /// 不可用控件和换入中的提醒控件挡住下层单击，仍允许宿主的拖动和右键手势。
    pub blocked: bool,
}
impl Hit {
    fn control(&self) -> Option<&(NodeId, ViewPath)> {
        self.button.as_ref().or(self.slider.as_ref())
    }

    fn alert_action(&self, arbiter: &Arbiter) -> Option<&AlertId> {
        let Owner::Alert(id) = self.owner.as_ref()? else {
            return None;
        };
        (self.control().is_none() && arbiter.alert(id)?.0.clickable).then_some(id)
    }

    fn same_target(&self, other: &Self) -> bool {
        self.blob == other.blob
            && self.owner == other.owner
            && self.blocked == other.blocked
            && self.slider.is_some() == other.slider.is_some()
            && self.toggle.is_some() == other.toggle.is_some()
            && match (self.control(), other.control()) {
                (Some((a, pa)), Some((b, pb))) => a == b && pa.same_scope(pb),
                (None, None) => true,
                _ => false,
            }
    }
}
impl PartialEq for Hit {
    fn eq(&self, other: &Self) -> bool {
        // 外部状态改变时保留键盘焦点，但旧按压不能反向切换新状态。
        self.toggle == other.toggle && self.same_target(other)
    }
}
#[derive(Clone, Copy)]
struct PeekOrigin {
    width: f32,
    center_x: f32,
}

struct Press {
    hit: Hit,
    clickable: bool,
    origin: Point,
    gesture: Gesture,
    capsule: Option<PressArea>,
}
struct PressArea {
    contour: crate::geometry::Contour,
    shape: Option<crate::geometry::Polygon>,
    layout: crate::geometry::Contour,
}
struct SliderCapture {
    hit: Hit,
    dragging: bool,
}
struct Drag {
    id: GroupId,
    members: Vec<ActivityId>,
    on_demand: bool,
    grab: Point,
    minimal: bool,
    sampled: bool,
    edge: Option<DockEdge>,
    taskbar: Option<Placement>,
}

struct DockDrag {
    grab: Point,
    original: DockPosition,
    viewport: Viewport,
    edge: Option<DockEdge>,
}

#[derive(PartialEq)]
struct SegmentPlan {
    owner: Owner,
    layout: Arc<Layout>,
    form: Form,
    rect: Rect,
    accent: Color,
}

#[derive(PartialEq)]
struct Target {
    id: BlobId,
    taskbar_slot: Option<Rect>,
    segments: Vec<SegmentPlan>,
    rect: Rect,
    radius: f32,
    /// Screen-space destination inside the anchor, also used for generation.
    origin: Option<Rect>,
    absorbed: bool,
    anchor: bool,
    z: (u8, u64),
    stroke: Option<Color>,
}

pub struct Stage<M> {
    measurer: M,
    theme_source: Option<Arc<Theme>>,
    theme_environment: Option<ThemeEnvironment>,
    theme: Option<Arc<Theme>>,
    theme_seconds: f64,
    theme_shader_failed: bool,
    theme_feedback: [Option<BlobId>; 2],
    viewport: Viewport,
    dock_position: DockPosition,
    taskbars: Vec<Taskbar>,
    top_bars: Vec<Rect>,
    positioning: positioning::Positioning,
    minimal_threshold: MinimalThreshold,
    /// 主屏在首位。只有 Dock 使用 viewport；各工作区共享互不重叠的桌面 DIP 坐标。
    monitors: Vec<(u32, Viewport)>,
    arbiter: Arbiter,
    motion_policy: ReducedMotionPolicy,
    system_reduced: bool,
    reduced: bool,
    auto_hide_dock: bool,
    auto_hide_delay: AutoHideDelay,
    dock_hide: AutoHide,
    /// 偏好窗口指定静态预览；桌面单元仍按可用长度决定呈现。
    preview: Option<Presentation>,
    /// 临时窗口固定首发锚点，保持独立的工作区和 DPI。
    pin: Option<transient::Pin>,
    cache: HashMap<LayoutKey, Arc<Layout>>,
    more: Arc<Layout>,
    // 文件顺序就是停放顺序，与插件上线顺序及临时的绘制层级无关。
    placements: Vec<(GroupId, DetachedGroup)>,
    parks: BTreeMap<GroupId, Park>,
    order: u64,
    bodies: Vec<Body>,
    expansions: Vec<Expansion>,
    content: Content,
    frame: Frame,
    events: Vec<StageEvent>,
    alert_loops: Vec<(AlertId, Arc<str>)>,
    interaction: u64,
    interaction_anchor: Option<Anchor>,
    presentations: Presentations,
    canvas_hover: Option<HoveredCanvas>,
    emitted_canvas_hover: Option<HoveredCanvas>,
    canvas_synced: bool,
    cursor: Option<Point>,
    /// 阅读保护采样可能先于同坐标的窗口消息到达，单独记住最后一次直接输入。
    last_pointer_input: Option<Point>,
    hover: Option<Hit>,
    hover_at: Option<Duration>,
    expand_on_hover: bool,
    /// 同一命中目标的停稳起点和截止时间，独立于浅底反馈。
    dwell: Option<(Point, Duration)>,
    pressed: Option<Press>,
    button_press: Option<ButtonPress>,
    slider: Option<SliderCapture>,
    scroll_drag: Option<(BlobId, f32, f32)>,
    bookmark: HashMap<BlobId, scroll::Bookmark>,
    pending_scroll: HashMap<BlobId, scroll::Pending>,
    drag: Option<Drag>,
    dock_drag: Option<DockDrag>,
    menu: Option<Menu>,
    selectors: BTreeMap<Anchor, Selector>,
    navigation: Option<Navigation>,
    editor: Option<(Hit, Option<Point>)>,
    pending_editor: Option<Hit>,
    awaiting_pointer: BTreeMap<Anchor, Owner>,
    collapse_at: BTreeMap<Anchor, Duration>,
    manual_hidden: bool,
    hide_policy: HidePolicy,
    foreground: Foreground,
    foreground_edge: Option<(Foreground, Duration)>,
    wheel_delta: i64,
    wheel_deadlines: BTreeMap<Anchor, Duration>,
    stationary_wheel: bool,
    dirty: bool,
    last_targets: Vec<Target>,
    focus: HashMap<Anchor, ActivityId>,
    /// 单元收缩或按钮触发展开体换档时，保留锚点和静止指针的原点击位置。
    stationary_click: Option<(BlobId, Point)>,
    density_hover: Option<(BlobId, Owner)>,
    peek_origin: Option<PeekOrigin>,
    input_through: Duration,
    now: Duration,
}

impl<M: TextMeasurer> Stage<M> {
    pub fn new(viewport: Viewport, reduced_motion: bool, measurer: M) -> Self {
        let mut s = Self {
            more: Arc::new(layout::more(&measurer, 26.)),
            measurer,
            theme_source: None,
            theme_environment: None,
            theme: None,
            theme_seconds: 0.,
            theme_shader_failed: false,
            theme_feedback: [None; 2],
            viewport,
            dock_position: DockPosition::default(),
            taskbars: Vec::new(),
            top_bars: Vec::new(),
            positioning: Default::default(),
            minimal_threshold: MinimalThreshold::default(),
            monitors: Vec::new(),
            arbiter: Arbiter::default(),
            motion_policy: ReducedMotionPolicy::System,
            system_reduced: reduced_motion,
            reduced: reduced_motion,
            auto_hide_dock: false,
            auto_hide_delay: AutoHideDelay::default(),
            dock_hide: AutoHide::default(),
            preview: None,
            pin: None,
            cache: HashMap::new(),
            placements: Vec::new(),
            parks: BTreeMap::new(),
            order: 0,
            bodies: Vec::new(),
            expansions: Vec::new(),
            content: Content::default(),
            frame: Frame::default(),
            // 首次命中与跨画布切换复用预留容量，动画帧不为悬停事件分配内存。
            events: Vec::with_capacity(2),
            alert_loops: Vec::new(),
            interaction: 0,
            interaction_anchor: None,
            presentations: Presentations::default(),
            canvas_hover: None,
            emitted_canvas_hover: None,
            canvas_synced: false,
            cursor: None,
            last_pointer_input: None,
            hover: None,
            hover_at: None,
            expand_on_hover: false,
            dwell: None,
            pressed: None,
            button_press: None,
            slider: None,
            scroll_drag: None,
            bookmark: HashMap::new(),
            pending_scroll: HashMap::new(),
            drag: None,
            dock_drag: None,
            menu: None,
            selectors: BTreeMap::new(),
            navigation: None,
            editor: None,
            pending_editor: None,
            awaiting_pointer: BTreeMap::new(),
            collapse_at: BTreeMap::new(),
            manual_hidden: false,
            hide_policy: HidePolicy::default(),
            foreground: Foreground::Normal,
            foreground_edge: None,
            wheel_delta: 0,
            wheel_deadlines: BTreeMap::new(),
            stationary_wheel: false,
            dirty: true,
            last_targets: Vec::new(),
            focus: HashMap::new(),
            stationary_click: None,
            density_hover: None,
            peek_origin: None,
            input_through: Duration::MAX,
            now: Duration::ZERO,
        };
        s.sync(None);
        s
    }
    pub fn arbiter(&self) -> &Arbiter {
        &self.arbiter
    }
    pub fn frame(&self) -> &Frame {
        &self.frame
    }

    pub fn theme(&self) -> Option<&Arc<Theme>> {
        self.theme.as_ref()
    }

    pub fn theme_animated(&self) -> bool {
        self.theme.as_ref().is_some_and(|t| t.animated)
            && !self.theme_shader_failed
            && !self.reduced
            && self.preview.is_none()
            && !self.frame.blobs.is_empty()
            && !self.concealed()
    }

    fn theme_shader_active(&self) -> bool {
        !self.theme_shader_failed && self.theme.as_ref().is_some_and(|t| t.shader.is_some())
    }

    /// 按本次实际合成结果更新命中和遮挡。保留主题原件，换设备后可在原帧恢复多边形。
    pub fn set_theme_shader_active(&mut self, active: bool) {
        let failed = !active
            && self
                .theme
                .as_ref()
                .is_some_and(|t| t.shader.is_some() || t.has_custom_shape());
        if self.theme_shader_failed != failed {
            self.theme_shader_failed = failed;
            // 静止时可能没有下一帧，立即重算可见循环和期限，不重复推进相位。
            self.rebuild_frame(0.);
            // 凹口可能只裁掉指针所在的一侧。分别复核指针和焦点，避免再次回退时续按。
            if self.theme.as_ref().is_some_and(|t| t.has_custom_shape()) {
                if self.track_pointer() {
                    self.update_auto_hide();
                }
                if self.navigation.is_some() {
                    self.reconcile_interaction();
                }
            }
        }
    }

    fn sync_theme_shapes(&mut self) {
        let Some(t) = self.theme.as_ref().filter(|t| t.has_custom_shape()) else {
            return;
        };
        for blob in &mut self.frame.blobs {
            blob.shape = if self.theme_shader_failed {
                None
            } else if blob.uses_expanded_shape {
                t.expanded_shape.clone()
            } else {
                t.shape.clone()
            };
        }
    }

    pub fn theme_inputs(&self) -> (f32, Option<Point>, bool) {
        let cursor = self
            .cursor
            .filter(|_| self.theme.as_ref().is_some_and(|t| t.pointer));
        (
            self.theme_seconds as f32,
            cursor,
            self.motion_policy.effective(self.system_reduced),
        )
    }

    pub fn theme_motion(&self, id: BlobId) -> crate::theme::BlobMotion {
        let Some(body) = self.body(&id) else {
            return Default::default();
        };
        let (v, _, _) = body.transform_velocity(self.reduced);
        let drag = self
            .drag
            .as_ref()
            .is_some_and(|d| id == BlobId::Anchor(Anchor::Detached(d.id)))
            || self.dock_drag.is_some() && id.dock()
            || self.page_drag_blob() == Some(id)
            || self
                .slider
                .as_ref()
                .is_some_and(|s| s.dragging && s.hit.blob == id)
            || self.scroll_drag.is_some_and(|(blob, ..)| blob == id);
        crate::theme::BlobMotion {
            hovered: self.theme_feedback[0] == Some(id),
            pressed: self.theme_feedback[1] == Some(id),
            dragging: drag,
            retiring: body.presence == Presence::Retiring,
            scale: body.scale.value,
            outline: body.outline.value,
            reveal: body.hidden.value,
            expansion_time: self
                .expansions
                .iter()
                .find(|m| m.anchor == *id.anchor())
                .map_or(0., |m| m.time),
            velocity: [
                v.x,
                v.y,
                body.geom.width.velocity(),
                body.geom.height.velocity(),
            ],
        }
    }

    fn refresh_theme(&mut self) {
        // 换主题、参数更新和环境通知都从插件原件计算；临时岛直接共享结果，不再叠乘字号。
        let mut theme = self.theme_source.clone();
        if let (Some(t), Some(env)) = (&mut theme, self.theme_environment) {
            let t = Arc::make_mut(t);
            t.system_light = env.system_light;
            t.high_contrast = env.high_contrast;
            t.reduce_transparency = env.reduce_transparency;
            t.system_accent = env.system_accent;
            // 仅新色板主题叠加 Windows 的 100%–225% 文字缩放；DPI 仍由绘制入口换算。
            if t.palette.is_some() && (101..=225).contains(&env.text_scale_percent) {
                let scale = t.font_scale.unwrap_or(1.) * (env.text_scale_percent as f32 / 100.);
                if scale.is_finite() {
                    t.font_scale = Some(scale);
                }
            }
        }
        self.set_theme(theme);
    }

    fn set_theme(&mut self, theme: Option<Arc<Theme>>) {
        if let (Some(active), Some(update)) = (&self.theme, &theme)
            && active.same_program(update)
            && active.font_scale == update.font_scale
        {
            // 参数只影响像素合成，不重置动效时钟、布局与正文缓存。
            self.dirty |= active.uniforms != update.uniforms;
            self.theme = theme;
            return;
        }
        let old = Motion::new(self.theme.as_deref(), self.reduced);
        let new = Motion::new(theme.as_deref(), self.reduced);
        for expansion in &mut self.expansions {
            expansion.retime(&old, &new);
        }
        for body in &mut self.bodies {
            if let Some(at) = body.wait_shape {
                let delay = |m: &Motion<'_>| match body.id {
                    BlobId::Expanded(_) => m.transitions.blur_delay_ms,
                    BlobId::Anchor(_) => m.transitions.idle_delay_ms,
                };
                let elapsed = old.elapsed_ms(self.now, at, delay(&old));
                body.wait_shape = new.deadline(self.now, delay(&new) - elapsed);
            }
        }
        self.content.retime(self.now, &old, &new, &self.expansions);
        let old_slot = self.taskbar_slot();
        self.theme = theme;
        self.theme_seconds = 0.;
        self.theme_shader_failed = false;
        self.measurer.set_theme(self.theme.as_ref());
        self.reflow_menu();
        self.cache.clear();
        self.more = Arc::new(layout::more(
            &self.measurer,
            self.metrics().segment_cross().clamp(1., 26.),
        ));
        // 缩小主题后，上一次因空间不足而暂时归位的分组也可能重新放得下。
        if !self.placements.is_empty() || !self.parks.is_empty() {
            self.update_parking();
        }
        // 即使文字尺寸、外形不变，换色也必须使已缓存的内容切片失效。
        for b in &mut self.bodies {
            b.invalidate_content();
        }
        self.dirty = true;
        if !self.refresh_motion(self.now) {
            self.sync_content(None, Some(self.now), None);
        }
        // 主题改变了入槽条件时，和 UIA 更新一样立即交还或接管命中区。
        if old_slot != self.taskbar_slot() {
            self.snap_to_viewport(Some(Anchor::Dock));
        }
    }
    /// 宿主在归还键盘焦点前确认交接意图；实际开窗请求仍由 drain_events 分发。
    pub fn preferences_pending(&self) -> bool {
        self.events
            .iter()
            .any(|e| matches!(e, StageEvent::Menu(MenuAction::Preferences(_))))
    }
    pub fn drain_events(&mut self) -> impl Iterator<Item = StageEvent> + '_ {
        let context = self.changed_position_context();
        self.events.drain(..).chain(context)
    }

    /// 窗口线程收到的快捷命令和同批按钮点击按输入顺序分发。
    pub fn queue_command(&mut self, event: StageEvent) {
        self.events.push(event);
    }

    /// 桌面和临时岛共用一个操作序号，插件异步返回时只认最后一次。
    pub fn next_interaction(&mut self) -> u64 {
        self.interaction_anchor = None;
        self.interaction += 1;
        self.interaction
    }

    pub fn take_expansion(&mut self, serial: u64) -> bool {
        if serial == 0 || serial != self.interaction {
            return false;
        }
        self.next_interaction();
        true
    }

    fn previous_activity(targets: &[Target], anchor: Anchor) -> Option<&Owner> {
        targets
            .iter()
            .filter_map(Target::expansion)
            .find_map(|(a, owner)| {
                (a == anchor && matches!(owner, Owner::Activity(_))).then_some(owner)
            })
    }

    fn expansion_changed(&mut self, anchor: Anchor) {
        // 空隙命中没有 owner，展开位换主或从空变为有主时不能沿用旧按压。
        self.pressed
            .take_if(|p| p.blank_click_anchor() == Some(anchor));
        // 只撤销来源展开体失效或本锚点被抢占的操作。激活提醒本身就会结束提醒。
        if self.interaction_anchor == Some(anchor)
            && (!self.arbiter.allows_anchor_click(anchor)
                || Self::previous_activity(&self.last_targets, anchor).is_some())
        {
            self.next_interaction();
        }
    }

    /// The Activity's Presentation in the current layout target, before motion settles.
    pub fn presentation(&self, id: &ActivityId) -> Option<Presentation> {
        self.presentations.get(id)
    }
    /// Net changes since the previous drain. Losing visibility yields `None`.
    /// Unloading a plugin discards its pending changes. Dropping the iterator drains the batch.
    pub fn drain_presentations(
        &mut self,
    ) -> impl Iterator<Item = (ActivityId, Option<Presentation>)> + '_ {
        self.presentations.drain()
    }
    fn dragging_blob(&self) -> bool {
        self.drag.is_some() || self.dock_drag.is_some()
    }
    pub fn capturing(&self) -> bool {
        self.dragging_blob() || self.slider.is_some() || self.turning_page()
    }
    /// 鼠标操作不激活输入窗，只向前台借用 Esc 取消当前交互。
    pub fn needs_escape(&self) -> bool {
        self.is_transient() && !self.arbiter.decision().dock.is_empty()
            || self.more_open() && !self.navigating() && !self.menu_open()
            || self.capturing()
            || self.holding_pointer()
    }
    /// Win32 按下即捕获；抢占可能在达到起拖阈值前就取消手势。
    pub fn pointer_captured(&self) -> bool {
        self.pressed.is_some()
            || self.capturing()
            || self.menu.as_ref().is_some_and(Menu::pointer_pressed)
    }
    /// 退场中的背景仍需独立裁剪，直至最后一层淡出。
    pub fn has_background(&self, id: &BlobId) -> bool {
        self.content.has_background(id)
    }
    pub fn draw_commands<'a>(&'a self, mut draw: impl FnMut(DrawCommand<'a>)) {
        for b in &self.frame.blobs {
            if let Some(body) = self.body(&b.id) {
                self.content.draw(body, self.reduced, &mut draw);
            }
        }
    }
    /// Draw just this frame's cluster, from its lowest to highest Z slot.
    pub fn draw_cluster<'a>(&'a self, cluster: &Cluster, mut draw: impl FnMut(DrawCommand<'a>)) {
        for &i in cluster.blobs() {
            if let Some(body) = self.frame.blobs.get(i).and_then(|b| self.body(&b.id)) {
                self.content.draw(body, self.reduced, &mut draw);
            }
        }
    }
    fn body(&self, id: &BlobId) -> Option<&Body> {
        self.bodies.iter().find(|b| &b.id == id)
    }
    fn body_mut(&mut self, id: &BlobId) -> Option<&mut Body> {
        self.bodies.iter_mut().find(|b| &b.id == id)
    }

    pub fn handle(&mut self, input: Input, at: Duration) {
        if matches!(
            input,
            Input::OutsideDown
                | Input::CancelInteraction
                | Input::EndNavigation
                | Input::OpenActivity(..)
                | Input::Down(..)
                | Input::Key(_)
                | Input::BeginNavigation
                | Input::Wheel { .. }
        ) {
            self.next_interaction();
        }
        // 新操作优先于尚未兑现的悬停和自动聚焦，包含菜单、翻页等提前消费的输入。
        if matches!(
            input,
            Input::Down(..) | Input::Key(_) | Input::BeginNavigation | Input::Wheel { .. }
        ) {
            self.dwell = None;
            self.pending_editor = None;
        }
        // 滑出长按按钮可能在处理本次移动时就释放捕获，须先判断是否按住。
        let free_move = match input {
            Input::Move(p) => {
                self.last_pointer_input.replace(p) != Some(p) && !self.pointer_captured()
            }
            Input::Down(p, _) | Input::Up(p) | Input::Wheel { point: p, .. } => {
                self.last_pointer_input = Some(p);
                false
            }
            _ => false,
        };
        let is_move = matches!(input, Input::Move(_));
        let cursor = self.cursor;
        self.canvas_synced = false;
        self.handle_input(input, at, free_move);
        self.invalidate_theme_pointer(cursor);
        // 菜单、捕获和键盘导航可能提前消费输入，退出时也要重新计时。
        self.update_auto_hide();
        let synced = std::mem::take(&mut self.canvas_synced);
        if !is_move || !synced {
            self.sync_canvas_hover();
        }
    }

    fn handle_input(&mut self, input: Input, at: Duration, free_move: bool) {
        // 配置重采样取代旧观测，即使旧防抖恰好到期，也不能先按过期名单隐藏。
        if matches!(input, Input::HidePolicy(_, Some(_))) {
            self.foreground_edge = None;
        }
        // 同一批次中先应用松手、抢占和换代，再由宿主的 expire 处理仍有效的长按。
        self.expire_scene(at);
        let now = self.now;
        if self.transient_input(&input) {
            return;
        }
        if matches!(input, Input::Key(_)) {
            // 长按的重复按键会在导航分发前被按钮消费。
            self.interaction_anchor = self.focus_anchor();
        }
        if self.button_input(&input, at) || self.slider_input(&input) || self.page_input(&input) {
            self.collect_notices();
            return;
        }
        if self.menu_open() && self.menu_input(&input)
            || self.more_open() && self.more_input(&input)
        {
            self.collect_notices();
            return;
        }
        let pointer_changed = matches!(
            input,
            Input::Move(_)
                | Input::Down(..)
                | Input::Leave
                | Input::OutsideDown
                | Input::CaptureLost
                | Input::Up(_)
                | Input::Hidden(_)
        );
        match input {
            Input::Command(HostCommand::Transient(snapshot)) => {
                // 只有宿主已经备好窗口并通过仲裁的发布才能改变按需单元与展开位。
                let id = snapshot.id.clone();
                self.arbiter.command(HostCommand::Transient(snapshot), now);
                if self.transient() == Some(&id) {
                    self.next_interaction();
                    self.reveal_transient_source();
                    self.sync(None);
                }
            }
            Input::Command(command @ HostCommand::UpdateTransient(_)) => {
                self.arbiter.command(command, now);
            }
            Input::Command(command) => {
                if matches!(&command, HostCommand::End(id) if self.transient() == Some(id)) {
                    self.next_interaction();
                }
                let owner = match &command {
                    HostCommand::Upsert(a) => Owner::Activity(a.id.clone()),
                    HostCommand::Transient(_) | HostCommand::UpdateTransient(_) => unreachable!(),
                    HostCommand::End(id) => Owner::Activity(id.clone()),
                    HostCommand::Alert(a) => Owner::Alert(a.id.clone()),
                    HostCommand::Dismiss(id) => Owner::Alert(id.clone()),
                };
                self.cache.retain(|k, _| k.owner != owner);
                // 按下和松手之间替换的整条提醒可能已指向另一个会话。
                if matches!(owner, Owner::Alert(_)) {
                    self.pressed.take_if(|p| {
                        p.hit.owner.as_ref() == Some(&owner) && p.hit.control().is_none()
                            || p.blank_click_anchor().is_some_and(|a| {
                                self.arbiter.decision().expanded(a) == Some(&owner)
                            })
                    });
                }
                // 拒绝提交时插件可以原值回传；即使布局完全相同也要恢复权威值。
                self.content.restore_sliders(&owner);
                if self.concealed() {
                    self.content.forget_owner(&owner);
                }
                if matches!(command, HostCommand::End(_) | HostCommand::Dismiss(_)) {
                    self.forget_canvas_owner(&owner);
                }
                self.arbiter.apply_command(command, now);
                self.sync_parking();
            }
            Input::Theme(theme) => {
                self.theme_source = theme;
                self.refresh_theme();
            }
            Input::ThemeEnvironment(env) => {
                if self.theme_environment.replace(env) != Some(env) && self.theme_source.is_some() {
                    // 系统切换只刷新当前主题，不重启材质时间。
                    let seconds = self.theme_seconds;
                    self.refresh_theme();
                    self.theme_seconds = seconds;
                }
            }
            Input::Configure(plugin, p) => {
                self.wheel_delta = 0;
                self.retain_alert_loops(|_, id, channel| {
                    id.plugin != plugin || p.alert_sound(channel) != "none"
                });
                self.arbiter.apply_policy(plugin, p);
                self.sync_parking();
            }
            Input::SilenceAlertLoops => self.retain_alert_loops(|_, _, _| false),
            Input::Unload(plugin) => {
                self.forget_canvas_plugin(&plugin, true);
                self.presentations.forget(&plugin);
                self.arbiter.apply_unload(&plugin);
                self.sync_parking();
            }
            Input::Reload(plugin) => {
                self.forget_canvas_plugin(&plugin, false);
                self.arbiter.apply_reload(&plugin, now);
                // 宽限期保留旧单元，但上一代的 peek 已撤回，贴边组要按新宽度避让。
                self.sync_parking();
            }
            Input::Restore(group) => {
                self.restore_group(group);
                self.sync_parking();
            }
            Input::ReturnToDock(id) => self.return_to_dock(id),
            Input::ReturnMembers(members) => self.return_members(members),
            Input::PruneMembers(members) => self.prune_members(members),
            Input::DockPosition(position) if position != self.dock_position => {
                let pending = self.dirty;
                let taskbar = self.dock_position.switches_taskbar(position);
                self.dock_drag = None;
                self.density_hover = None;
                self.peek_origin = None;
                self.reset_positions();
                self.dock_position = position;
                self.sync_parking();
                // 只保留待呈现的改动和需要避让的簇。
                let visible = self
                    .frame
                    .blobs
                    .iter()
                    .any(|b| b.id.moves_with(Anchor::Dock));
                if taskbar || self.reduced || self.concealed() || !visible {
                    self.snap_to_viewport(Some(Anchor::Dock));
                    self.dirty = pending || visible || self.frame.clusters.iter().any(|c| c.dirty);
                }
            }
            Input::MinimalThreshold(threshold) => {
                if threshold != self.minimal_threshold {
                    self.minimal_threshold = threshold;
                    self.sync_parking();
                }
            }
            Input::DockPosition(_)
            | Input::MonitorPolicy(_)
            | Input::Scale(_)
            | Input::Hotkeys(_)
            | Input::Commands(..)
            | Input::ExpandCommand(..)
            | Input::ExpandActivity(..) => {}
            Input::PositionProvider(owner) => self.set_position_provider(owner),
            Input::TemporaryPositions {
                generation,
                revision,
                points,
            } => self.apply_positions(generation, revision, &points),
            Input::Viewport(viewport) => {
                if self.viewport.monitor != viewport.monitor {
                    self.reset_positions();
                }
                let slot = self.taskbar_slot();
                let top_bar = self.has_top_bar(self.viewport);
                if self.viewport.monitor.y != viewport.monitor.y
                    || self.viewport.taskbar_top() != viewport.taskbar_top()
                {
                    // 目标不动时，屏幕边缘的出血和任务栏裁切仍可能改变。
                    for body in &mut self.bodies {
                        body.dirty = true;
                    }
                    self.dirty = true;
                }
                self.viewport = viewport;
                self.reflow_menu();
                self.cache.clear();
                // 捕获中指针可能一直静止；按新工作区重新判断吸附并丢弃过期空隙。
                if let Some(d) = &self.dock_drag
                    && let Some(p) = self.cursor
                    && d.viewport != self.monitor_at(p).1
                {
                    self.move_dock(p);
                    return;
                }
                self.sync_parking();
                // 工作区变化可能先于 UIA 通知到达，此时旧空隙已失效。
                if self.taskbar_slot() != slot || self.has_top_bar(self.viewport) != top_bar {
                    self.snap_to_viewport(Some(Anchor::Dock));
                } else {
                    // 布局目标未变时也要刷新本屏的放大范围，供本帧命中和下一次悬停使用。
                    self.rebuild_frame(0.);
                }
            }
            Input::ReducedMotion(reduced) => {
                self.system_reduced = reduced;
                self.refresh_motion(now);
            }
            Input::ReducedMotionPolicy(policy) => {
                self.motion_policy = policy;
                self.refresh_motion(now);
            }
            Input::Hidden(hidden) => {
                if self.manual_hidden != hidden {
                    self.manual_hidden = hidden;
                    self.update_visibility();
                }
            }
            Input::Foreground(next) => self.observe_foreground(next),
            Input::HidePolicy(policy, refreshed) => {
                let previous = self.foreground_effect(self.foreground);
                let activity_policy_changed = self.hide_policy.keep_visible_during_activity
                    != policy.keep_visible_during_activity;
                self.hide_policy = policy;
                // 配置和匹配结果一起切换，避免按旧名单短暂隐藏、清空正在显示的提醒。
                if let Some(next) = refreshed {
                    self.foreground = next;
                }
                if self.foreground_effect(self.foreground) != previous {
                    self.update_visibility();
                } else if activity_policy_changed && self.auto_hide_dock {
                    self.sync(None);
                }
            }
            Input::AutoHideDock(enabled) => {
                self.auto_hide_dock = enabled;
                self.restart_auto_hide();
                if self.any_bar() || self.menu_open() {
                    self.sync(None);
                }
            }
            Input::AutoHideDelay(delay) => {
                self.auto_hide_delay = delay;
                if self.auto_hide_dock {
                    self.restart_auto_hide();
                }
            }
            Input::ExpandOnHover(enabled) => {
                self.expand_on_hover = enabled;
                self.dwell = None;
                self.sync(None);
            }
            Input::BeginNavigation => self.begin_navigation(),
            Input::OpenActivity(id, toggle) => self.open_activity(id, toggle),
            Input::EndNavigation => {
                // 按压和焦点可在不同岛。先锁定本次收起目标，避免重排后追着新焦点关闭别岛。
                let target = self.more_cancel_target().or_else(|| self.focus_anchor());
                let pressed = self.pressed.take();
                self.exit_interaction();
                // 失焦只结束本次阅读，不代表用户处理了提醒。
                if let Some(anchor) = target
                    && self.user_expanded_at(anchor)
                {
                    self.close_at(anchor);
                } else if pressed.is_some() {
                    self.feedback();
                }
            }
            Input::CancelInteraction | Input::Key(NavigationKey::Escape)
                if self.dragging_blob() =>
            {
                if let Some(d) = self.drag.take() {
                    // 松手前 Placement 仍是原分组，取消后原胶囊立即可以接收合体。
                    self.parks.get_mut(&d.id).expect("拖动中的胶囊").flight = Flight::Parked;
                    if d.on_demand {
                        self.arbiter.reveal_returned(&d.members);
                    }
                    self.sync_parking();
                    // 撕出的临时胶囊已归还单元；跨屏撤销要同时对齐接回墨迹的原胶囊。
                    let dragged = Anchor::Detached(d.id);
                    if let Some(source) = d.members.iter().find_map(|id| self.anchor_for(id))
                        && source != dragged
                    {
                        self.snap_layout(Some(source));
                    }
                    self.snap_to_viewport(Some(dragged));
                } else {
                    self.release(false);
                }
            }
            Input::CancelInteraction => self.exit_interaction(),
            Input::Key(key) => self.navigation_key(key, at),
            Input::KeyUp(_) => {}
            Input::Move(p) => {
                self.pointer_move(p, false);
                if free_move && self.dwell.is_none() {
                    self.schedule_dwell(p);
                }
            }
            Input::Leave => self.leave(),
            Input::Down(p, gesture) => {
                // Activity 点其他控件先提交；临时岛的单行输入与面板同寿命，点选期间保留草稿。
                if self.editing() && !self.is_transient() {
                    self.exit_interaction();
                }
                self.wheel_delta = 0;
                self.pointer_move(p, true);
                if self.hover.is_none() {
                    self.close_user_expansion();
                } else if let Some(hit) = self.hover.as_ref().filter(|h| self.allows_input(h.blob))
                {
                    // 滑块和长按可在松手激活之前提交动作。
                    self.interaction_anchor = Some(hit.blob.anchor().parent());
                    if gesture == Gesture::Left && hit.slider.is_some() {
                        self.slider = Some(SliderCapture {
                            hit: hit.clone(),
                            dragging: false,
                        });
                        self.hold_reading();
                        self.scrub_slider(p);
                        self.feedback();
                        return;
                    }
                    let hit = hit.clone();
                    if gesture == Gesture::Left {
                        self.begin_button_press(&hit, None, at);
                    }
                    self.pressed = Some(Press {
                        clickable: gesture == Gesture::Right
                            || !hit.blocked && self.alert_ready(&hit),
                        capsule: self.press_area(&hit),
                        hit,
                        origin: p,
                        gesture,
                    });
                    self.feedback();
                }
            }
            Input::Up(p) => {
                self.pointer_move(p, true);
                if self.holding_pointer() {
                    self.release_button(at);
                } else {
                    self.release(true);
                }
            }
            Input::CaptureLost => self.release(false),
            Input::OutsideDown => {
                self.exit_interaction();
                self.leave();
                self.close_user_expansion();
            }
            Input::Wheel { point, delta } => self.wheel(point, delta),
        }
        if pointer_changed {
            self.update_density(false);
        }
        self.collect_notices();
    }

    fn wheel(&mut self, point: Point, delta: i32) {
        self.pointer_move(point, true);
        let Some(blob) = self.hover.as_ref().map(|h| h.blob) else {
            return;
        };
        if self.capturing() || self.pressed.is_some() || !self.allows_input(blob) {
            return;
        }
        // 精密滚轮按真实增量阅读，不能用轮换的节流和半格余量。
        if self.scroll_at(point).is_some() {
            self.scroll_by(blob, -(delta as f32) / 120. * 3., false);
            return;
        }
        let anchor = blob.anchor().parent();
        if !self.arbiter.allows_anchor_click(anchor)
            || matches!(blob, BlobId::Expanded(_)) && !self.has_pages(blob)
            || self
                .wheel_deadlines
                .get(&anchor)
                .is_some_and(|&at| at > self.now)
        {
            return;
        }
        // 半格只属于当前命中，轮换节流则由同一锚点的胶囊、更多行和展开体共享。
        self.wheel_delta += i64::from(delta);
        if self.wheel_delta.abs() < 120 {
            return;
        }
        let reverse = self.wheel_delta < 0;
        self.wheel_delta %= 120;
        match blob {
            BlobId::Anchor(Anchor::More(..)) => self.scroll_more(anchor, reverse),
            BlobId::Anchor(_) => self.rotate(anchor, reverse),
            BlobId::Expanded(_) => {
                self.hold_wheel(anchor);
                self.turn_page(blob, reverse);
            }
        }
    }

    fn hold_wheel(&mut self, anchor: Anchor) {
        // 只在实际轮换、滚动列表或翻页时回收过期节流，不额外唤醒。
        self.wheel_deadlines.retain(|_, at| *at > self.now);
        self.wheel_deadlines
            .insert(anchor, self.now.saturating_add(WHEEL_INTERVAL));
    }

    fn retain_alert_loops(&mut self, keep: impl Fn(&Arbiter, &AlertId, &str) -> bool) {
        self.alert_loops.retain(|(id, channel)| {
            if keep(&self.arbiter, id, channel) {
                return true;
            }
            self.events.push(StageEvent::AlertLoopEnded(id.clone()));
            false
        });
    }

    fn collect_notices(&mut self) {
        // 主动撤回、卸载和被抢占回队都可能没有 AlertEnded，按仲裁结果结束循环。
        self.retain_alert_loops(Arbiter::alert_still_shown);
        let mut forget = |owner: &Owner| {
            self.canvas_hover.take_if(|h| &h.owner == owner);
            self.emitted_canvas_hover.take_if(|h| &h.owner == owner);
        };
        for notice in self.arbiter.drain_notices() {
            if let Notice::TransientEnded(id) | Notice::TransientReplaced(id) = &notice {
                // 同批 Enter 后又关闭或换岛时，先撤销尚未投递的编辑，不能等插件收到关闭回执。
                self.events
                    .retain(|e| !matches!(e, StageEvent::TextEditor(edit) if edit.id == *id));
                forget(&Owner::Activity(id.clone()));
            }
            match notice {
                Notice::AlertEnded(id, revision, reason) => {
                    forget(&Owner::Alert(id.clone()));
                    self.events
                        .push(StageEvent::AlertEnded(id, revision, reason));
                }
                Notice::TransientEnded(id) => {
                    self.events.push(StageEvent::TransientEnded(id));
                }
                Notice::TransientReplaced(id) => {
                    self.events.push(StageEvent::TransientReplaced(id));
                }
                Notice::UndeclaredChannel(c) => {
                    self.events.push(StageEvent::UndeclaredChannel(c));
                }
            }
        }
    }
    fn refresh_motion(&mut self, now: Duration) -> bool {
        // 记住用户策略，主题撤销时恢复；着色器始终能读取真实偏好。
        let reduced = self.motion_policy.effective(self.system_reduced)
            && !self.theme.as_ref().is_some_and(|t| t.ignore_reduced_motion);
        if self.reduced == reduced {
            if self.theme.as_ref().is_some_and(|t| t.shader.is_some()) {
                self.dirty = true;
            }
            return false;
        }
        // Capture the last drawn migration before removing its parent transforms.
        self.content
            .reduce(&Motion::new(self.theme.as_deref(), reduced), &self.bodies);
        self.reduced = reduced;
        if reduced && let Some(menu) = &mut self.menu {
            menu.reduce(self.cursor);
        }
        for body in &mut self.bodies {
            if reduced {
                body.remove_motion_effects();
            }
            body.invalidate_content();
        }
        self.dirty |= !self.frame.blobs.is_empty();
        self.sync_content(None, Some(now), None);
        true
    }

    fn reconcile_reading(&mut self) {
        // 紧凑单元也可触发按钮；整组离席时可能没有展开体换主通知。
        if let Some(Anchor::Detached(id)) = self.interaction_anchor
            && !self.parks.contains_key(&id)
        {
            self.next_interaction();
        }
        // 快捷键可先于排队恢复的实体到达，只按仲裁结果撤销等待。
        let decision = self.arbiter.decision();
        let waiting = self.awaiting_pointer.contains_key(&Anchor::Dock);
        self.awaiting_pointer
            .retain(|&a, owner| decision.expanded(a) == Some(owner));
        // 移出计时属于上次布局的阅读对象，不能让同锚点的新内容继承旧期限。
        self.collapse_at.retain(|&a, _| match decision.expanded(a) {
            Some(owner @ Owner::Activity(_)) => {
                !self.awaiting_pointer.contains_key(&a)
                    && Self::previous_activity(&self.last_targets, a) == Some(owner)
            }
            Some(Owner::Overflow(_)) => self
                .last_targets
                .iter()
                .any(|t| t.id.more() && t.id.anchor().parent() == a),
            _ => false,
        });
        if waiting && !self.awaiting_pointer.contains_key(&Anchor::Dock) {
            self.arbiter.dock_hover(self.over_dock(), self.now);
        }
    }

    fn user_expanded_at(&self, anchor: Anchor) -> bool {
        matches!(
            self.arbiter.decision().expanded(anchor),
            Some(Owner::Activity(_) | Owner::Overflow(_))
        )
    }

    fn close_user_expansion(&mut self) {
        self.stationary_click = None;
        let pressed = self.pressed.take();
        if self.arbiter.close_user_expansions(false, self.now) {
            self.sync(None);
        } else if pressed.is_some() {
            self.feedback();
        }
    }

    fn close_at(&mut self, anchor: Anchor) {
        let anchor = anchor.parent();
        self.button_press
            .take_if(|p| p.hit.blob.anchor().parent() == anchor);
        self.pressed
            .take_if(|p| p.hit.blob.anchor().parent() == anchor);
        self.stationary_click
            .take_if(|(blob, _)| blob.anchor().parent() == anchor);
        self.collapse_at.remove(&anchor);
        self.arbiter.close_at(anchor, self.now);
        self.sync(None);
    }

    fn animation_start(&self) -> Option<Duration> {
        if self.concealed() {
            return None;
        }
        let fullscreen = self.arbiter.hidden().then_some(self.arbiter.decision());
        self.content
            .deadline(fullscreen)
            .into_iter()
            .chain(
                self.bodies
                    .iter()
                    .filter(|b| fullscreen.is_none_or(|d| b.id.fullscreen_visible(d)))
                    .filter_map(|b| b.wait_shape),
            )
            .min()
    }

    pub fn next_deadline(&self) -> Option<Duration> {
        [
            (!self.pending_scroll.is_empty()).then_some(self.now),
            self.arbiter.next_deadline(),
            self.button_press.as_ref().and_then(|p| p.next),
            self.animation_start().filter(|at| *at > self.now),
            // 展开体空白处仅自定义着色器会读取悬停状态；内置合成只记入场时间，供后续控件复用。
            self.hover_at.filter(|_| {
                self.hover.as_ref().is_some_and(|h| {
                    h.control().is_some()
                        || !matches!(h.blob, BlobId::Expanded(_))
                        || self.theme_shader_active()
                })
            }),
            self.dwell.map(|(_, at)| at),
            self.collapse_deadline(),
            self.auto_hide_deadline(),
            // 禁用的策略仍记住观测时刻，重新启用时无需等下一次窗口事件。
            self.foreground_edge
                .filter(|(next, _)| {
                    self.foreground_effect(*next) != self.foreground_effect(self.foreground)
                })
                .map(|(_, at)| at),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// 宿主只需为最早移出到期的阅读区复核一次指针。
    pub fn collapse_deadline(&self) -> Option<Duration> {
        self.collapse_at.values().copied().min()
    }

    fn invalidate_theme_pointer(&mut self, previous: Option<Point>) {
        self.dirty |= previous != self.cursor && self.theme.as_ref().is_some_and(|t| t.pointer);
    }

    /// Reconcile window ownership and the current pointer before expiring a leave
    /// deadline. The pointer may have returned while the host was asleep.
    pub fn sample_pointer(&mut self, point: Option<Point>, now: Duration) {
        let previous = self.cursor;
        if self
            .menu
            .as_ref()
            .is_some_and(|menu| menu.keyboard_selection)
        {
            // The input region can move under a stationary pointer during entry.
            // Only a subsequent physical move transfers row selection to the pointer.
            self.cursor = point;
            self.invalidate_theme_pointer(previous);
            return;
        }
        if self.cursor != point {
            if !self.collapse_at.is_empty()
                && let Some(p) = point
            {
                // handle_input 会先兑现到期动作，只提前取消指针确实返回的阅读区。
                for (anchor, _) in self.arbiter.decision().expansions() {
                    if self.keeps_expansion(anchor, p) {
                        self.collapse_at.remove(&anchor);
                    }
                }
            }
            // 重采样和全局钩子没有按键状态，只校正命中、取消旧计时，不能代替自由移动。
            let is_move = point.is_some();
            self.canvas_synced = false;
            self.handle_input(point.map_or(Input::Leave, Input::Move), now, false);
            self.invalidate_theme_pointer(previous);
            self.update_auto_hide();
            let synced = std::mem::take(&mut self.canvas_synced);
            if !is_move || !synced {
                self.sync_canvas_hover();
            }
        }
    }

    /// 中键、侧键和水平滚轮等不映射为岛内手势的操作也会打断停稳。
    pub fn cancel_dwell(&mut self) {
        self.dwell = None;
    }

    /// 消息泵已处理到此时刻，绘制时钟不能抢在移出、按下或松手前触发动作。
    pub fn set_input_through(&mut self, at: Duration) {
        self.input_through = at;
    }

    pub fn expire(&mut self, now: Duration) {
        self.canvas_synced = false;
        self.expire_input(now);
        // 远跳只在消息泵有工作时补一段，不能让帧采样触发排版。
        for (blob, pending) in std::mem::take(&mut self.pending_scroll) {
            self.position_scroll(blob, pending.target, false);
        }
        if !std::mem::take(&mut self.canvas_synced) {
            self.sync_canvas_hover();
        }
    }

    fn expire_input(&mut self, now: Duration) {
        self.expire_scene(now);
        self.expire_button(None);
        // 先处理同批次的移动、按下和设置变更，再复核停稳目标。
        let through = self.now.min(self.input_through);
        if self.dwell.take_if(|(_, at)| *at <= through).is_some() {
            self.finish_dwell();
        }
        self.expire_auto_hide(through);
    }

    fn expire_scene(&mut self, now: Duration) {
        self.now = self.now.max(now);
        let now = self.now;
        if self.arbiter.next_deadline().is_some_and(|at| at <= now) {
            self.arbiter.expire(now);
            self.sync_parking();
        }
        if let Some((next, at)) = self.foreground_edge
            && at <= now
        {
            self.foreground_edge = None;
            self.foreground = next;
            self.update_visibility();
        }
        while let Some(anchor) = self
            .collapse_at
            .iter()
            .find_map(|(&anchor, &at)| (at <= now).then_some(anchor))
        {
            // 同时到期的提醒可能刚抢占阅读区，绝不能用原计时关闭它。
            if self.user_expanded_at(anchor)
                && !self.cursor.is_some_and(|p| self.keeps_expansion(anchor, p))
            {
                self.close_at(anchor);
            } else {
                self.collapse_at.remove(&anchor);
            }
        }
        if self.hover_at.is_some_and(|at| at <= now) {
            self.hover_at = None;
            self.track_pointer();
            self.feedback();
            self.update_density(false);
        }
    }

    /// The Island is Hidden with no fullscreen exception to display.
    pub fn concealed(&self) -> bool {
        self.arbiter.hidden() && !self.arbiter.decision().any_expanded()
    }

    /// 合成器不可见时撤销绘制唤醒，业务期限仍由消息泵处理。
    pub fn suspend_sampling(&mut self) {
        self.retain_alert_loops(|_, _, _| false);
        self.canvas_synced = false;
        self.dirty |= self.content.suspend_sampling(self.now);
        self.flush_canvas_hover();
    }

    /// 指针在画布上的未派发悬停变化按帧节拍合并，静止后归零。
    pub fn has_pending_hover(&self) -> bool {
        match (&self.emitted_canvas_hover, &self.canvas_hover) {
            (None, None) => false,
            (Some(a), Some(b)) => !a.same_target(b) || a.point != b.point,
            _ => true,
        }
    }

    /// Finish a Hidden transition when the compositor cannot present its remaining
    /// frames. The next reveal starts from Hidden, including a permitted Alert.
    pub fn settle_occluded_hidden(&mut self) {
        if self.concealed() {
            for body in &mut self.bodies {
                body.hidden.snap(0.);
            }
            self.discard_expansion();
            self.rebuild_frame(0.);
            self.dirty = false;
        }
    }

    fn rebuild_frame(&mut self, dt: f32) {
        let concealed = self.concealed();
        let dock_viewport = self.anchor_viewport(Anchor::Dock);
        let dock_top = self.dock_top(dock_viewport);
        let dock_bounds = Rect {
            y: dock_top,
            height: dock_viewport.work.bottom() - dock_top,
            ..dock_viewport.work
        };
        // 按缩放前的支点选屏，避免放大后的中心反过来改变可用范围。
        let mut refit = false;
        for i in 0..self.bodies.len() {
            let b = &mut self.bodies[i];
            // 提交布局时以零步长建帧，按实际呈现区分侧边 Compact 读数与展开体。
            // 退场时已无布局目标，沿用最后一次选形。
            if dt == 0.
                && matches!(b.id, BlobId::Expanded(_))
                && let Some(t) = self.last_targets.iter().find(|t| t.id == b.id)
            {
                b.uses_expanded_shape = t.expansion().is_some();
            }
            // 退场和整体隐藏期间可能已无布局目标，不能沿用系统按钮已经占用的旧槽。
            if (concealed || b.presence == Presence::Retiring)
                && let Some(slot) = b.taskbar_slot
                && !self
                    .taskbar(self.monitor_at(slot.midpoint()).1)
                    .is_some_and(|bar| {
                        [DockPosition::TaskbarLeft, DockPosition::TaskbarRight]
                            .into_iter()
                            .any(|side| bar.slot(side, self.taskbar_minimum()) == Some(slot))
                    })
            {
                self.bodies[i].taskbar_slot = None;
                self.bodies[i].dirty = true;
                self.dirty = true;
            }
            let b = &self.bodies[i];
            let work = if b.id.moves_with(Anchor::Dock) {
                dock_bounds
            } else {
                self.monitor_at(b.geom.center()).1.work
            };
            if b.scale_bounds != Some(work) {
                let b = &mut self.bodies[i];
                // 副屏的任务栏边界可以单独改变，即便静止轮廓不动也要重算出血裁切。
                if b.scale_bounds
                    .is_some_and(|old| old.bottom() != work.bottom())
                {
                    b.dirty = true;
                    self.dirty = true;
                }
                b.scale_bounds = Some(work);
                if b.scale.value > 1. || b.scale_x.value > 1. {
                    b.invalidate_content();
                    refit = true;
                }
            }
        }
        if refit {
            // 跨屏拖动先切换位置，旧屏的缩放边界可能让液桥误连。按新轮廓复核，不推进弹簧。
            let style = Motion::new(self.theme.as_deref(), self.reduced);
            scene::bridges(&mut self.bodies, 0., &style);
            self.dirty = true;
        }
        // A split or a disappearing Blob changes the old surface too. Carry its
        // pending paint to the surviving members before rebuilding the cluster list.
        for cluster in &self.frame.clusters {
            if cluster.blobs().len() > 1
                && cluster
                    .blobs()
                    .iter()
                    .any(|&i| self.body(&self.frame.blobs[i].id).is_none_or(|b| b.dirty))
            {
                for &i in cluster.blobs() {
                    if let Some(b) = self
                        .bodies
                        .iter_mut()
                        .find(|b| b.id == self.frame.blobs[i].id)
                    {
                        b.dirty = true;
                    }
                }
            }
        }
        // 完全隐藏时仍绘制原场景的退场；有穿透时只保留获准锚点及其展开体。
        let fullscreen = (self.arbiter.hidden() && !concealed).then_some(self.arbiter.decision());
        self.frame.rebuild(&self.bodies, self.reduced, fullscreen);
        self.sync_theme_shapes();
        let can_cycle = !concealed && self.preview.is_none();
        let dragging = self.dragging_blob();
        let pinned = self
            .pin
            .as_ref()
            .is_some_and(|p| p.center_offset().is_some());
        self.content
            .begin_frame(self.now, self.reduced, self.theme_shader_active());
        self.dirty |= self
            .content
            .avoid_merge_text_overlap(&mut self.bodies, &self.frame.blobs);
        for c in &mut self.frame.clusters {
            let mut settled = true;
            let mut morph = false;
            let mut bounds = c.bounds;
            let mut raster_stable = true;
            let mut dirty = false;
            let screen = Viewport::nearest_x(&self.monitors, c.bounds.midpoint().x, |s| s.1)
                .map_or(self.viewport, |s| s.1);
            // 正文共用液桥遮罩，只检查合成在整簇上方的不透明 Blob。
            let top = *c.blobs().last().expect("簇内至少有一个 Blob");
            for (slot, &i) in c.blobs().iter().enumerate() {
                let blob = &mut self.frame.blobs[i];
                let id = blob.id;
                let b = self
                    .bodies
                    .iter_mut()
                    .find(|b| b.id == id)
                    .expect("frame Blob has a Body");
                bounds = bounds.union(b.surface_rect(b.geom.target_rect()).outset(BLEED));
                morph |= matches!(id, BlobId::Expanded(_)) || id.more();
                if pinned {
                    // 画布和轮廓都对齐变换后的支点，宽高变化不会改变光栅参照。
                    let p = b.transform(self.reduced).0;
                    blob.raster_x = p.x;
                    blob.raster_y = p.y;
                } else if id.dock() || id.detached() {
                    // 工作区按各自所在屏取边界；只有 Dock 允许贴顶栏，任务栏则贴实测空隙。
                    let work = if id.dock() {
                        blob.raster_x = self.dock_position.raster_x(
                            dock_viewport,
                            blob.contour,
                            b.taskbar_slot,
                        );
                        dock_bounds
                    } else {
                        screen.work
                    };
                    let r = b.surface_rect(b.geom.rect());
                    let flat = auto_hide::flat_edge(r, b.taskbar_slot.unwrap_or(work));
                    blob.contour.flat_edge = flat;
                    if id.detached() && r.width < r.height && flat != 0. {
                        blob.raster_x = if flat < 0. { r.x } else { r.right() };
                    }
                }
                // 只看决定光栅原点的轴，正文滚动或按钮悬停不能让整个簇切回亚像素。
                raster_stable &= b.geom.x.is_settled()
                    && (pinned
                        || blob.raster_x == blob.contour.center.x
                        || b.geom.width.is_settled() && b.scale_x.is_settled())
                    && b.geom.y.is_settled()
                    && (pinned || b.geom.height.is_settled())
                    && b.scale.is_settled()
                    && b.hidden.is_settled()
                    && b.nudge.is_settled();
                settled &= if concealed {
                    b.hidden.is_settled()
                } else {
                    b.settled() && self.content.blob_settled(&id, self.now)
                };
                // 背景单独裁剪，矮屏上同簇的展开体也可能完全遮住锚点。仅滚动画布需要检查。
                let background_covered = || {
                    // 仅内置合成检查遮挡。有色板时根底色替代背景，程序回退也须停帧。
                    if self.theme.as_ref().is_some_and(|t| t.palette.is_some()) {
                        return true;
                    }
                    let rect = self.frame.blobs[i].contour.rect();
                    c.blobs()[slot + 1..].iter().any(|&j| {
                        let front = &self.frame.blobs[j];
                        front.opacity == 1. && front.contour.ink_distance(rect) <= 0.
                    })
                };
                // 仅刷新有可见循环的簇。外形弹簧仍能落位，保持静止吸附与交换链复用。
                if can_cycle
                    && self.content.cycle_visible(
                        b,
                        &self.frame.blobs[top + 1..],
                        background_covered,
                        screen.monitor,
                        dt,
                        self.theme.as_deref(),
                    )
                {
                    b.invalidate_content();
                    // 快照同步也会预采样本帧。即便最后一个绑定刚好结束，仍须提交这次失效。
                    self.dirty = true;
                }
                self.frame.blobs[i].content_revision = b.content_revision;
                dirty |= b.dirty;
            }
            c.settled = settled;
            c.taskbar_top = screen.taskbar_top();
            c.morph_bounds = (morph && !dragging).then_some(bounds);
            c.raster_stable = raster_stable;
            c.dirty = dirty || !settled;
        }
    }

    /// Settled motion can coexist with a one-shot deadline (e.g. a paused layout before entry).
    pub fn is_settled(&self) -> bool {
        if self.concealed() {
            return self.bodies.iter().all(|b| b.hidden.is_settled());
        }
        let fullscreen = self.arbiter.hidden().then_some(self.arbiter.decision());
        self.menu.as_ref().is_none_or(Menu::settled)
            && self.navigation.as_ref().is_none_or(Navigation::settled)
            && self.animation_start().is_none_or(|at| at > self.now)
            && self.content.settled(fullscreen)
            && self
                .bodies
                .iter()
                .filter(|b| fullscreen.is_none_or(|d| b.id.fullscreen_visible(d)))
                .all(Body::settled)
    }

    /// Returns true exactly when the host has a frame to present. No allocation or
    /// text measurement is needed to sample a frame of an established animation.
    pub fn advance(&mut self, dt: f32, now: Duration) -> bool {
        self.canvas_synced = false;
        self.expire_input(now);
        // 只有材质时间在变化时，复用已排版的静止帧和 D2D 内容。
        let animated = self.theme_animated();
        if animated {
            self.theme_seconds += f64::from(dt.max(0.));
        }
        if !self.dirty && self.is_settled() {
            self.flush_canvas_hover();
            return animated;
        }
        // 只钳制真实帧间隔，再换算动效相位。循环读数不丢弃长帧时间。
        let style = Motion::new(self.theme.as_deref(), self.reduced);
        let speed = style.speed;
        let real_dt = crate::spring::frame_dt(dt);
        let mut frame_dt = real_dt * speed;
        // 极慢主题的步长可能小到无法从归一化相位扣除，隐藏和退场仍须能收尾。
        if 1. - frame_dt == 1.
            && (self.concealed() || self.bodies.iter().any(|b| b.presence == Presence::Retiring))
        {
            frame_dt = real_dt;
        }
        if let Some(menu) = &mut self.menu {
            menu.advance(frame_dt, &style, self.cursor);
        }
        if let Some(nav) = &mut self.navigation {
            nav.advance(frame_dt, &style);
        }
        // 每组只等自己的迁移墨迹。先采样旧坐标系，内容推进时再换回新坐标系。
        self.expansions.retain_mut(|motion| {
            let body = |id| self.bodies.iter().find(|b| b.id == id);
            let Some(card) = body(BlobId::Expanded(motion.anchor)) else {
                return false;
            };
            if motion.departing.is_some() {
                motion.departing = body(BlobId::Anchor(motion.anchor))
                    .filter(|b| self.content.crosses_anchor(b, card, self.reduced))
                    .map(|_| card.axes(self.reduced)[0]);
            }
            if !self.reduced {
                // 提醒交接先等同组接管轮廓，再推进共用相位。
                motion.advance(card.shape_dt(frame_dt, now, speed), card, &style);
            }
            true
        });
        for b in &mut self.bodies {
            let content_moving = !self.content.blob_settled(&b.id, self.now);
            if content_moving {
                b.content_revision = b.content_revision.wrapping_add(1);
            }
            b.dirty |= !b.settled() || content_moving;
            let fading_ink = if self.reduced && content_moving {
                self.content.fading_ink(b)
            } else {
                None
            };
            let motion = self.expansions.iter().find(|m| m.anchor == *b.id.anchor());
            let waiting =
                matches!(b.id, BlobId::Anchor(_)) && motion.is_some_and(|m| m.departing.is_some());
            b.geom.hold_horizontal(waiting);
            for slot in &mut b.segments {
                slot.geom.hold_horizontal(waiting);
            }
            b.advance(
                frame_dt,
                &style,
                self.now,
                fading_ink,
                motion.filter(|_| !self.reduced),
            );
            // 降动效的宽高弹簧可能先触及限速，按实时尺寸贴边，避免旧胶囊从展开体后露出。
            if self.reduced
                && let Some(pin) = &self.pin
                && pin.center_offset().is_none()
                && matches!(b.id, BlobId::Expanded(_))
                && !b.geom.settled()
            {
                let size = Size::new(b.geom.width.value, b.geom.height.value);
                let layout = LayoutMetrics::get(self.theme.as_deref());
                let center = pin.place(self.viewport, size, layout).midpoint();
                b.geom.x.value = center.x;
                b.geom.y.value = center.y;
            }
        }
        self.content.advance(
            frame_dt,
            dt * speed,
            self.now,
            &style,
            &self.bodies,
            &self.expansions,
        );
        scene::bridges(&mut self.bodies, frame_dt, &style);
        self.finish_flights();
        self.bodies.retain(|b| {
            let keep = b.presence != Presence::Retiring
                || !b.settled()
                || b.opacity.value != 0.
                || self.reduced && !self.content.blob_settled(&b.id, self.now);
            if !keep && let BlobId::Expanded(anchor) = b.id {
                self.expansions.retain(|m| m.anchor != anchor);
            }
            keep
        });
        if self.concealed() && self.bodies.iter().all(|b| b.hidden.is_settled()) {
            self.discard_expansion();
        }
        // 先兑现自动聚焦，再把正文的内容版本写入本帧。
        if let Some(hit) = &self.pending_editor
            && self.editor_target(hit).is_some()
        {
            let hit = self.pending_editor.take().expect("已核对自动聚焦目标");
            self.begin_editing(hit, None);
        }
        self.rebuild_frame(dt * speed);
        for b in &mut self.bodies {
            b.dirty = false;
        }
        self.dirty = false;
        // 重排中的轨道仍会经过静止指针；用本帧几何续接预览，松手时不会跳位。
        self.canvas_synced = false;
        if self.slider.is_some()
            && let Some(p) = self.cursor
        {
            self.scrub_slider(p);
        } else if self.track_pointer() {
            self.update_auto_hide();
        }
        self.flush_canvas_hover();
        true
    }

    /// 仅在桌面帧成功提交后确认首次呈现。设备丢失重试时不提前响铃或标记已读。
    pub fn record_presented_alerts(&mut self) {
        if self.preview.is_some() {
            return;
        }
        // 横排 peek 在锚点首位，侧边 peek 与其余提醒在展开体首位。
        for target in &self.last_targets {
            let Some(Owner::Alert(id)) = target.segments.first().map(|s| &s.owner) else {
                continue;
            };
            let Some((channel, level, looping)) = self.arbiter.record_alert(id, || {
                let Some(body) = self.bodies.iter().find(|b| b.id == target.id) else {
                    return false;
                };
                let Some(blob) = self.frame.blobs.iter().find(|b| b.id == target.id) else {
                    return false;
                };
                let mut visible = false;
                self.content.draw(body, self.reduced, |c| {
                    if !visible
                        && matches!(c.owner, Owner::Alert(owner) if owner == id)
                        && (c.interactive || c.blocks_input)
                    {
                        visible = alert_content_visible(blob, &c);
                    }
                });
                visible
            }) else {
                continue;
            };
            self.events
                .push(if id.plugin.as_ref() == HOST_ALERT_CHANNEL {
                    StageEvent::HostAlertShown(id.id.clone())
                } else {
                    let owner = looping.then(|| {
                        self.alert_loops.push((id.clone(), channel.channel.clone()));
                        id.clone()
                    });
                    StageEvent::AlertShown(channel, level, owner)
                });
        }
    }
}

fn alert_content_visible(blob: &scene::SceneBlob, c: &DrawCommand<'_>) -> bool {
    // 只检查所属 Blob 的实时轮廓，凹口裁掉中心时与导航共用边缘和多边形求交。
    let visible = |mut rect: Rect| {
        if let Some(clip) = c.page_clip {
            rect = rect.intersection(clip);
        }
        if let Some(window) = c.digit_window {
            rect = rect.intersection(window);
        }
        rect.width > 0.
            && rect.height > 0.
            && navigation::contour_hit(
                Contour::new(rect, c.radius, 2.),
                |p| (blob.sdf(p) <= 0.).then_some(true),
                || Some((blob.shape.as_ref()?, blob.contour)),
            )
    };
    if let Some(ch) = c.glyph {
        return !ch.is_whitespace() && visible(c.rect);
    }
    if let Paint::Text(run) = c.paint
        && let Some(words) = &run.words
    {
        // 与绘制一致：排版框按文字倍率居中，不能用动画中的 View 宽度推算字距。
        let center = c.rect.midpoint();
        let left = center.x - c.layout_size.width * c.scale * 0.5;
        let height = c.layout_size.height.min(run.metrics.line_height) * c.scale;
        return words.iter().any(|word| {
            visible(Rect::new(
                left + word.start * c.scale,
                center.y - height * 0.5,
                (word.end - word.start) * c.scale,
                height,
            ))
        });
    }
    // shortcut: 其余内容按图元范围求交，需区分笔画间隙时再引入字形轮廓。
    visible(c.rect)
}

#[test]
fn theme_environment_survives_updates_switches_and_transient_sync() {
    use crate::{layout::Monospace, theme::palette::Palette};

    let work = Rect::new(0., 0., 1280., 720.);
    let viewport = Viewport {
        monitor: work,
        work,
    };
    let mut stage = Stage::new(viewport, false, Monospace);
    let now = Duration::ZERO;
    let mut env = ThemeEnvironment {
        system_light: true,
        high_contrast: false,
        reduce_transparency: true,
        system_accent: Some(Color::rgb(0x123456)),
        text_scale_percent: 150,
    };
    stage.handle(Input::ThemeEnvironment(env), now);
    assert!(stage.theme().is_none());

    let mut source = Arc::new(Theme {
        shader: Some([0].into()),
        animated: true,
        uniforms: [[0.; 4]].into(),
        palette: Some(Arc::new(Palette {
            light: Some(Default::default()),
            dark: Some(Default::default()),
        })),
        font_scale: Some(1.25),
        ..Default::default()
    });
    stage.handle(Input::Theme(Some(source.clone())), now);
    stage.advance(0.5, now);
    let first = stage.theme().unwrap().clone();
    assert!(first.is_light() && first.reduce_transparency);
    assert_eq!(first.system_accent, env.system_accent);
    assert_eq!(first.font_scale, Some(1.875));
    assert_eq!(source.font_scale, Some(1.25));
    stage.handle(Input::ThemeEnvironment(env), now);
    assert!(Arc::ptr_eq(&first, stage.theme().unwrap()));

    Arc::make_mut(&mut source).uniforms = [[1.; 4]].into();
    stage.handle(Input::Theme(Some(source.clone())), now);
    assert!(first.same_program(stage.theme().unwrap()));
    env.system_light = false;
    env.high_contrast = true;
    stage.handle(Input::ThemeEnvironment(env), now);
    let active = stage.theme().unwrap();
    assert!(!active.is_light() && active.high_contrast);
    assert_eq!(active.font_scale, Some(1.875));
    assert_eq!(active.uniforms, source.uniforms);
    assert_eq!(stage.theme_inputs().0, 0.5);

    env.text_scale_percent = 200;
    stage.handle(Input::ThemeEnvironment(env), now);
    let mut child = Stage::new(viewport, false, Monospace);
    stage.sync_transient_theme(&mut child, now);
    assert!(Arc::ptr_eq(stage.theme().unwrap(), child.theme().unwrap()));
    assert_eq!(child.theme().unwrap().font_scale, Some(2.5));

    stage.handle(Input::Theme(None), now);
    assert!(stage.theme().is_none());
    Arc::make_mut(&mut source).palette = None;
    stage.handle(Input::Theme(Some(source)), now);
    assert_eq!(stage.theme().unwrap().font_scale, Some(1.25));
}
