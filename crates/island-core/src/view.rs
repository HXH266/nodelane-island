//! Immutable View trees declared by plugins. Coordinates and sizes are DIP.
//!
//! A View is produced off the UI thread (on a plugin thread) and travels inside an
//! [`ActivitySnapshot`](crate::activity::ActivitySnapshot) or
//! [`AlertSnapshot`](crate::activity::AlertSnapshot). Images arrive already decoded.

use crate::theme::palette::{Role, SurfaceId, Usage};
use std::{collections::BTreeMap, num::NonZeroU16, sync::Arc};

/// Stable identity of a View node. Nodes with equal Keys in two consecutive trees—or across
/// Compact and Expanded within the same Activity—are the same thing and transition or migrate
/// instead of being duplicated.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key(pub Arc<str>);

impl From<&str> for Key {
    fn from(key: &str) -> Self {
        Self(key.into())
    }
}

/// Width and height in DIP.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: f32,
    pub height: f32,
}

impl Size {
    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }
}

/// Axis-aligned rectangle in DIP.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn right(self) -> f32 {
        self.x + self.width
    }

    pub const fn bottom(self) -> f32 {
        self.y + self.height
    }

    pub const fn center(self) -> (f32, f32) {
        (self.x + self.width * 0.5, self.y + self.height * 0.5)
    }

    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.right() && y >= self.y && y <= self.bottom()
    }
}

/// sRGB color with straight (non-premultiplied) alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
    // 保留原色供内置外观使用；同一 RGBA 在文字、图表、徽标上可有不同的画刷。
    pub role: Role,
    pub usage: Usage,
    pub surface: SurfaceId,
}

impl Color {
    pub const ISLAND_BG: Self = Self::rgba(0x0000_00FF);
    pub const SURFACE_SUBTLE: Self = Self::rgba(0xFFFF_FF1A);
    pub const SURFACE_HOVER: Self = Self::rgba(0xFFFF_FF29);
    pub const SURFACE_PRESSED: Self = Self::rgba(0xFFFF_FF38);
    pub const DIVIDER: Self = Self::rgba(0xFFFF_FF1A);
    pub const TEXT_PRIMARY: Self = Self::rgba(0xFFFF_FFFF);
    pub const TEXT_SECONDARY: Self = Self::rgba(0xEBEB_F5B8);
    pub const TEXT_TERTIARY: Self = Self::rgba(0xEBEB_F58A);
    pub const TEXT_DISABLED: Self = Self::rgba(0xEBEB_F547);
    pub const ICON_DISABLED: Self = Self::rgba(0xFFFF_FF40);
    pub const ACCENT_DEFAULT: Self = Self::rgba(0x0A84_FFFF);
    pub const SEMANTIC_POSITIVE: Self = Self::rgba(0x30D1_58FF);
    pub const SEMANTIC_WARNING: Self = Self::rgba(0xFF9F_0AFF);
    pub const SEMANTIC_DESTRUCTIVE: Self = Self::rgba(0xFF45_3AFF);

    /// Parses `0xRRGGBBAA`.
    pub const fn rgba(value: u32) -> Self {
        let [r, g, b, a] = value.to_be_bytes();
        Self {
            r,
            g,
            b,
            a,
            role: Role::Raw,
            usage: Usage::Auto,
            surface: SurfaceId::Root,
        }
    }

    /// Parses `0xRRGGBB` as opaque.
    pub const fn rgb(value: u32) -> Self {
        Self::rgba((value << 8) | 0xFF)
    }

    pub fn with_alpha(self, alpha: f32) -> Self {
        let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        Self { a, ..self }
    }

    /// WCAG relative luminance contrast against `#000000FF` after sRGB-gamma premultiplication.
    pub fn contrast_on_black(self) -> f32 {
        let alpha = f32::from(self.a) / 255.0;
        let linear = |c: u8| -> f32 {
            let s = (f32::from(c) / 255.0) * alpha;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        let lum = 0.2126 * linear(self.r) + 0.7152 * linear(self.g) + 0.0722 * linear(self.b);
        (lum + 0.05) / 0.05
    }

    /// 常态、悬停、按下的底色透明度叠乘作者指定的透明度。
    pub fn accent_button_tints(self) -> (Self, Self, Self) {
        let alpha = f32::from(self.a) / 255.;
        (
            self.with_alpha(alpha * 0.20),
            self.with_alpha(alpha * 0.28),
            self.with_alpha(alpha * 0.36),
        )
    }
}

/// Insets in DIP.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Insets {
    pub const fn all(value: f32) -> Self {
        Self {
            left: value,
            top: value,
            right: value,
            bottom: value,
        }
    }

    pub const fn xy(x: f32, y: f32) -> Self {
        Self {
            left: x,
            top: y,
            right: x,
            bottom: y,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Width {
    #[default]
    Intrinsic,
    /// 按内容实测宽度收拢，弹性子项只在内部伸展。
    Fit,
    Fixed(f32),
    /// 不预留内容宽度，平分父级分配的剩余空间。
    Fill,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub width: Width,
    pub height: Option<f32>,
    /// 含内边距的外框限制；最小尺寸不能撑开父级或 Slot。
    pub min: Size,
    pub max: Size,
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            width: Width::Intrinsic,
            height: None,
            min: Size::default(),
            max: Size::new(f32::MAX, f32::MAX),
        }
    }
}

impl Frame {
    pub(crate) fn bounded_width(self, width: f32) -> f32 {
        width.max(self.min.width).min(self.max.width)
    }

    pub(crate) fn bounded_height(self, height: f32) -> f32 {
        height.max(self.min.height).min(self.max.height)
    }
}

/// Options accepted by every View constructor.
#[derive(Clone, Debug, PartialEq)]
pub struct Common {
    pub key: Option<Key>,
    pub padding: Insets,
    pub frame: Frame,
    /// 仅与同一水平栈或垂直栈内的直接兄弟比较，值小的先压缩。
    pub layout_priority: f32,
    pub shrink: bool,
    /// From 0 to 1.
    pub opacity: f32,
    /// 栈的强调色和底面只传给子树，不影响同一胶囊中的其他单元。
    pub tint: Option<Color>,
    pub surface: SurfaceId,
    /// 仅模板图像使用。原图和头像不经过主题画刷。
    pub template: Option<Color>,
}

impl Default for Common {
    fn default() -> Self {
        Self {
            key: None,
            padding: Insets::default(),
            frame: Frame::default(),
            layout_priority: 0.,
            shrink: true,
            opacity: 1.0,
            tint: None,
            surface: SurfaceId::Root,
            template: None,
        }
    }
}

impl Common {
    /// 测量和动作快照共用此上界。即使还不知道实际 Slot，也能排除被外框或内边距压尽的子树。
    pub fn content_limit(&self, offered: Size) -> Size {
        let f = self.frame;
        let p = self.padding;
        let width = match f.width {
            Width::Fixed(w) => f.bounded_width(w),
            _ => f.max.width,
        };
        let height = f.bounded_height(f.height.unwrap_or(f.max.height));
        Size::new(
            (width.min(offered.width) - p.left.max(0.) - p.right.max(0.)).max(0.),
            (height.min(offered.height) - p.top.max(0.) - p.bottom.max(0.)).max(0.),
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub common: Common,
    pub kind: ViewKind,
}

/// 手排页和独立页码的上限。
pub const MAX_PAGES: u8 = 8;

/// 自适应分页限制的是原始项数，最窄时每页仍能放一项。
pub const MAX_GRID_ITEMS: usize = 32;

/// 正文网格的最小格宽、格高和两轴共用的间距，单位均为 DIP。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    pub min_w: f32,
    pub min_h: f32,
    pub spacing: f32,
}

/// 正文排版、单行输入校验和系统粘贴共用同一组硬换行符。
pub const NEWLINES: [char; 7] = [
    '\r', '\n', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
];

/// 原生编辑框按 UTF-16 计数，换行占 CRLF 两个单元。
pub const EDITOR_LIMIT: usize = 32767;

/// 插件正文已统一为 LF，系统控件的长度和选区坐标还要计入每个 CR。
pub fn editor_char_units(c: char) -> usize {
    c.len_utf16() + usize::from(c == '\n')
}

pub fn editor_units(text: &str) -> usize {
    text.chars().map(editor_char_units).sum()
}

/// 阅读和原生编辑共用字号；单行不参与软换行和纵向滚动。
#[derive(Clone, Debug, PartialEq)]
pub struct ScrollStyle {
    pub role: TextStyle,
    pub font: Option<Arc<str>>,
    pub size: f32,
    pub multiline: bool,
    /// 主题切换时旧正文仍可能在退场，换行、命中和绘制必须沿用同一份度量。
    pub metrics: Option<TextMetrics>,
}

impl From<TextStyle> for ScrollStyle {
    fn from(role: TextStyle) -> Self {
        Self {
            role,
            font: None,
            metrics: None,
            size: role.metrics().size,
            multiline: true,
        }
    }
}

impl ScrollStyle {
    pub fn metrics(&self) -> TextMetrics {
        self.metrics
            .unwrap_or_else(|| self.role.resolve(None, self.size))
    }

    pub fn line_height(&self) -> f32 {
        self.metrics().line_height
    }

    pub fn apply_theme(&mut self, theme: &crate::theme::Theme) {
        let metrics = self.role.resolve(Some(theme), self.size);
        self.size = metrics.size;
        self.metrics = Some(metrics);
        if let Some(font) = self.role.font(theme) {
            self.font = Some(font.clone());
        }
    }
}

/// 插件以 LF 正文中的 Unicode 标量计数，零起点，长度为零表示光标。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextSelection {
    pub start: usize,
    pub length: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorEvent {
    Commit,
    Change,
    Focus,
    Blur,
    Submit,
    Cancel,
    SelectionChange,
    Previous,
    Next,
}

impl EditorEvent {
    pub const fn bit(self) -> u16 {
        1 << self as u8
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct EditorOptions {
    pub style: ScrollStyle,
    pub color: Color,
    pub max_length: usize,
    pub readonly: bool,
    pub autofocus: bool,
    pub submit_on_enter: bool,
    pub selection: Option<TextSelection>,
    /// 只传订阅位，不把 Lua 回调带到 UI 线程。
    pub events: u16,
}

impl EditorOptions {
    pub fn listens(&self, event: EditorEvent) -> bool {
        self.events & event.bit() != 0
    }
}

impl Default for EditorOptions {
    fn default() -> Self {
        Self {
            style: TextStyle::Subtitle.into(),
            color: Color::TEXT_PRIMARY,
            max_length: EDITOR_LIMIT,
            readonly: false,
            autofocus: false,
            submit_on_enter: false,
            selection: None,
            events: EditorEvent::Commit.bit(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ViewKind {
    HStack(Stack),
    VStack(Stack),
    ZStack(Stack),
    /// 同一 Expanded 内只切换这一组内容，其余 Slot 保持原位。
    Pager {
        /// 声明网格时按原顺序保存子项，宿主只在布局时分行、分页。
        pages: Vec<View>,
        grid: Option<Grid>,
        /// 从 0 开始的首显页下标，不改变页面顺序。
        initial_page: u8,
        /// Compact 图元 Key 到页根 Key，命中有效目标时优先于首显页。
        open_from: Arc<BTreeMap<Key, Key>>,
        /// 仅声明回调的分页器需要向插件投递翻页通知。
        notify: bool,
        generation: u64,
    },
    PageIndicator {
        index: u8,
        count: u8,
    },
    /// Flexible space with a minimum length along the parent stack axis.
    Spacer {
        min: f32,
    },
    Text(Text),
    /// 由宿主管理阅读位置的只读正文，独占 Expanded 的 bottom Slot。
    ScrollText {
        content: Arc<str>,
        style: TextStyle,
        color: Option<Color>,
        generation: u64,
    },
    /// 阅读时复用滚动正文，只有用户激活后才挂载系统编辑框。
    TextEditor {
        content: Arc<str>,
        placeholder: Arc<str>,
        options: Arc<EditorOptions>,
        /// 连续在场的文档代次；撤回重建时即便 Key 相同也不可继承旧草稿。
        generation: u64,
    },
    Image(Image),
    /// 等径头像按树序叠放；成员仍是可独立迁移的 View。
    AvatarGroup(Arc<[View]>),
    Symbol(Symbol),
    /// Linear progress, value in `[0, 1]`.
    Progress(Progress),
    /// 带缓冲、分段、自定义轨道或不确定态的只读进度条。
    ProgressBar(ProgressBar),
    /// 展开体内可直接调整的归一化读数。拖动只改变宿主预览，松手才提交。
    Slider {
        progress: Progress,
        generation: u64,
    },
    /// 只显示插件确认的状态；点击请求相反的布尔值。
    Toggle {
        value: bool,
        color: Option<Color>,
        generation: u64,
    },
    /// 选中值由快照决定，选项 Key 只在本组内唯一。
    Segmented {
        value: Key,
        options: Arc<[SegmentedOption]>,
        color: Option<Color>,
        generation: u64,
    },
    /// 整圈进度或开口仪表，中心内容按独立的 View 迁移。
    Ring(RingView),
    /// 不确定进度，只声明外观；相位由宿主统一采样。
    Spinner {
        size: Option<f32>,
        color: Option<Color>,
    },
    Series(Series),
    /// Immediate-mode vector commands recorded off the UI thread (`ui.canvas`).
    Canvas(Canvas),
    /// Clickable area. The host keeps only the newest callback for the node identity.
    Button {
        child: Box<View>,
        options: Button,
        /// 回调所属代次，宿主按钮为 0。与视觉迁移的 Key 无关。
        generation: u64,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Button {
    pub accent: Option<Color>,
    /// 跳过常态底色和默认按钮前景，保留交互反馈。
    pub plain: bool,
    /// 命中、反馈和焦点以完整矩形为准，与是否绘制常态底色无关。
    pub bounds: bool,
    pub disabled: bool,
    pub loading: bool,
    pub selected: bool,
    pub accessible_name: Option<Arc<str>>,
    pub hold: Option<ButtonHold>,
}

impl Button {
    pub fn enabled(&self) -> bool {
        !self.disabled && !self.loading
    }
}

/// 只把手势约定送到宿主，回调留在当前代次的插件线程。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ButtonHold {
    pub long_press: bool,
    pub repeat_ms: Option<NonZeroU16>,
}

/// Cross-axis alignment of stack children.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    Start,
    #[default]
    Center,
    End,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stack {
    pub spacing: f32,
    pub align: Align,
    pub children: Vec<View>,
}

/// Content Transition kinds a plugin may choose. The host drives every frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContentTransition {
    Numeric,
    Fade,
    /// `transition = "none"`：同一文本节点直接换字，省略参数仍使用宿主默认过渡。
    Instant,
}

/// Type ramp roles of `ui.text`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextStyle {
    #[default]
    Label,
    Metric,
    Title,
    Subtitle,
    Kpi,
    Caption,
}

/// Values of the visual specification type ramp.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextMetrics {
    pub size: f32,
    pub optical_size: f32,
    pub weight: u16,
    pub line_height: f32,
    /// Letter spacing in em.
    pub tracking: f32,
    /// OpenType `tnum`.
    pub tabular: bool,
}

impl TextStyle {
    pub fn font(self, theme: &crate::theme::Theme) -> Option<&Arc<str>> {
        theme
            .typography
            .get(&self)
            .and_then(|t| t.font.as_ref())
            .or(theme.font.as_ref())
    }

    pub fn themed(self, theme: Option<&crate::theme::Theme>) -> TextMetrics {
        self.resolve(theme, self.metrics().size)
    }

    // 编辑框可自带基准字号。角色倍率相对基准，指定字号则直接替换；最后统一缩放一次。
    fn resolve(self, theme: Option<&crate::theme::Theme>, base: f32) -> TextMetrics {
        let mut m = self.metrics();
        let role = theme.and_then(|t| t.typography.get(&self));
        let global = theme.and_then(|t| t.font_scale).unwrap_or(1.);
        let size = role
            .and_then(|r| r.font_size)
            .unwrap_or(base * role.and_then(|r| r.font_scale).unwrap_or(1.));
        m.line_height = role
            .and_then(|r| r.line_height)
            .unwrap_or(m.line_height * (size / m.size))
            * global;
        m.size = size * global;
        m.optical_size = m.size;
        m.weight = role
            .and_then(|r| r.font_weight)
            .or_else(|| theme.and_then(|t| t.font_weight))
            .unwrap_or(m.weight);
        m.tracking = role.and_then(|r| r.tracking).unwrap_or(m.tracking);
        m
    }

    pub fn color(self, color: Option<Color>) -> Color {
        color.unwrap_or(match self {
            Self::Subtitle => Color::TEXT_SECONDARY,
            Self::Caption => Color::TEXT_TERTIARY,
            _ => Color::TEXT_PRIMARY,
        })
    }

    pub const fn metrics(self) -> TextMetrics {
        let (size, weight, line_height, tracking, tabular) = match self {
            Self::Label => (12.5, 550, 16.0, 0.01, false),
            Self::Metric => (13.0, 600, 16.0, 0.0, true),
            Self::Title => (15.0, 600, 20.0, -0.01, false),
            Self::Subtitle => (13.0, 400, 18.0, 0.0, false),
            Self::Kpi => (24.0, 600, 28.0, -0.02, true),
            Self::Caption => (11.0, 500, 14.0, 0.02, true),
        };
        TextMetrics {
            size,
            optical_size: size,
            weight,
            line_height,
            tracking,
            tabular,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Truncate {
    Head,
    Middle,
    #[default]
    Tail,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollMode {
    Once,
    Loop,
    Bounce,
}

/// 只移动溢出的单行文字；降低动态效果和静态预览仍按 truncate 省略。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TextScroll {
    Auto {
        mode: ScrollMode,
        /// 未指定单程时长时的速度，单位为 DIP/s。
        speed: f32,
        duration_ms: Option<u32>,
        delay_ms: u32,
        /// 仅往返滚动在终点停留。
        end_delay_ms: u32,
        /// 循环滚动时两份文字之间的间距，单位为 DIP。
        gap: f32,
    },
    Progress(crate::clock::ProgressBinding),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextReveal {
    #[default]
    Sweep,
    /// 进度大于零时立即为整段着色。
    Step,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextSpan {
    /// 在插件线程按拼接后的 UTF-16 计数，排版和绘制共用原文位置。
    pub range: std::ops::Range<u32>,
    pub color: Option<Color>,
    pub highlight: bool,
    pub progress: Option<crate::clock::ProgressBinding>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    pub content: Arc<str>,
    pub spans: Arc<[TextSpan]>,
    pub truncate: Truncate,
    pub scroll: Option<TextScroll>,
    pub style: TextStyle,
    pub color: Option<Color>,
    /// 仅作用于带进度的片段，缺省跟随当前强调色。
    pub fill_color: Option<Color>,
    pub reveal: TextReveal,
    /// Maximum line count; Compact Slots always render a single line.
    pub lines: u8,
    /// `None` lets the host choose the default for the node kind.
    pub transition: Option<ContentTransition>,
}

/// Immutable premultiplied BGRA pixels decoded on a plugin thread via `ui.image`.
#[derive(Debug, PartialEq, Eq)]
pub struct DecodedImage {
    /// 预缩放前的像素宽高。纹理尺寸已取整，不能用来推断原图比例。
    pub natural: (u32, u32),
    pub width: u32,
    pub height: u32,
    /// 原始内容与静态图像处理参数的哈希，和纹理尺寸一起作为 GPU 缓存键。
    pub source_hash: u64,
    /// 仅在所有像素均不透明时为真。解码时判定，UI 线程不扫描像素。
    pub opaque: bool,
    pub bgra: Box<[u8]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFit {
    Stretch,
    Cover,
    Contain,
    /// 头像组成员：居中裁剪，始终绘制正圆和纯黑分隔边。
    Avatar,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub source: Arc<DecodedImage>,
    pub size: Option<Size>,
    /// None uses the host's corner for the current Presentation.
    pub corner: Option<f32>,
    pub fit: ImageFit,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Symbol {
    pub id: SymbolId,
    pub size: Option<f32>,
    pub color: Option<Color>,
    /// 显式指定徽标底色时，按当前呈现使用封面尺寸与圆角。
    pub badge: Option<Color>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Progress {
    pub value: f32,
    /// 有绑定时 value 保留时钟锚点处的静态读数。
    pub binding: Option<crate::clock::ProgressBinding>,
    pub color: Option<Color>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SegmentedOption {
    pub key: Key,
    pub label: Arc<str>,
    pub disabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeriesKind {
    Waveform,
    Equalizer,
    Sparkline,
}

/// 一份有界的归一化采样快照，不依赖音频源或宿主计时器。
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub kind: SeriesKind,
    pub samples: Arc<[f32]>,
    pub color: Option<Color>,
    /// 波形的已播放比例，其他图形保持 1。
    pub progress: f32,
    pub binding: Option<crate::clock::ProgressBinding>,
    /// 滚动窗口中的同一下标不再对应同一采样点，直接显示新快照。
    pub instant: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RingView {
    pub ring: Ring,
    pub center: Option<Box<View>>,
}

/// 绘制只需环形读数，中心子树不随每个 Paint 复制或比较。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ring {
    pub value: f32,
    pub binding: Option<crate::clock::ProgressBinding>,
    pub color: Option<Color>,
    pub width: Option<f32>,
    /// 从正上方顺时针量取的度数，与读数增长方向无关。
    pub start_angle: f32,
    pub clockwise: bool,
    /// 连续轨道的圆头以弧线端点为圆心。
    pub round: bool,
    pub segments: u8,
    pub gauge: bool,
}

impl Ring {
    pub const MAX_SEGMENTS: u8 = 60;

    pub fn stroke(self, diameter: f32) -> f32 {
        self.width
            .map_or_else(|| (diameter / 11.).clamp(2., 4.), |w| w.min(diameter * 0.5))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProgressBar {
    pub progress: Progress,
    pub buffer: Option<f32>,
    pub segments: u8,
    pub track: Color,
    pub indeterminate: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradientKind {
    Linear { from: (f32, f32), to: (f32, f32) },
    Radial { center: (f32, f32), radius: f32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasGradient {
    pub kind: GradientKind,
    pub stops: Box<[(f32, Color)]>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CanvasBrush {
    Solid(Color),
    Gradient(Arc<CanvasGradient>),
}

impl From<Color> for CanvasBrush {
    fn from(color: Color) -> Self {
        Self::Solid(color)
    }
}

/// Vector command recorded in [`Canvas`]. Coordinates are local DIP relative to the canvas top-left.
#[derive(Clone, Debug, PartialEq)]
pub enum CanvasOp {
    Line {
        from: (f32, f32),
        to: (f32, f32),
        width: f32,
        color: CanvasBrush,
    },
    Rect {
        rect: Rect,
        corner: f32,
        color: CanvasBrush,
    },
    Path {
        points: Arc<[(f32, f32)]>,
        width: f32,
        closed: bool,
        fill: bool,
        color: CanvasBrush,
    },
    /// 角度以正右方为零，顺时针为正，扫角不超过一圈。
    Arc {
        center: (f32, f32),
        radius: f32,
        start: f32,
        sweep: f32,
        width: f32,
        color: CanvasBrush,
    },
    Bezier {
        from: (f32, f32),
        control1: (f32, f32),
        control2: Option<(f32, f32)>,
        to: (f32, f32),
        width: f32,
        color: CanvasBrush,
    },
    /// 以子指令限定裁剪范围，不允许跨组修改裁剪状态。
    Clip { rect: Rect, ops: Arc<[CanvasOp]> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CanvasScroll {
    pub vertical: bool,
    pub period_ms: NonZeroU16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Canvas {
    pub width: f32,
    pub height: f32,
    pub ops: Arc<[CanvasOp]>,
    pub scroll: Option<CanvasScroll>,
    /// 只直切绘制指令，循环滚动仍由宿主驱动。
    pub instant: bool,
    /// 是否向插件回传归一化悬停坐标。
    pub hover: bool,
    /// 回调所属代次，宿主画布为 0。
    pub generation: u64,
}

impl Canvas {
    pub fn same_ink(&self, other: &Self) -> bool {
        self.width == other.width
            && self.height == other.height
            && self.ops == other.ops
            && self.scroll == other.scroll
    }

    /// 有限尺寸相除也可能溢出。绘制、遮挡和续帧只认同一份可逆变换。
    pub fn scale_to(&self, rect: Rect) -> Option<(f32, f32)> {
        let (x, y) = (rect.width / self.width, rect.height / self.height);
        (x > 0. && y > 0. && x.is_normal() && y.is_normal() && (x * y).is_normal())
            .then_some((x, y))
    }
}

/// 视图和离线插件标识共用的系统图标码位。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SymbolId(char);

impl SymbolId {
    pub fn glyph(self) -> char {
        self.0
    }

    pub fn parse(name: &str) -> Option<Self> {
        let mut chars = name.chars();
        if let (Some(only), None) = (chars.next(), chars.next()) {
            return Some(Self(only));
        }
        Some(Self(match name {
            "Timer" => '\u{E916}',
            "Clock" => '\u{E823}',
            "Play" => '\u{E768}',
            "Pause" => '\u{E769}',
            "Stop" => '\u{E71A}',
            "Previous" => '\u{E892}',
            "Next" => '\u{E893}',
            "Music" => '\u{EC4F}',
            "Volume" => '\u{E767}',
            "Mute" => '\u{E74F}',
            "Battery" => '\u{E83F}',
            "BatteryCharging" => '\u{E945}',
            "BatteryLow" => '\u{E851}',
            "Bluetooth" => '\u{E702}',
            "Headphones" => '\u{E7F6}',
            "Mic" => '\u{E720}',
            "Video" => '\u{E714}',
            "Download" => '\u{E896}',
            "Check" => '\u{E73E}',
            "Warning" => '\u{E7BA}',
            "Dismiss" => '\u{E711}',
            "Phone" => '\u{E717}',
            "PhoneHangUp" => '\u{E778}',
            "Calendar" => '\u{E787}',
            "Bell" => '\u{EA8F}',
            "Wifi" => '\u{E701}',
            "Refresh" => '\u{E72C}',
            "Info" => '\u{E946}',
            "Add" => '\u{E710}',
            "Remove" => '\u{E738}',
            "More" => '\u{E712}',
            "Settings" => '\u{E713}',
            "Search" => '\u{E721}',
            "Edit" => '\u{E70F}',
            "Delete" => '\u{E74D}',
            "Save" => '\u{E74E}',
            "Copy" => '\u{E8C8}',
            "Share" => '\u{E72D}',
            "Pin" => '\u{E718}',
            "Unpin" => '\u{E77A}',
            "ChevronLeft" => '\u{E76B}',
            "ChevronRight" => '\u{E76C}',
            "ChevronUp" => '\u{E70E}',
            "ChevronDown" => '\u{E70D}',
            "Shuffle" => '\u{E8B1}',
            "RepeatOne" => '\u{E8ED}',
            "RepeatAll" => '\u{E8EE}',
            "List" => '\u{EA37}',
            "Heart" => '\u{EB51}',
            "HeartFill" => '\u{EB52}',
            "Speakers" => '\u{E7F5}',
            "MicOff" => '\u{EC54}',
            "Camera" => '\u{E722}',
            "Brightness" => '\u{E706}',
            "QuietHours" => '\u{E708}',
            "Airplane" => '\u{E709}',
            "Lock" => '\u{E72E}',
            "Unlock" => '\u{E785}',
            "Location" => '\u{E81D}',
            "Globe" => '\u{E774}',
            "Cloud" => '\u{E753}',
            "Upload" => '\u{E898}',
            "Sync" => '\u{E895}',
            "Folder" => '\u{E8B7}',
            "Document" => '\u{E8A5}',
            "Mail" => '\u{E715}',
            "History" => '\u{E81C}',
            "Error" => '\u{E783}',
            _ => return None,
        }))
    }
}

impl View {
    /// 全幅背景只接受图片、画布或一层按声明顺序叠放的图片与画布。
    pub fn is_background(&self) -> bool {
        let plain = |v: &View| {
            v.common.padding == Insets::default()
                && v.common.frame == Frame::default()
                && v.common.layout_priority == 0.
                && v.common.shrink
        };
        let layer = |v: &View| {
            plain(v)
                && match &v.kind {
                    ViewKind::Image(i) => i.fit != ImageFit::Avatar,
                    ViewKind::Canvas(c) => {
                        c.width.is_finite()
                            && c.width > 0.
                            && c.height.is_finite()
                            && c.height > 0.
                            && !c.ops.is_empty()
                            && !c.hover
                    }
                    _ => false,
                }
        };
        match &self.kind {
            ViewKind::ZStack(s) => {
                plain(self)
                    && s.spacing == 0.
                    && s.align == Align::Center
                    && !s.children.is_empty()
                    && s.children.iter().all(layer)
            }
            _ => layer(self),
        }
    }

    pub(crate) fn children(&self) -> &[View] {
        match &self.kind {
            ViewKind::HStack(s) | ViewKind::VStack(s) | ViewKind::ZStack(s) => &s.children,
            ViewKind::AvatarGroup(avatars) => avatars,
            ViewKind::Pager { pages, .. } => pages,
            ViewKind::Button { child, .. }
            | ViewKind::Ring(RingView {
                center: Some(child),
                ..
            }) => std::slice::from_ref(child.as_ref()),
            _ => &[],
        }
    }

    pub fn new(kind: ViewKind) -> Self {
        Self {
            common: Common::default(),
            kind,
        }
    }

    pub fn key(mut self, key: impl Into<Key>) -> Self {
        self.common.key = Some(key.into());
        self
    }

    pub fn padding(mut self, padding: Insets) -> Self {
        self.common.padding = padding;
        self
    }

    pub fn frame(mut self, width: Option<f32>, height: Option<f32>) -> Self {
        self.common.frame = Frame {
            width: width.map_or(Width::Intrinsic, Width::Fixed),
            height,
            ..self.common.frame
        };
        self
    }

    pub fn opacity(mut self, opacity: f32) -> Self {
        self.common.opacity = opacity.clamp(0.0, 1.0);
        self
    }

    pub fn text(content: &str, style: TextStyle) -> Self {
        Self::text_with(content, style, None, None)
    }

    pub fn text_with(
        content: &str,
        style: TextStyle,
        color: Option<Color>,
        transition: Option<ContentTransition>,
    ) -> Self {
        Self::new(ViewKind::Text(Text {
            content: content.into(),
            spans: Arc::default(),
            truncate: Truncate::Tail,
            scroll: None,
            style,
            color,
            fill_color: None,
            reveal: TextReveal::Sweep,
            lines: 1,
            transition,
        }))
    }

    pub fn symbol(name: &str) -> Self {
        Self::symbol_with(name, None, None)
    }

    pub fn symbol_with(name: &str, size: Option<f32>, color: Option<Color>) -> Self {
        Self::new(ViewKind::Symbol(Symbol {
            id: SymbolId::parse(name).expect("宿主只使用已注册的符号或单个字形"),
            size,
            color,
            badge: None,
        }))
    }

    pub fn image(source: Arc<DecodedImage>, size: Option<Size>, corner: Option<f32>) -> Self {
        Self::new(ViewKind::Image(Image {
            source,
            size,
            corner,
            fit: ImageFit::Stretch,
        }))
    }

    pub fn progress(value: f32, color: Option<Color>) -> Self {
        Self::new(ViewKind::Progress(Progress {
            value,
            binding: None,
            color,
        }))
    }

    pub fn slider(value: f32, color: Option<Color>) -> Self {
        Self::new(ViewKind::Slider {
            progress: Progress {
                value,
                binding: None,
                color,
            },
            generation: 0,
        })
    }

    pub fn pager(pages: Vec<View>) -> Self {
        Self::new(ViewKind::Pager {
            pages,
            grid: None,
            initial_page: 0,
            open_from: Default::default(),
            notify: false,
            generation: 0,
        })
    }

    pub fn toggle(value: bool, color: Option<Color>) -> Self {
        Self::new(ViewKind::Toggle {
            value,
            color,
            generation: 0,
        })
    }

    /// Rust 使用从 0 开始的页下标，Lua 构造入口负责转换。
    pub fn page_indicator(index: u8, count: u8) -> Self {
        Self::new(ViewKind::PageIndicator { index, count })
    }

    pub fn ring(value: f32, color: Option<Color>) -> Self {
        Self::new(ViewKind::Ring(RingView {
            ring: Ring {
                value,
                binding: None,
                color,
                width: None,
                start_angle: 0.,
                clockwise: true,
                round: false,
                segments: 1,
                gauge: false,
            },
            center: None,
        }))
    }

    pub fn spinner(size: Option<f32>, color: Option<Color>) -> Self {
        Self::new(ViewKind::Spinner { size, color })
    }

    pub fn canvas(width: f32, height: f32, ops: impl Into<Arc<[CanvasOp]>>) -> Self {
        Self::new(ViewKind::Canvas(Canvas {
            width,
            height,
            ops: ops.into(),
            scroll: None,
            instant: false,
            hover: false,
            generation: 0,
        }))
    }

    pub fn button(child: View) -> Self {
        Self::new(ViewKind::Button {
            child: Box::new(child),
            options: Button::default(),
            generation: 0,
        })
    }

    pub fn accent_button(child: View, accent: Color) -> Self {
        Self::new(ViewKind::Button {
            child: Box::new(child),
            options: Button {
                accent: Some(accent),
                ..Button::default()
            },
            generation: 0,
        })
    }

    pub fn spacer(min: f32) -> Self {
        Self::new(ViewKind::Spacer { min })
    }

    pub fn hstack(spacing: f32, children: Vec<View>) -> Self {
        Self::new(ViewKind::HStack(Stack {
            spacing,
            align: Align::Center,
            children,
        }))
    }

    pub fn vstack(spacing: f32, children: Vec<View>) -> Self {
        Self::new(ViewKind::VStack(Stack {
            spacing,
            align: Align::Center,
            children,
        }))
    }

    pub fn zstack(align: Align, children: Vec<View>) -> Self {
        Self::new(ViewKind::ZStack(Stack {
            spacing: 0.0,
            align,
            children,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_parse_rrggbbaa_and_numeric_roles_use_tabular_figures() {
        assert_eq!(
            Color::TEXT_SECONDARY,
            Color {
                r: 0xEB,
                g: 0xEB,
                b: 0xF5,
                a: 0xB8,
                role: Role::Raw,
                usage: Usage::Auto,
                surface: SurfaceId::Root,
            }
        );
        let tabular: Vec<_> = [
            TextStyle::Label,
            TextStyle::Metric,
            TextStyle::Title,
            TextStyle::Subtitle,
            TextStyle::Kpi,
            TextStyle::Caption,
        ]
        .into_iter()
        .filter(|style| style.metrics().tabular)
        .collect();
        assert_eq!(
            tabular,
            [TextStyle::Metric, TextStyle::Kpi, TextStyle::Caption]
        );
        let kpi = TextStyle::Kpi.metrics();
        assert_eq!((kpi.size, kpi.weight, kpi.line_height), (24.0, 600, 28.0));
    }

    #[test]
    fn accent_button_tints_keep_dark_rgb_in_all_states() {
        assert!(Color::ACCENT_DEFAULT.contrast_on_black() >= 5.5);
        let dark_blue = Color::rgb(0x102870);
        assert!(dark_blue.contrast_on_black() < 4.5);
        let clear = dark_blue.with_alpha(0.);
        assert_eq!(clear.accent_button_tints(), (clear, clear, clear));
        assert_eq!(
            dark_blue.accent_button_tints(),
            (
                Color::rgba(0x1028_7033),
                Color::rgba(0x1028_7047),
                Color::rgba(0x1028_705C),
            )
        );
    }

    #[test]
    fn symbol_lookup_handles_semantic_names_and_direct_codepoints() {
        assert_eq!(SymbolId::parse("Timer").unwrap().glyph(), '\u{E916}');
        assert_eq!(SymbolId::parse("\u{E768}").unwrap().glyph(), '\u{E768}');
    }
}
