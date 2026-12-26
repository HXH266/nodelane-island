//! Slot-constrained View layout. All rectangles are local to the Blob's top-left.
mod ink;

use crate::{
    activity::{ActivityViews, ExpandedSize, Extent, Presentation, TransientRoot},
    geometry::{Contour, MIN_COMPACT, Point},
    theme::{
        CapsuleMetrics, ExpandedMetrics, LayoutMetrics, Theme,
        palette::{Role, SurfaceId, Usage},
    },
    view::*,
};
use ink::Ink;
use std::{collections::HashSet, ops::Range, sync::Arc};

/// Measures text with the target style and line limit. The renderer uses the same metrics,
/// wrapping and ellipsis inside the resulting layout box.
pub trait TextMeasurer {
    fn measure(&self, text: &str, style: TextStyle, max_width: f32, lines: u8) -> Size;

    fn set_theme(&self, _theme: Option<&Arc<crate::theme::Theme>>) {}

    fn theme(&self) -> Option<Arc<crate::theme::Theme>> {
        None
    }

    /// 变宽字体保留首尾时，省略后实际占宽可能不同于尾部截断。
    fn measure_text(&self, text: &Text, max_width: f32, lines: u8) -> Size {
        self.measure(&text.content, text.style, max_width, lines)
    }

    /// 只返回有进度的片段，按原文顺序排列。没有精确排版时返回 None，按整段可见处理。
    fn span_bounds(&self, _text: &Text, _width: f32) -> Option<Arc<[SpanRun]>> {
        None
    }

    /// 每行的 UTF-8 起点。平台可先按显式换行建立索引，显示前再按字形补齐软换行。
    fn scroll_lines(&self, content: &Arc<str>, style: &ScrollStyle, width: f32) -> Arc<[usize]> {
        if !style.multiline {
            return Arc::from([0]);
        }
        let columns = ((width / style.size) as usize).max(1);
        let mut lines = vec![0];
        let mut column = 0;
        let mut chars = content.char_indices().peekable();
        while let Some((i, ch)) = chars.next() {
            if NEWLINES.contains(&ch) {
                if ch == '\r' {
                    chars.next_if(|&(_, c)| c == '\n');
                }
                lines.push(chars.peek().map_or(content.len(), |&(next, _)| next));
                column = 0;
            } else {
                if column == columns {
                    lines.push(i);
                    column = 0;
                }
                column += 1;
            }
        }
        lines.into()
    }

    /// 精排指定行，返回变化后的行表和原区间是否还有待测的部分。
    fn refine_scroll(
        &self,
        _run: &ScrollRun,
        _range: Range<usize>,
    ) -> (Option<Arc<[usize]>>, bool) {
        (None, false)
    }

    /// 仅在换页、重排或输入时准备可见行及弹簧行程，逐帧绘制只读。
    fn prepare_scroll(&self, _run: &ScrollRun, _range: Range<usize>) {}

    /// Leading edge and advance for each character of one untrimmed line. A shaping
    /// backend can obtain these from the same text layout it uses to paint the run.
    /// The fallback measures prefixes so tracking and kerning contribute to advances.
    fn measure_cells(
        &self,
        text: &str,
        style: TextStyle,
        max_width: f32,
    ) -> Option<Vec<(f32, f32)>> {
        if text.contains(['\r', '\n']) || self.measure(text, style, f32::MAX, 1).width > max_width {
            return None;
        }
        let mut x = 0.;
        Some(
            text.char_indices()
                .map(|(i, ch)| {
                    let end = self
                        .measure(&text[..i + ch.len_utf8()], style, f32::MAX, 1)
                        .width;
                    let cell = (x, end - x);
                    x = end;
                    cell
                })
                .collect(),
        )
    }
}

/// Deterministic measurement seam for headless hosts and tests. One cell is one em.
pub struct Monospace;
impl TextMeasurer for Monospace {
    fn measure(&self, text: &str, style: TextStyle, max_width: f32, lines: u8) -> Size {
        let metrics = style.metrics();
        let columns = ((max_width / metrics.size).floor() as usize).max(1);
        let mut rows = 0;
        let mut widest = 0;
        for line in text.split('\n') {
            let len = line.chars().count();
            widest = widest.max(len.min(columns));
            rows += len.max(1).div_ceil(columns);
        }
        Size::new(
            (widest as f32 * metrics.size).min(max_width),
            rows.min(usize::from(lines.max(1))) as f32 * metrics.line_height,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot {
    CompactLeading,
    CompactTrailing,
    CompactVertical,
    Minimal,
    Overflow,
    Leading,
    Center,
    Trailing,
    Bottom,
    Root,
    /// 展开体全幅背景。
    Background,
    /// 胶囊主体背景，铺满 Activity 所在胶囊。
    CapsuleBackground,
}

impl Slot {
    pub fn is_background(self) -> bool {
        matches!(self, Self::Background | Self::CapsuleBackground)
    }

    /// 未声明 size 时的图像设计尺寸；插件线程据此换算静态滤镜的 DIP，不追随动画重采样。
    pub fn image_size(self, tier: ExpandedSize) -> Size {
        match self {
            Self::Background => {
                let (w, h, _) = tier.dimensions(f32::MAX);
                Size::new(w, h)
            }
            // 静态滤镜沿用横排胶囊的设计尺寸，绘制时再按实时轮廓缩放。
            Self::CapsuleBackground => Size::new(480., MIN_COMPACT.height),
            Self::Minimal => square(22.),
            Self::Leading | Self::Center | Self::Trailing | Self::Bottom | Self::Root => {
                square(tier_metrics(tier).row)
            }
            _ => square(20.),
        }
    }

    pub fn presentation(self) -> Presentation {
        match self {
            Slot::CompactLeading
            | Slot::CompactTrailing
            | Slot::CompactVertical
            | Slot::Overflow
            | Slot::CapsuleBackground => Presentation::Compact,
            Slot::Minimal => Presentation::Minimal,
            Slot::Leading
            | Slot::Center
            | Slot::Trailing
            | Slot::Bottom
            | Slot::Root
            | Slot::Background => Presentation::Expanded,
        }
    }
}

/// 快照中的原始路径，未指定 Key 的交互控件据此解析回调。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ViewPath {
    pub slot: Slot,
    pub children: Arc<[usize]>,
    pub generation: u64,
}

impl ViewPath {
    /// 同代同布局内可按 Key 重排；横竖 Compact 共享呈现与迁移动效，不共享控件回调。
    pub fn same_scope(&self, other: &Self) -> bool {
        self.generation == other.generation
            && self.slot.presentation() == other.slot.presentation()
            && (self.slot == Slot::CompactVertical) == (other.slot == Slot::CompactVertical)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Identity {
    Key(Key),
    /// 全幅背景在各次更新间续接，但不能迁走锚点的同名元素。
    Background(Key),
    /// 胶囊主体背景与全幅背景分开续接，同一份 View 可同时用于两者。
    CapsuleBackground(Key),
    /// 未指定 Key 的后代按相对路径随最近的带 Key 容器迁移。
    Child(Key, Arc<[usize]>),
    /// 分段选择按组和选项的 Key 路由，不能与作者的普通按钮 Key 碰撞。
    Choice(Key, Key),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum NodeId {
    Stable(Identity),
    Path(ViewPath),
}

/// 单个片段换行或方向变化时拆成多个区间，扫过方向由各自的排版决定。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpanRun {
    pub span: usize,
    pub left: f32,
    pub width: f32,
    pub rtl: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    pub text: Text,
    /// 布局、字号过渡和数字滚动使用同一份主题度量。
    pub metrics: TextMetrics,
    /// 可参与合体避让的单行实测宽度；滚动时为未省略的全文宽度（DIP）。其余为零。
    pub natural_width: f32,
    /// 省略排版和滚动整行中可见的字形区间；空数组表示没有可采样的墨迹。
    pub(crate) spans: Option<Arc<[SpanRun]>>,
    pub(crate) full_spans: Option<Arc<[SpanRun]>>,
    pub(crate) has_plain_text: bool,
    /// Per-character leading edge and advance for a single-line numeric run, in DIP.
    pub cells: Arc<[(f32, f32)]>,
    /// 单行普通文字的非空白区间，相对排版左沿。无精确字格时按整段检查首显。
    pub(crate) words: Option<Arc<[Range<f32>]>>,
}

fn word_bounds(text: &str, cells: &[(f32, f32)]) -> Arc<[Range<f32>]> {
    // 在布局时合并连续字格，逐帧只需按段与多边形求交。
    let mut words = Vec::<Range<f32>>::new();
    let mut gap = true;
    for (ch, &(x, width)) in text.chars().zip(cells) {
        if ch.is_whitespace() {
            gap = true;
        } else if !gap && let Some(word) = words.last_mut() {
            word.end = x + width;
        } else {
            words.push(x..x + width);
            gap = false;
        }
    }
    words.into()
}

/// 正文右侧为滚动条和文字间距预留的 DIP。
pub const SCROLL_GUTTER: f32 = 8.;
const SLIDER_HIT_HEIGHT: f32 = 20.;

#[derive(Clone, Debug, PartialEq)]
pub struct ScrollRun {
    pub content: Arc<str>,
    /// 空正文展示占位文字，进入编辑时仍取原值。
    pub editor: Option<(Arc<str>, Arc<EditorOptions>)>,
    pub style: ScrollStyle,
    pub color: Option<Color>,
    pub lines: Arc<[usize]>,
}

impl ScrollRun {
    pub fn max_scroll(&self, height: f32) -> f32 {
        // 单行使用原生水平滚动，字号超过视口也不产生纵向滚动条。
        if self.style.multiline {
            (self.lines.len() as f32 * self.style.line_height() - height).max(0.)
        } else {
            0.
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Toggle {
    pub value: bool,
    pub color: Option<Color>,
    pub interactive: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub label: Arc<str>,
    pub selected: bool,
    pub disabled: bool,
}

#[derive(Clone, Debug)]
pub enum Paint {
    Text(TextRun),
    ScrollText(ScrollRun),
    /// 栈的局部底面，沿用栈本身的身份，不生成交互控件。
    Surface(Color),
    Image(Arc<DecodedImage>, ImageFit),
    Template(Arc<DecodedImage>, ImageFit, Color),
    Symbol(Symbol),
    Progress(Progress),
    ProgressBar(ProgressBar),
    Slider(Progress),
    /// None 随宿主翻页进度采样；独立指示器由插件给定目标页。
    PageIndicator {
        index: Option<u8>,
        count: u8,
    },
    Toggle(Toggle),
    Segmented(Progress, usize),
    Choice(Choice),
    Ring(Ring),
    Spinner(Option<Color>),
    Series(Series),
    Canvas(Canvas),
    Button(Button),
}

impl PartialEq for Paint {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            // 预缩放尺寸只区分 GPU 纹理；同源同模式换清晰度时续接几何弹簧，不淡换或扫描像素。
            (Self::Image(a, fit), Self::Image(b, other_fit)) => {
                fit == other_fit && a.source_hash == b.source_hash
            }
            (Self::Template(a, fit, c), Self::Template(b, other_fit, d)) => {
                c == d && fit == other_fit && a.source_hash == b.source_hash
            }
            (Self::Surface(a), Self::Surface(b)) => a == b,
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::ScrollText(a), Self::ScrollText(b)) => a == b,
            (Self::Symbol(a), Self::Symbol(b)) => a == b,
            (Self::ProgressBar(a), Self::ProgressBar(b)) => a == b,
            (Self::Progress(a), Self::Progress(b)) | (Self::Slider(a), Self::Slider(b)) => a == b,
            (Self::Ring(a), Self::Ring(b)) => a == b,
            (Self::Toggle(a), Self::Toggle(b)) => a == b,
            (Self::Segmented(a, n), Self::Segmented(b, m)) => a == b && n == m,
            (Self::Choice(a), Self::Choice(b)) => a == b,
            (Self::Series(a), Self::Series(b)) => a == b,
            (Self::Canvas(a), Self::Canvas(b)) => a == b,
            (Self::Button(a), Self::Button(b)) => a == b,
            (Self::Spinner(a), Self::Spinner(b)) => a == b,
            (
                Self::PageIndicator { index: a, count: n },
                Self::PageIndicator { index: b, count: m },
            ) => a == b && n == m,
            _ => false,
        }
    }
}

impl Paint {
    fn button(&self) -> bool {
        matches!(self, Self::Button(b) if b.enabled())
            || matches!(self, Self::Choice(o) if !o.disabled)
    }

    pub(crate) fn editor(&self) -> Option<&EditorOptions> {
        match self {
            Self::ScrollText(run) => run.editor.as_ref().map(|(_, options)| options.as_ref()),
            _ => None,
        }
    }

    pub(crate) fn interactive(&self) -> bool {
        self.button()
            || matches!(self, Self::Slider(_))
            || self.toggle_request().is_some()
            || self.editor().is_some()
    }

    pub(crate) fn blocks_input(&self) -> bool {
        matches!(self, Self::Button(b) if !b.enabled())
            || matches!(self, Self::Choice(o) if o.disabled)
    }

    pub(crate) fn control_contains(&self, rect: Rect, radius: f32, p: Point) -> bool {
        let (rect, radius) = self.control_bounds(rect, radius);
        // 显式整框以矩形边界为准，按中心和半尺寸重算距离会因舍入漏掉边界点。
        rect.contains(p.x, p.y)
            && (matches!(self, Self::Slider(_))
                || matches!(self, Self::Button(b) if b.bounds)
                || Contour::new(rect, radius, 2.).sdf(p) <= 0.)
    }

    // 取本次命中的快照值，不能用弹簧的中间位置或事件送达时的状态推断方向。
    pub(crate) fn toggle_request(&self) -> Option<bool> {
        match self {
            Self::Toggle(t) if t.interactive => Some(!t.value),
            _ => None,
        }
    }

    // 滑块命中高度至少为 20 DIP，不撑开原有进度行。
    pub(crate) fn control_bounds(&self, rect: Rect, radius: f32) -> (Rect, f32) {
        if matches!(self, Self::Slider(_)) {
            let height = rect.height.max(SLIDER_HIT_HEIGHT);
            (
                Rect::new(rect.x, rect.center().1 - height * 0.5, rect.width, height),
                height * 0.5,
            )
        } else {
            (rect, radius)
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Primitive {
    pub id: NodeId,
    pub path: ViewPath,
    pub rect: Rect,
    pub radius: f32,
    pub opacity: f32,
    /// 所在栈的强调色和底面，默认沿用发布快照。
    pub accent: Color,
    pub paint: Paint,
    pub parent_button: Option<NodeId>,
    pub page: Option<u8>,
}

impl Primitive {
    pub(crate) fn same_ink(&self, other: &Self) -> bool {
        self.id == other.id
            && self.path.slot == other.path.slot
            && self.path.children == other.path.children
            && self.rect == other.rect
            && self.radius == other.radius
            && self.opacity == other.opacity
            && self.accent == other.accent
            && self.parent_button == other.parent_button
            && self.page == other.page
            && match (&self.paint, &other.paint) {
                (Paint::Canvas(a), Paint::Canvas(b)) => a.same_ink(b),
                (a, b) => a == b,
            }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PagerLayout {
    pub node: NodeId,
    pub path: ViewPath,
    pub items: Vec<NodeId>,
    pub grid: Option<GridLayout>,
    pub viewport: Rect,
}

impl PagerLayout {
    pub(crate) fn grid_shape(&self) -> Option<(usize, usize)> {
        self.grid.map(|g| (g.columns, g.capacity))
    }

    // 手排时一项就是一页。重排只改变分组，子项的身份和回调路径仍来自原树。
    pub fn pages(&self) -> std::slice::Chunks<'_, NodeId> {
        self.items.chunks(self.grid.map_or(1, |g| g.capacity))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GridLayout {
    columns: usize,
    capacity: usize,
    cell: Size,
    spacing: f32,
    marks: bool,
}

impl GridLayout {
    fn new(view: &View, offered: Size, gutter: f32) -> Option<Self> {
        let ViewKind::Pager {
            pages,
            grid: Some(g),
            ..
        } = &view.kind
        else {
            return None;
        };
        let mut size = view.common.content_limit(offered);
        let count = pages.len();
        if !(1..=MAX_GRID_ITEMS).contains(&count)
            || !g.min_w.is_finite()
            || !g.min_h.is_finite()
            || !g.spacing.is_finite()
            || g.min_w <= 0.
            || g.min_h <= 0.
            || g.spacing < 0.
            || size.width <= 0.
            || size.height <= 0.
        {
            return None;
        }
        // 两轴都至少排一项，放不下最小尺寸时压到内框。极小下限被舍入时，间距不能吃掉整格。
        let gap = g.spacing;
        let fit = |span: f32, min: f32| {
            let n = (((span + gap) / (min + gap)) as usize).clamp(1, count);
            n - usize::from(gap * (n - 1) as f32 >= span)
        };
        let mut columns = fit(size.width, g.min_w);
        let rows = fit(size.height, g.min_h);
        // 先按单页试排。只有多页才补足右边距并重算一次列数；页码会挤空正文时省去页码。
        let mut marks = rows * columns < count;
        if marks && gutter > 0. {
            let narrower = Size::new(offered.width - gutter, offered.height);
            let inner = view.common.content_limit(narrower);
            marks = inner.width > 0.;
            if marks {
                size = inner;
                columns = fit(size.width, g.min_w);
            }
        }
        let rows = rows.min(count.div_ceil(columns));
        let length = |span, n: usize| (span - gap * (n - 1) as f32) / n as f32;
        Some(Self {
            columns,
            capacity: columns * rows,
            cell: Size::new(length(size.width, columns), length(size.height, rows)),
            spacing: gap,
            marks,
        })
    }

    fn rect(self, viewport: Rect, index: usize) -> Rect {
        let i = index % self.capacity;
        Rect::new(
            viewport.x + (i % self.columns) as f32 * (self.cell.width + self.spacing),
            viewport.y + (i / self.columns) as f32 * (self.cell.height + self.spacing),
            self.cell.width,
            self.cell.height,
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub size: Size,
    pub radius: f32,
    pub primitives: Vec<Primitive>,
    pub(crate) pager: Option<Arc<PagerLayout>>,
    // 只记录实际排入 Slot 的 Key，避免在锚点上省略被裁掉的目标。
    keys: HashSet<Key>,
}
impl Layout {
    fn capsule_background(&mut self, view: Option<&View>, context: Context<'_>) {
        let Some(view) = view.filter(|v| v.is_background()) else {
            return;
        };
        // 背景独立测量，避免正文迁移时把同名 Key 的背景也从锚点移除。
        let mut m = Measure::new(context, None, None);
        let Size { width, height } = self.size;
        if let Some(layer) = m.root(Some(view), Slot::CapsuleBackground, width) {
            m.draw(&layer, Rect::new(0., 0., width, height), 1., m.ink, self);
        }
    }

    pub fn has_elements(&self) -> bool {
        self.primitives.iter().any(|p| !p.path.slot.is_background())
    }
    pub fn buttons(&self) -> impl Iterator<Item = &Primitive> {
        self.primitives.iter().filter(|p| p.paint.button())
    }
}

/// 命中、焦点和共用强调底使用同一内框；位置按首末两个选项间的行程归一化。
pub fn segmented_cell(rect: Rect, count: usize, position: f32, scale: f32) -> Rect {
    let inner = rect.outset(-(3. * scale).min(rect.width.min(rect.height) * 0.5));
    let width = inner.width / count as f32;
    Rect::new(
        inner.x + (inner.width - width) * position,
        inner.y,
        width,
        inner.height,
    )
}

/// §1.2. The result is limited to half the actual View size when emitted.
pub fn concentric_radius(outer: f32, inset: f32) -> f32 {
    (outer - inset).max(6.0)
}

#[derive(Clone, Copy)]
enum Axis {
    Horizontal,
    Vertical,
    Overlay,
}
impl Axis {
    fn main(self, s: Size) -> f32 {
        if matches!(self, Self::Vertical) {
            s.height
        } else {
            s.width
        }
    }
    fn cross(self, s: Size) -> f32 {
        if matches!(self, Self::Vertical) {
            s.width
        } else {
            s.height
        }
    }
    fn size(self, main: f32, cross: f32) -> Size {
        if matches!(self, Self::Vertical) {
            Size::new(cross, main)
        } else {
            Size::new(main, cross)
        }
    }
}

struct Node<'a> {
    view: &'a View,
    id: NodeId,
    path: ViewPath,
    children: Vec<Node<'a>>,
    measured_width: f32,
    size: Size,
    min: Size,
    max: Size,
}

/// Main-axis allocation shared by width-constrained text measurement and placement.
struct StackSpace {
    axis: Axis,
    gap: f32,
    split: Split,
}
enum Split {
    Grow(f32),
    Scale(f32),
    Minimum(f32),
    Priority { level: f32, keep: f32 },
}
impl StackSpace {
    fn new(children: &[Node<'_>], axis: Axis, length: f32, spacing: f32) -> Self {
        let gaps = children.len().saturating_sub(1) as f32;
        let minimum = children.iter().map(|c| c.minimum(axis)).sum::<f32>();
        // 先让间距给下限腾出空间。连下限也放不下时只能按比例收窄，不能越出 Slot。
        let gap_limit = (length - minimum).max(0.) / gaps.max(1.);
        let gap = spacing.max(0.).min(gap_limit);
        // 间距耗尽余量时直接取下限，避免反算舍入给零宽控件留下可命中的残量。
        let room = if gaps > 0. && gap == gap_limit {
            minimum.min(length)
        } else {
            (length - gap * gaps).max(0.)
        };
        let ideal = children.iter().map(|c| axis.main(c.size)).sum::<f32>();
        let split = if minimum >= room && minimum > 0. {
            Split::Minimum(room / minimum)
        } else if ideal <= room {
            Split::Grow(Self::extra(children, axis, room - ideal))
        } else if minimum == 0. && children.iter().all(|c| c.view.common.layout_priority == 0.) {
            // 无布局提示时保留原有乘除顺序，避免分数 DIP 的舍入差异。
            Split::Scale(room / ideal)
        } else {
            Self::compress(children, axis, room - minimum)
        };
        Self { axis, gap, split }
    }

    fn extra(children: &[Node<'_>], axis: Axis, mut room: f32) -> f32 {
        let mut count = children.iter().filter(|c| c.flex(axis)).count();
        if count == 0 {
            return 0.;
        }
        // 到顶的弹性项退出均分，余量再分给其余项。无上限的常规栈不分配临时空间。
        let mut caps: Vec<_> = children
            .iter()
            .filter(|c| c.flex(axis))
            .map(|c| axis.main(c.max) - axis.main(c.size))
            .filter(|&cap| cap < room)
            .collect();
        caps.sort_unstable_by(f32::total_cmp);
        for cap in caps {
            if count == 1 || cap >= room / count as f32 {
                break;
            }
            room -= cap;
            count -= 1;
        }
        room / count as f32
    }

    fn compress(children: &[Node<'_>], axis: Axis, mut room: f32) -> Split {
        // 只对下限以上的部分按优先级从高到低分配；同级按可压缩量等比保留。
        let mut levels: Vec<_> = children
            .iter()
            .map(|c| {
                (
                    c.view.common.layout_priority,
                    axis.main(c.size) - c.minimum(axis),
                )
            })
            .collect();
        levels.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        for group in levels.chunk_by(|a, b| a.0 == b.0) {
            let wanted = group.iter().map(|&(_, n)| n).sum::<f32>();
            if wanted > room {
                return Split::Priority {
                    level: group[0].0,
                    keep: room / wanted,
                };
            }
            room -= wanted;
        }
        Split::Scale(1.)
    }

    fn length(&self, c: &Node<'_>) -> f32 {
        let ideal = self.axis.main(c.size);
        match self.split {
            Split::Grow(extra) => (ideal + extra).min(self.axis.main(c.max)),
            Split::Scale(scale) => ideal * scale,
            Split::Minimum(scale) => c.minimum(self.axis) * scale,
            Split::Priority { level, keep } => {
                let min = c.minimum(self.axis);
                let priority = c.view.common.layout_priority;
                if priority > level {
                    ideal
                } else if priority < level {
                    min
                } else {
                    min + (ideal - min) * keep
                }
            }
        }
    }
}

impl Node<'_> {
    fn first_label(&self) -> Option<Arc<str>> {
        if self.view.common.opacity <= 0. {
            return None;
        }
        match &self.view.kind {
            ViewKind::Text(t) if !t.content.trim().is_empty() && !t.content.contains('\0') => {
                Some(t.content.clone())
            }
            _ => self.children.iter().find_map(Node::first_label),
        }
    }

    fn flex(&self, axis: Axis) -> bool {
        axis.main(self.max) > axis.main(self.size)
    }

    fn minimum(&self, axis: Axis) -> f32 {
        if self.view.common.shrink {
            axis.main(self.min)
        } else {
            axis.main(self.size)
        }
    }

    fn limits(&mut self, axis: Axis, flex: bool) {
        let frame = self.view.common.frame;
        let ideal = axis.main(self.size);
        let mut min = axis.main(frame.min);
        let mut max = if flex { axis.main(frame.max) } else { ideal };
        let intrinsic = match axis {
            Axis::Vertical => frame.height.is_none(),
            _ => !matches!(frame.width, Width::Fixed(_) | Width::Fill),
        };
        // 按内容定尺寸的嵌套栈要把子项的边界传给外层，避免挤破内层下限或空占弹性余量。
        if intrinsic
            && let ViewKind::HStack(s) | ViewKind::VStack(s) | ViewKind::ZStack(s) = &self.view.kind
        {
            let along = matches!(
                (&self.view.kind, axis),
                (ViewKind::HStack(_), Axis::Horizontal) | (ViewKind::VStack(_), Axis::Vertical)
            );
            let p = self.view.common.padding;
            let inset = match axis {
                Axis::Vertical => p.top.max(0.) + p.bottom.max(0.),
                _ => p.left.max(0.) + p.right.max(0.),
            };
            let (mut low, mut high) = (0f32, 0f32);
            if along {
                // 间距可收紧至零，只计入上限。
                high = s.spacing.max(0.) * self.children.len().saturating_sub(1) as f32;
                for c in &self.children {
                    low += c.minimum(axis);
                    high += axis.main(c.max);
                }
            } else {
                for c in &self.children {
                    low = low.max(axis.main(c.min));
                    high = high.max(axis.main(c.max));
                }
            }
            if low > 0. {
                min = min.max(low + inset).min(ideal);
            }
            max = max.min(high + inset).max(ideal);
        }
        match axis {
            Axis::Vertical => (self.min.height, self.max.height) = (min, max),
            _ => (self.min.width, self.max.width) = (min, max),
        }
    }

    /// Width is now known after distributing flexible space. Remeasure wrapped text
    /// bottom-up before the parent aligns the final block vertically.
    fn fit_width(&mut self, offered: f32, m: &Measure<'_>) {
        let p = self.view.common.padding;
        let outer = offered.min(self.max.width);
        let width = (outer - p.left.max(0.) - p.right.max(0.)).max(0.);
        let h = match &self.view.kind {
            ViewKind::Text(t) if m.lines(t) > 1 => m.text.measure_text(t, width, m.lines(t)).height,
            ViewKind::HStack(s) => {
                let space = StackSpace::new(&self.children, Axis::Horizontal, width, s.spacing);
                let compressed = matches!(space.split, Split::Minimum(_) | Split::Priority { .. });
                for c in &mut self.children {
                    let cell = space.length(c);
                    // 被下限或优先级压尽的子树不再换行或占高；原有零宽占位仍可撑高。
                    if compressed && cell == 0. {
                        c.size.height = 0.;
                        c.min.height = 0.;
                        c.max.height = 0.;
                    } else {
                        c.fit_width(cell, m);
                    }
                }
                self.children
                    .iter()
                    .map(|c| c.size.height)
                    .fold(0., f32::max)
            }
            ViewKind::VStack(s) => {
                for c in &mut self.children {
                    c.fit_width(width, m);
                }
                self.children.iter().map(|c| c.size.height).sum::<f32>()
                    + self.children.len().saturating_sub(1) as f32 * s.spacing.max(0.)
            }
            ViewKind::ZStack(_) | ViewKind::Pager { .. } => {
                for c in &mut self.children {
                    c.fit_width(width, m);
                }
                self.children
                    .iter()
                    .map(|c| c.size.height)
                    .fold(0., f32::max)
            }
            ViewKind::Ring(r) => {
                if let Some(child) = self.children.first_mut() {
                    let side = width.min(self.size.height - p.top.max(0.) - p.bottom.max(0.));
                    child.fit_width((side - 2. * m.ring(r.ring).stroke(side)).max(0.), m);
                }
                return;
            }
            ViewKind::Button { .. } => {
                let c = &mut self.children[0];
                c.fit_width(width, m);
                c.size
                    .height
                    .max(self.size.height - p.top.max(0.) - p.bottom.max(0.))
            }
            _ => return,
        };
        let flex = self.flex(Axis::Vertical);
        let frame = self.view.common.frame;
        self.size.height =
            frame.bounded_height(frame.height.unwrap_or(h + p.top.max(0.) + p.bottom.max(0.)));
        self.limits(Axis::Vertical, flex);
    }
}

/// 布局时就确定发布快照的强调色，片段、模板图和画布共用同一条继承链。
#[derive(Clone, Copy)]
pub(crate) struct Context<'a> {
    pub text: &'a dyn TextMeasurer,
    pub theme: Option<&'a Arc<Theme>>,
    pub accent: Color,
}

impl<'a> Context<'a> {
    fn standalone(text: &'a dyn TextMeasurer) -> Self {
        Self {
            text,
            theme: None,
            accent: Color::semantic(Role::Accent),
        }
    }
}

struct Measure<'a> {
    text: &'a dyn TextMeasurer,
    theme: Option<Arc<Theme>>,
    ink: Ink<'a>,
    previous_scroll: Option<&'a Primitive>,
    // 仅在分栏展开体测量 bottom 根时设置，测字、绘制与分页共用终态格宽。
    grid: Option<GridLayout>,
    tier: Option<ExpandedSize>,
    in_button: bool,
    seen: HashSet<Key>,
    omit: Option<&'a HashSet<Key>>,
}
impl<'a> Measure<'a> {
    fn new(context: Context<'a>, tier: Option<ExpandedSize>, expanded: Option<&'a Layout>) -> Self {
        Self {
            text: context.text,
            theme: context.theme.cloned().or_else(|| context.text.theme()),
            ink: Ink::new(context.accent),
            previous_scroll: None,
            grid: None,
            tier,
            in_button: false,
            seen: HashSet::new(),
            omit: expanded.map(|l| &l.keys),
        }
    }
    fn controls(&self) -> &crate::theme::controls::Controls {
        crate::theme::controls::Controls::get(self.theme.as_deref())
    }

    // 中心子树的换行、最终内径与绘制共用同一环宽。
    fn ring(&self, mut ring: Ring) -> Ring {
        let style = self.controls().dial(ring.gauge);
        ring.width = style.stroke_width.or(ring.width);
        ring.round = style.round.unwrap_or(ring.round);
        ring
    }

    fn toggle_size(&self, slot: Slot) -> Size {
        let size = match slot.presentation() {
            Presentation::Expanded => Size::new(44., 26.),
            Presentation::Compact => Size::new(34., 20.),
            Presentation::Minimal => Size::new(22., 13.),
        };
        let style = &self.controls().toggle;
        let width = style.width.unwrap_or(size.width * self.control_scale());
        let height = style.height.unwrap_or(size.height * self.control_scale());
        Size::new(width, height)
    }

    fn control_scale(&self) -> f32 {
        self.theme
            .as_ref()
            .and_then(|t| t.control_scale)
            .unwrap_or(1.)
    }

    fn button_height(&self, slot: Slot) -> f32 {
        let height = if slot == Slot::Bottom { 38. } else { 36. };
        self.theme
            .as_ref()
            .and_then(|t| t.button_height)
            .unwrap_or(height * self.control_scale())
    }

    fn button_radius(&self, rect: Rect, custom: Option<f32>) -> f32 {
        let radius = rect.capsule_radius();
        custom
            .or_else(|| self.theme.as_ref().and_then(|t| t.button_radius))
            .map_or(radius, |r| r.min(radius))
    }

    fn root<'v>(&mut self, view: Option<&'v View>, slot: Slot, width: f32) -> Option<Node<'v>> {
        self.node(view?, slot, &mut Vec::new(), None, Axis::Horizontal, width)
    }

    // 迁走的子树不参与测量，但其 Key 仍占原树序，避免重复按钮误接隐藏按钮的回调。
    fn reserve_descendants(&mut self, view: &View) {
        for child in view.children() {
            self.seen.extend(child.common.key.iter().cloned());
            self.reserve_descendants(child);
        }
    }

    fn node<'v>(
        &mut self,
        view: &'v View,
        slot: Slot,
        path: &mut Vec<usize>,
        parent_key: Option<(&Key, usize)>,
        parent_axis: Axis,
        width: f32,
    ) -> Option<Node<'v>> {
        // 与按钮路由一致：同一 Presentation 内只有树序首个 Key 有稳定身份。
        let stable = match &view.common.key {
            Some(key) if self.seen.insert(key.clone()) => {
                if self.omit.is_some_and(|keys| keys.contains(key)) {
                    self.reserve_descendants(view);
                    return None;
                }
                Some(match slot {
                    Slot::Background => Identity::Background(key.clone()),
                    Slot::CapsuleBackground => Identity::CapsuleBackground(key.clone()),
                    _ => Identity::Key(key.clone()),
                })
            }
            Some(_) => None,
            None => {
                parent_key.map(|(key, depth)| Identity::Child(key.clone(), path[depth..].into()))
            }
        };
        let parent_key = match &stable {
            Some(Identity::Key(k)) => Some((k, path.len())),
            _ => parent_key,
        };
        let full_path = ViewPath {
            slot,
            children: path.as_slice().into(),
            generation: match &view.kind {
                ViewKind::Button { generation, .. }
                | ViewKind::Slider { generation, .. }
                | ViewKind::Segmented { generation, .. }
                | ViewKind::Pager { generation, .. }
                | ViewKind::ScrollText { generation, .. }
                | ViewKind::TextEditor { generation, .. }
                | ViewKind::Toggle { generation, .. }
                | ViewKind::Canvas(Canvas { generation, .. }) => *generation,
                _ => 0,
            },
        };
        let p = view.common.padding;
        let frame = view.common.frame;
        let width = view.common.content_limit(Size::new(width, f32::MAX)).width;
        let mut children = Vec::new();
        let mut flex_x = false;
        let mut flex_y = false;
        let top = self.tier.map(tier_metrics).map(|m| m.row);
        let natural = match &view.kind {
            ViewKind::Pager { pages, grid, .. } => {
                // 所有页共用一份空间预算，翻页时不再测字，也不改变相邻 Slot。
                if top.is_none() || !path.is_empty() {
                    return None;
                }
                let (limit, cell) = if grid.is_some() {
                    (MAX_GRID_ITEMS, self.grid?.cell.width)
                } else {
                    (usize::from(MAX_PAGES), width)
                };
                for (i, page) in pages.iter().take(limit).enumerate() {
                    path.push(i);
                    children.extend(self.node(page, slot, path, parent_key, Axis::Overlay, cell));
                    path.pop();
                }
                children.first()?;
                if grid.is_some() {
                    flex_y = true;
                    Size::new(width, 0.)
                } else {
                    flex_x = children.iter().any(|n| n.flex(Axis::Horizontal));
                    flex_y = children.len() > 1 || children.iter().any(|n| n.flex(Axis::Vertical));
                    Size::new(
                        children.iter().map(|n| n.size.width).fold(0., f32::max),
                        children.iter().map(|n| n.size.height).fold(0., f32::max),
                    )
                }
            }
            ViewKind::PageIndicator { index, count } => {
                if !(2..=MAX_PAGES).contains(count) || index >= count {
                    return None;
                }
                indicator_size(*count)
            }
            ViewKind::HStack(_)
            | ViewKind::VStack(_)
            | ViewKind::ZStack(_)
            | ViewKind::AvatarGroup(_) => {
                let (axis, spacing) = match &view.kind {
                    ViewKind::HStack(s) => (Axis::Horizontal, s.spacing),
                    ViewKind::VStack(s) => (Axis::Vertical, s.spacing),
                    _ => (Axis::Overlay, 0.),
                };
                for (i, child) in view.children().iter().enumerate() {
                    path.push(i);
                    children.extend(self.node(child, slot, path, parent_key, axis, width));
                    path.pop();
                }
                if children.is_empty()
                    || children
                        .iter()
                        .all(|c| matches!(c.view.kind, ViewKind::Spacer { .. }))
                {
                    return None;
                }
                flex_x = children.iter().any(|n| n.flex(Axis::Horizontal));
                flex_y = children.iter().any(|n| n.flex(Axis::Vertical));
                let main = if matches!(view.kind, ViewKind::AvatarGroup(_)) {
                    children[0].size.width * avatar_span(children.len())
                } else if matches!(axis, Axis::Overlay) {
                    children.iter().map(|n| n.size.width).fold(0., f32::max)
                } else {
                    children.iter().map(|n| axis.main(n.size)).sum::<f32>()
                        + spacing.max(0.) * (children.len() - 1) as f32
                };
                axis.size(
                    main,
                    children
                        .iter()
                        .map(|n| axis.cross(n.size))
                        .fold(0., f32::max),
                )
            }
            ViewKind::Spacer { min } => {
                flex_x = !matches!(parent_axis, Axis::Vertical);
                flex_y = matches!(parent_axis, Axis::Vertical);
                parent_axis.size(min.max(0.), 0.)
            }
            ViewKind::Text(t) => self.text.measure_text(t, width, self.lines(t)),
            ViewKind::TextEditor { options, .. }
                if slot == Slot::Root && !options.style.multiline && !self.in_button =>
            {
                // 单行输入随同排其他控件分配余宽，不随查询文字伸缩。
                flex_x = true;
                let mut style = options.style.clone();
                if let Some(theme) = &self.theme {
                    style.apply_theme(theme);
                }
                Size::new(0., style.line_height())
            }
            ViewKind::ScrollText { .. } | ViewKind::TextEditor { .. } => {
                if !matches!(slot, Slot::Bottom | Slot::Root) || !path.is_empty() || top.is_none() {
                    return None;
                }
                flex_y = true;
                Size::new(width, 0.)
            }
            ViewKind::Symbol(s) if s.badge.is_none() => square(s.size.unwrap_or(16.)),
            ViewKind::Image(Image {
                size: Some(size), ..
            }) => *size,
            ViewKind::Image(_) | ViewKind::Symbol(_) => {
                slot.image_size(self.tier.unwrap_or_default())
            }
            ViewKind::Ring(r) => {
                // 同 ZStack 居中叠放，但中心不能撑大表盘，增删中心也不能改变环的 Key。
                if let Some(center) = &r.center {
                    path.push(0);
                    children.extend(self.node(
                        center,
                        slot,
                        path,
                        parent_key,
                        Axis::Overlay,
                        width,
                    ));
                    path.pop();
                }
                square(self.controls().dial(r.ring.gauge).size.unwrap_or(22.))
            }
            ViewKind::Spinner { size, .. } => {
                square(self.controls().spinner.size.or(*size).unwrap_or(22.))
            }
            ViewKind::Toggle { .. } => self.toggle_size(slot),
            ViewKind::Progress(_) | ViewKind::ProgressBar(_) | ViewKind::Slider { .. } => {
                // 按钮内和锚点内的滑块按只读进度条测量，与下方生成的 Paint 一致。
                let controls = self.controls();
                let (w, h) = if top.is_some()
                    && !self.in_button
                    && matches!(view.kind, ViewKind::Slider { .. })
                {
                    (controls.slider.width, controls.slider.height)
                } else {
                    (None, controls.progress.height)
                };
                flex_x = w.is_none();
                let default = self.control_scale() * if top.is_some() { 6. } else { 4. };
                Size::new(w.unwrap_or(0.), h.unwrap_or(default))
            }
            ViewKind::Segmented { value, options, .. } => {
                let selected = options.iter().find(|o| o.key == *value)?;
                // 按钮内按只读标签的自然宽度排版，避免弹性列把文字挤到左侧。
                if top.is_some() && !self.in_button {
                    flex_x = true;
                    let height = self.controls().segmented.height;
                    Size::new(0., height.unwrap_or_else(|| self.button_height(slot)))
                } else {
                    self.text
                        .measure(&selected.label, TextStyle::Label, width, 1)
                }
            }
            ViewKind::Series(s) => {
                if s.samples.len() < 2 {
                    return None;
                }
                let width = match s.kind {
                    SeriesKind::Equalizer => (s.samples.len() as f32 * 5.).min(132.),
                    SeriesKind::Waveform | SeriesKind::Sparkline => 80.,
                };
                Size::new(width, if top.is_some() { 32. } else { 18. })
            }
            ViewKind::Canvas(c) => Size::new(c.width, c.height),
            ViewKind::Button { child, .. } => {
                path.push(0);
                let nested = std::mem::replace(&mut self.in_button, true);
                children.extend(self.node(child, slot, path, parent_key, parent_axis, width));
                self.in_button = nested;
                path.pop();
                let inner = children.first()?.size;
                let min = if let Some(h) = self.controls().button.height {
                    h
                } else if top.is_some() {
                    self.button_height(slot)
                } else {
                    22. * self.control_scale()
                };
                Size::new(inner.width.max(min), inner.height.max(min))
            }
        };
        // fill 以零为基宽参与栈分配，长文案不会挤占相邻列。
        let (width, flex_x) = match frame.width {
            Width::Intrinsic | Width::Fit => (
                natural.width + p.left.max(0.) + p.right.max(0.),
                flex_x && frame.width != Width::Fit,
            ),
            Width::Fixed(w) => (w, false),
            Width::Fill => (0., true),
        };
        let size = Size::new(
            frame.bounded_width(width),
            frame.bounded_height(
                frame
                    .height
                    .unwrap_or(natural.height + p.top.max(0.) + p.bottom.max(0.)),
            ),
        );
        let id = stable
            .map(NodeId::Stable)
            .unwrap_or_else(|| NodeId::Path(full_path.clone()));
        let mut node = Node {
            view,
            id,
            path: full_path,
            children,
            measured_width: natural.width,
            size,
            min: frame.min,
            max: frame.max,
        };
        node.limits(Axis::Horizontal, flex_x);
        node.limits(Axis::Vertical, flex_y && frame.height.is_none());
        Some(node)
    }

    fn lines(&self, t: &Text) -> u8 {
        if self.tier.is_none() {
            1
        } else {
            t.lines.max(1)
        }
    }

    fn draw(&self, n: &Node<'_>, outer: Rect, parent_opacity: f32, ink: Ink<'_>, out: &mut Layout) {
        let mut rect = inset(outer, n.view.common.padding);
        let opacity = parent_opacity * n.view.common.opacity.clamp(0., 1.);
        if rect.width <= 0. || rect.height <= 0. {
            return;
        }
        if let NodeId::Stable(Identity::Key(key)) = &n.id
            && !matches!(
                n.view.kind,
                ViewKind::Pager { .. } | ViewKind::ScrollText { .. } | ViewKind::TextEditor { .. }
            )
        {
            out.keys.insert(key.clone());
        }
        let button = ink.button;
        let dimmed = if ink.disabled {
            opacity * (f32::from(Color::ICON_DISABLED.a) / 255.)
        } else {
            opacity
        };
        let mut radius = 0.;
        let cover_radius = || match self.tier {
            Some(ExpandedSize::S) => 14.,
            Some(ExpandedSize::M | ExpandedSize::L) => 16.,
            Some(ExpandedSize::Xl) => 20.,
            None if n.size == square(22.) => concentric_radius(17., 6.),
            None => 6.,
        };
        let paint = match &n.view.kind {
            ViewKind::Pager { .. } => {
                if opacity <= 0. || out.pager.is_some() {
                    return;
                }
                let align = match n.path.slot {
                    Slot::Leading => Align::Center,
                    Slot::Trailing => Align::End,
                    _ => Align::Start,
                };
                let capacity = self.grid.map_or(1, |g| g.capacity);
                let count = n.children.len().div_ceil(capacity) as u8;
                // 只有固定内容参与锚点迁移。预排的隐藏页不能抢走 Compact 的同名元素。
                let keys = std::mem::take(&mut out.keys);
                for (index, child) in n.children.iter().enumerate() {
                    let start = out.primitives.len();
                    let bounds = if let Some(grid) = self.grid {
                        aligned(child, grid.rect(rect, index), Align::Center, Align::Center)
                    } else {
                        aligned(child, rect, align, Align::Center)
                    };
                    self.draw(child, bounds, opacity, ink, out);
                    for item in &mut out.primitives[start..] {
                        item.page = Some((index / capacity) as u8);
                    }
                }
                out.keys = keys;
                out.pager = Some(Arc::new(PagerLayout {
                    node: n.id.clone(),
                    path: n.path.clone(),
                    items: n.children.iter().map(|c| c.id.clone()).collect(),
                    grid: self.grid,
                    viewport: rect,
                }));
                if count == 1 || self.grid.is_some_and(|g| !g.marks) {
                    return;
                }
                // 页码相对整个展开体定位，不随分页器所在的 Slot 移动。
                let size = indicator_size(count);
                let height = size.height.min((out.size.height - 32.).max(0.));
                rect = Rect::new(
                    out.size.width - (PAGE_MARKS_WIDTH + size.width) * 0.5,
                    (out.size.height - height) * 0.5,
                    size.width,
                    height,
                );
                Paint::PageIndicator { index: None, count }
            }
            ViewKind::PageIndicator { index, count } => Paint::PageIndicator {
                index: Some(*index),
                count: *count,
            },
            ViewKind::HStack(s) | ViewKind::VStack(s) | ViewKind::ZStack(s) => {
                let ink = ink.stack(&n.view.common);
                if n.view.common.surface != SurfaceId::Root {
                    // 底面包住内边距，先于子项绘制；不增加路径层级或改变测量结果。
                    out.primitives.push(Primitive {
                        id: n.id.clone(),
                        path: n.path.clone(),
                        rect: outer,
                        radius: outer.capsule_radius(),
                        opacity: dimmed,
                        accent: ink.accent,
                        paint: Paint::Surface(Color::surface(n.view.common.surface)),
                        parent_button: button.cloned(),
                        page: None,
                    });
                }
                let axis = match n.view.kind {
                    ViewKind::HStack(_) => Axis::Horizontal,
                    ViewKind::VStack(_) => Axis::Vertical,
                    _ => Axis::Overlay,
                };
                let size = Size::new(rect.width, rect.height);
                let length = axis.main(size);
                let space = StackSpace::new(&n.children, axis, length, s.spacing);
                let mut pos = 0.;
                for c in &n.children {
                    let child_rect = if n.path.slot.is_background() {
                        rect
                    } else if matches!(axis, Axis::Overlay) {
                        aligned(c, rect, s.align, s.align)
                    } else {
                        let main = space.length(c);
                        let cell = match axis {
                            Axis::Vertical => Rect::new(rect.x, rect.y + pos, rect.width, main),
                            _ => Rect::new(rect.x + pos, rect.y, main, rect.height),
                        };
                        pos += main + space.gap;
                        aligned(c, cell, s.align, s.align)
                    };
                    self.draw(c, child_rect, opacity, ink, out);
                }
                return;
            }
            ViewKind::Spacer { .. } => return,
            ViewKind::ScrollText { content, .. } | ViewKind::TextEditor { content, .. } => {
                if n.path.slot == Slot::Root {
                    // 滚动正文四边避让圆角；单行编辑框不能裁掉行高，贴顶或贴底时改为左右避让。
                    let inset = out.radius * 0.5;
                    let (x, y) = if matches!(n.view.kind, ViewKind::TextEditor { .. }) {
                        let edge = rect.y.min(out.size.height - rect.bottom());
                        (if edge < inset { out.radius } else { inset }, 0.)
                    } else {
                        (inset, inset)
                    };
                    let right = rect.right().min(out.size.width - x);
                    let bottom = rect.bottom().min(out.size.height - y);
                    rect.x = rect.x.max(x);
                    rect.y = rect.y.max(y);
                    rect.width = right - rect.x;
                    rect.height = bottom - rect.y;
                }
                let width = rect.width - SCROLL_GUTTER;
                if width <= 0. || rect.height <= 0. || opacity <= 0. || out.pager.is_some() {
                    return;
                }
                let (content, mut style, color, mut editor) = match &n.view.kind {
                    ViewKind::ScrollText { style, color, .. } => (
                        content,
                        (*style).into(),
                        ink.foreground(*color, Color::TEXT_DISABLED),
                        None,
                    ),
                    ViewKind::TextEditor {
                        placeholder,
                        options,
                        ..
                    } => {
                        let style = self.controls().editor;
                        let foreground = ink.color(self.control_color(style.foreground).unwrap_or(
                            if options.color == Color::TEXT_PRIMARY {
                                Color::on_surface(ink.accent.surface)
                            } else {
                                options.color
                            },
                        ));
                        // 原生编辑框直接消费 RGBA；即便没有主题，也要跟随发布或局部强调色。
                        let mut native = options.clone();
                        let resolved = foreground.resolve(self.theme.as_deref(), Usage::Text);
                        if native.color != resolved {
                            Arc::make_mut(&mut native).color = resolved;
                        }
                        let (label, color) = if content.is_empty() {
                            let hint = self
                                .control_color(style.placeholder)
                                .unwrap_or(Color::semantic(Role::Tertiary));
                            (placeholder, ink.color(hint))
                        } else {
                            (content, foreground)
                        };
                        (
                            label,
                            options.style.clone(),
                            Some(color),
                            Some((content.clone(), native)),
                        )
                    }
                    _ => unreachable!(),
                };
                // 字体属于软换行缓存键，阅读态和原生编辑态要一起切换。
                if let Some(theme) = &self.theme {
                    style.apply_theme(theme);
                    if let Some((_, options)) = &mut editor {
                        Arc::make_mut(options).style = style.clone();
                    }
                }
                // 标题和按钮刷新时保留正文排版，不与另一篇同文的退场图层共享缓存。
                let lines = if let Some(old) = self.previous_scroll
                    && old.id == n.id
                    && old.path == n.path
                    && old.rect.width == rect.width
                    && let Paint::ScrollText(run) = &old.paint
                    && run.style == style
                    && run.content == *content
                {
                    run.lines.clone()
                } else {
                    self.text.scroll_lines(content, &style, width)
                };
                Paint::ScrollText(ScrollRun {
                    content: content.clone(),
                    editor,
                    style,
                    color,
                    lines,
                })
            }
            ViewKind::Text(t) => {
                // 至少保留一行供排版；不足一行时由绘制端按实际高度裁剪富文本。
                let metrics = t.style.themed(self.theme.as_deref());
                // 浮点乘除的尾差不能让恰好容纳的最后一行消失。
                let capacity = (rect.height / metrics.line_height + 1e-5) as u8;
                let lines = self.lines(t);
                let mut text = Text {
                    lines: lines.min(capacity.max(1)),
                    scroll: t
                        .scroll
                        .filter(|_| t.lines == 1 && !t.content.contains(NEWLINES)),
                    // 多行即使被压至一行也保留行末省略，不改成数字滚动。
                    truncate: if lines > 1 {
                        Truncate::Tail
                    } else {
                        t.truncate
                    },
                    ..t.clone()
                };
                ink.text(&mut text);
                let plain = lines == 1 && text.scroll.is_none() && t.spans.is_empty();
                let color = text.style.color(text.color);
                // 全文和视口分别测量，滚动时直接复用整行排版，保留原文的片段位置。
                let natural_width = if text.scroll.is_some() {
                    self.text.measure_text(&text, f32::MAX, 1).width
                } else if plain
                    && t.lines == 1
                    && self.tier.is_none()
                    && !ink.in_control
                    && !n.path.slot.is_background()
                    && !text.content.trim().is_empty()
                    && !text.content.contains(NEWLINES)
                    && color.resolve(self.theme.as_deref(), Usage::Text).a > 0
                {
                    // 固定框的留白不算行宽。只有最终分配不足时才按省略后的排版取宽。
                    if rect.width < n.measured_width {
                        self.text.measure_text(&text, rect.width, 1).width
                    } else {
                        n.measured_width
                    }
                } else {
                    0.
                };
                let timed = text.spans.iter().any(|s| s.progress.is_some());
                let spans = if timed {
                    self.text.span_bounds(&text, rect.width)
                } else {
                    None
                };
                let full_spans = if timed && natural_width > rect.width {
                    self.text.span_bounds(&text, f32::MAX)
                } else {
                    None
                };
                // 普通字符串片段不会写入 spans。只在重排时检查是否有未被片段覆盖的原文。
                let has_plain_text = text.spans.is_empty()
                    || text.scroll.is_some()
                        && text.spans.iter().map(|s| s.range.len()).sum::<usize>()
                            < text.content.encode_utf16().count();
                // 数字滚动会拆散片段和整行滚动的视口；与复杂字形一样回退为整段过渡。
                let numeric = plain && text.transition == Some(ContentTransition::Numeric);
                let split = plain
                    && self.theme.as_ref().is_some_and(|t| t.has_custom_shape())
                    && text.content.contains(char::is_whitespace)
                    && !text.content.contains(NEWLINES);
                let cells = if numeric || split {
                    self.text
                        .measure_cells(&text.content, text.style, rect.width)
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                let words =
                    (split && !cells.is_empty()).then(|| word_bounds(&text.content, &cells));
                Paint::Text(TextRun {
                    text,
                    metrics,
                    natural_width,
                    spans,
                    full_spans,
                    has_plain_text,
                    // 非空 cells 会启用逐字滚动，普通文案仍按整行绘制。
                    cells: if numeric {
                        cells.into()
                    } else {
                        Arc::default()
                    },
                    words,
                })
            }
            ViewKind::Image(i) => {
                // 背景按原图比例铺满实时轮廓；只由所属 Blob 内轮廓裁剪。
                let fit = if n.path.slot.is_background() {
                    ImageFit::Cover
                } else {
                    radius = i.corner.unwrap_or_else(cover_radius);
                    i.fit
                };
                if let Some(template) = n.view.common.template {
                    let color = ink
                        .foreground(Some(template), Color::ICON_DISABLED)
                        .unwrap_or(ink.accent);
                    Paint::Template(i.source.clone(), fit, color)
                } else {
                    Paint::Image(i.source.clone(), fit)
                }
            }
            ViewKind::AvatarGroup(_) => {
                // Slot 收窄时整体等比缩小，不能逐个削宽变成椭圆或裁掉队尾。
                let span = avatar_span(n.children.len());
                let side = n.children[0]
                    .size
                    .width
                    .min(rect.height)
                    .min(rect.width / span);
                let (cx, cy) = rect.center();
                let mut x = cx - side * span * 0.5;
                for child in &n.children {
                    let circle = Rect::new(x, cy - side * 0.5, side, side);
                    self.draw(child, circle, opacity, ink, out);
                    x += side * AVATAR_STEP;
                }
                return;
            }
            ViewKind::Symbol(s) => {
                let mut symbol = s.clone();
                let glyph = if symbol.badge.is_some() {
                    radius = cover_radius();
                    match self.tier {
                        Some(ExpandedSize::Xl) => 28.,
                        Some(_) => 24.,
                        None => 16.,
                    }
                } else {
                    16.
                };
                symbol.size = Some(s.size.unwrap_or(glyph).min(rect.width).min(rect.height));
                symbol.color = ink.foreground(s.color, Color::ICON_DISABLED);
                symbol.badge = s.badge.filter(|_| !ink.disabled).map(|c| {
                    let mut bg = ink.color(c);
                    // C.accent 的自动底色到这里才取得带显式用途的强调色；手动指定的底色仍按原用途解析。
                    if c.role == Role::Accent && c.a != 255 && bg.usage != Usage::Auto {
                        bg.role = Role::Fixed;
                        bg.usage = Usage::Auto;
                    }
                    bg
                });
                Paint::Symbol(symbol)
            }
            ViewKind::Series(s) => Paint::Series(Series {
                color: s.color.map(|c| ink.color(c)),
                ..s.clone()
            }),
            ViewKind::Canvas(c) => Paint::Canvas(ink.canvas(c)),
            ViewKind::Toggle { value, color, .. } => {
                // 窄 Slot 等比收小，宽 frame 只留白，避免端盖相交或把开关拉成长条。
                let size = self.toggle_size(n.path.slot);
                let scale = (rect.width / size.width)
                    .min(rect.height / size.height)
                    .min(1.);
                rect = Rect::around(
                    rect.midpoint(),
                    Size::new(size.width * scale, size.height * scale),
                );
                radius = self.controls().toggle.radius.unwrap_or(rect.height * 0.5);
                Paint::Toggle(Toggle {
                    value: *value,
                    color: color.map(|c| ink.color(c)),
                    interactive: self.tier.is_some() && button.is_none() && opacity > 0.,
                })
            }
            ViewKind::Segmented {
                value,
                options,
                color,
                ..
            } => {
                let Some(selected) = options.iter().position(|o| o.key == *value) else {
                    return;
                };
                // 锚点和按钮内只显示当前标签，独立操作必须有稳定的组 Key。
                if let NodeId::Stable(Identity::Key(group)) = &n.id
                    && self.tier.is_some()
                    && button.is_none()
                    && (2..=4).contains(&options.len())
                {
                    let count = options.len();
                    let position = |i: usize| i as f32 / (count - 1) as f32;
                    let progress = Progress {
                        value: position(selected),
                        binding: None,
                        color: color.map(|c| ink.color(c)),
                    };
                    let mut push = |id, rect: Rect, paint| {
                        if rect.width > 0. && rect.height > 0. {
                            out.primitives.push(Primitive {
                                id,
                                path: n.path.clone(),
                                rect,
                                radius: self.button_radius(rect, self.controls().segmented.radius),
                                opacity,
                                accent: ink.accent,
                                paint,
                                parent_button: None,
                                page: None,
                            });
                        }
                    };
                    push(n.id.clone(), rect, Paint::Segmented(progress, count));
                    for (i, option) in options.iter().enumerate() {
                        push(
                            NodeId::Stable(Identity::Choice(group.clone(), option.key.clone())),
                            segmented_cell(rect, count, position(i), 1.),
                            Paint::Choice(Choice {
                                label: option.label.clone(),
                                selected: i == selected,
                                disabled: option.disabled || opacity == 0.,
                            }),
                        );
                    }
                    return;
                }
                let style = &self.controls().segmented;
                let foreground = if options[selected].disabled {
                    self.control_color(style.disabled_foreground)
                        .or(Some(Color::semantic(Role::Disabled)))
                } else {
                    self.control_color(style.selected_foreground.or(style.foreground))
                };
                Paint::Text(TextRun {
                    metrics: TextStyle::Label.themed(self.theme.as_deref()),
                    text: Text {
                        content: options[selected].label.clone(),
                        spans: Arc::default(),
                        truncate: Truncate::Tail,
                        scroll: None,
                        style: TextStyle::Label,
                        color: ink.foreground(foreground, Color::TEXT_DISABLED),
                        fill_color: None,
                        reveal: TextReveal::Sweep,
                        lines: 1,
                        transition: None,
                    },
                    natural_width: 0.,
                    spans: None,
                    full_spans: None,
                    has_plain_text: true,
                    cells: Arc::default(),
                    words: None,
                })
            }
            ViewKind::ProgressBar(p) => {
                radius = self.controls().progress.radius.unwrap_or(rect.height * 0.5);
                let mut bar = *p;
                bar.progress.color = bar.progress.color.map(|c| ink.color(c));
                bar.track = ink.color(bar.track);
                Paint::ProgressBar(bar)
            }
            ViewKind::Progress(p) | ViewKind::Slider { progress: p, .. } => {
                let p = Progress {
                    color: p.color.map(|c| ink.color(c)),
                    ..*p
                };
                // 锚点保留拖出手势；按钮内的进度也不能截走外层动作。
                if n.path.slot.presentation() == Presentation::Expanded
                    && button.is_none()
                    && matches!(n.view.kind, ViewKind::Slider { .. })
                {
                    radius = self.controls().slider.radius.unwrap_or(rect.height * 0.5);
                    Paint::Slider(p)
                } else {
                    radius = self.controls().progress.radius.unwrap_or(rect.height * 0.5);
                    Paint::Progress(p)
                }
            }
            ViewKind::Ring(p) => {
                radius = rect.width.min(rect.height) * 0.5;
                let mut ring = self.ring(p.ring);
                ring.color = ring.color.map(|c| ink.color(c));
                Paint::Ring(ring)
            }
            ViewKind::Spinner { color, .. } => {
                radius = rect.width.min(rect.height) * 0.5;
                Paint::Spinner(color.map(|c| ink.color(c)))
            }
            ViewKind::Button { options, .. } => {
                if !options.bounds {
                    radius = self.button_radius(rect, self.controls().button.radius);
                }
                let mut button = options.clone();
                button.disabled |= ink.disabled;
                button.accent = button.accent.map(|c| ink.color(c));
                if button.accessible_name.is_none() {
                    button.accessible_name = n.first_label();
                }
                Paint::Button(button)
            }
        };
        out.primitives.push(Primitive {
            id: n.id.clone(),
            path: n.path.clone(),
            rect,
            radius: radius.clamp(0., rect.width.min(rect.height) * 0.5),
            opacity: match paint {
                Paint::Text(_) | Paint::Symbol(_) | Paint::Template(..) | Paint::Button(_) => {
                    opacity
                }
                _ => dimmed,
            },
            accent: ink.accent,
            paint,
            parent_button: button.cloned(),
            page: None,
        });
        if let Some(child) = n.children.first() {
            let (bounds, mut parent) = match &n.view.kind {
                ViewKind::Button { options, .. } => {
                    let child_ink = ink.button(&n.id, options, self);
                    if options.loading {
                        // 仍按原内容测量，加载标记只替换墨迹，不抢占子树的 Key。
                        let style = self.controls();
                        let side = style
                            .spinner
                            .size
                            .unwrap_or(16.)
                            .min(rect.width.min(rect.height));
                        // 按钮内的加载弧沿用按钮前景，独立加载弧才默认使用强调色。
                        let color = child_ink
                            .foreground(None, Color::ICON_DISABLED)
                            .unwrap_or(Color::semantic(Role::Primary));
                        out.primitives.push(Primitive {
                            id: NodeId::Path(child.path.clone()),
                            path: child.path.clone(),
                            rect: Rect::around(rect.midpoint(), square(side)),
                            radius: 0.,
                            opacity,
                            accent: ink.accent,
                            paint: Paint::Spinner(Some(color)),
                            parent_button: Some(n.id.clone()),
                            page: None,
                        });
                        return;
                    }

                    (rect, child_ink)
                }
                ViewKind::Ring(r) => {
                    let inner = (radius - self.ring(r.ring).stroke(2. * radius)).max(0.);
                    let (x, y) = rect.center();
                    (Rect::new(x - inner, y - inner, 2. * inner, 2. * inner), ink)
                }
                // 分页器已经绘制各页，此处只追加页码，不能再次绘制第一页。
                ViewKind::Pager { .. } => return,
                _ => unreachable!("栈已绘制完子树，其他叶节点没有子节点"),
            };
            // 按钮和表盘的子树随控件整体绘制，内部文字不单独避让。
            parent.in_control = true;
            self.draw(
                child,
                aligned(child, bounds, Align::Center, Align::Center),
                opacity,
                parent,
                out,
            );
        }
    }

    fn slot(&self, node: Option<Node<'_>>, rect: Rect, horizontal: Align, out: &mut Layout) {
        if let Some(mut n) = node {
            if let Some(grid) = self.grid {
                for child in &mut n.children {
                    child.fit_width(grid.cell.width, self);
                }
            } else if self.tier.is_some() {
                n.fit_width(rect.width, self);
            }
            self.draw(
                &n,
                aligned(&n, rect, horizontal, Align::Center),
                1.,
                self.ink,
                out,
            );
        }
    }
}

// 页码中心距右缘 9 DIP，两侧对称留白，避开滑块端点和按钮焦点环。
const PAGE_MARKS_WIDTH: f32 = 18.;

fn indicator_size(count: u8) -> Size {
    Size::new(4., 12. + 9. * f32::from(count - 1))
}

fn has_page_marks(view: &View) -> bool {
    matches!(&view.kind, ViewKind::Pager { pages, grid: None, .. } if pages.len() > 1)
}

// 直径 22 DIP 时相邻圆心相距 16 DIP。
const AVATAR_STEP: f32 = 16. / 22.;

fn avatar_span(count: usize) -> f32 {
    1. + AVATAR_STEP * (count - 1) as f32
}

fn square(side: f32) -> Size {
    Size::new(side, side)
}
fn inset(rect: Rect, p: Insets) -> Rect {
    let x = p.left.clamp(0., rect.width);
    let y = p.top.clamp(0., rect.height);
    Rect::new(
        rect.x + x,
        rect.y + y,
        (rect.width - x - p.right.max(0.)).max(0.),
        (rect.height - y - p.bottom.max(0.)).max(0.),
    )
}

fn aligned(n: &Node<'_>, r: Rect, horizontal: Align, vertical: Align) -> Rect {
    fn offset(a: Align, extra: f32) -> f32 {
        match a {
            Align::Start => 0.,
            Align::Center => extra * 0.5,
            Align::End => extra,
        }
    }
    let w = n.max.width.min(r.width);
    let h = n.max.height.min(r.height);
    Rect::new(
        r.x + offset(horizontal, r.width - w),
        r.y + offset(vertical, r.height - h),
        w,
        h,
    )
}

fn edge_padding(n: &Node<'_>, leading: bool) -> f32 {
    match &n.view.kind {
        ViewKind::HStack(_) => (if leading {
            n.children.first()
        } else {
            n.children.last()
        })
        .map_or(12., |c| edge_padding(c, leading)),
        ViewKind::Ring(_) | ViewKind::AvatarGroup(_) | ViewKind::Spinner { .. } => 6.,
        ViewKind::Image(i)
            if n.size.width == n.size.height
                && i.corner.is_some_and(|r| r >= n.size.width * 0.5) =>
        {
            6.
        }
        ViewKind::Image(Image { corner: None, .. })
        | ViewKind::Symbol(Symbol { badge: Some(_), .. })
            if n.size == square(22.) =>
        {
            6.
        }
        ViewKind::Image(_) | ViewKind::Symbol(Symbol { badge: Some(_), .. })
            if n.size == square(20.) =>
        {
            10.
        }
        _ => 12.,
    }
}

fn blank(size: Size, radius: f32) -> Layout {
    Layout {
        size,
        radius,
        ..Layout::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompactKind {
    Single,
    Segment { first: bool, last: bool },
}

/// Expanded is supplied only for an anchor of the same Activity. An empty layout here is
/// meaningful: the caller uses it to decide whether the anchor can be absorbed.
pub fn compact(
    views: &ActivityViews,
    max_width: f32,
    kind: CompactKind,
    anchor: Option<&Layout>,
    text: &dyn TextMeasurer,
) -> Layout {
    let metrics = LayoutMetrics::get(text.theme().as_deref()).capsule;
    compact_with_metrics(
        views,
        max_width,
        kind,
        anchor,
        Context::standalone(text),
        &metrics,
    )
}

pub(crate) fn compact_with_metrics(
    views: &ActivityViews,
    max_width: f32,
    kind: CompactKind,
    anchor: Option<&Layout>,
    context: Context<'_>,
    c: &CapsuleMetrics,
) -> Layout {
    let mut m = Measure::new(context, None, anchor);
    let max_width = max_width.max(0.);
    let limit = c.slot_max_width.min(max_width);
    let leading = m.root(views.compact_leading.as_ref(), Slot::CompactLeading, limit);
    let trailing = m.root(
        views.compact_trailing.as_ref(),
        Slot::CompactTrailing,
        limit,
    );
    // 单 Slot 按迁移前的声明判断，展开时只检查该根是否还有内容。
    let fit = (views.compact_leading.is_none() || views.compact_trailing.is_none())
        && leading.as_ref().or(trailing.as_ref()).is_some_and(|n| {
            n.view.common.frame.width == Width::Fit && n.max.width > 0. && n.max.height > 0.
        });
    let slot_width = |n: Option<&Node<'_>>| n.map_or(0., |n| n.max.width.min(limit));
    let lw = slot_width(leading.as_ref());
    let rw = slot_width(trailing.as_ref());
    let left = leading
        .as_ref()
        .or(trailing.as_ref())
        .map_or(12., |n| edge_padding(n, true));
    let right = trailing
        .as_ref()
        .or(leading.as_ref())
        .map_or(12., |n| edge_padding(n, false));
    let (left, right, gap, min, max, height, y) = match kind {
        CompactKind::Single => {
            let height = c.compact_height;
            let min = if anchor.is_some() || fit {
                height
            } else if leading.is_none() && trailing.is_none() {
                c.compact_empty_width
            } else {
                c.compact_min_width
            };
            (
                c.compact_padding_x.unwrap_or(left),
                c.compact_padding_x.unwrap_or(right),
                c.compact_gap,
                min,
                max_width.min(c.compact_max_width),
                height,
                c.compact_padding_y,
            )
        }
        CompactKind::Segment { first, last } => (
            c.segment_padding_x
                .unwrap_or(if first && left == 6. { 2. } else { 8. }),
            c.segment_padding_x
                .unwrap_or(if last && right == 6. { 2. } else { 8. }),
            c.segment_slot_gap,
            c.segment_min_width,
            max_width,
            c.segment_cross(),
            c.segment_padding_y,
        ),
    };
    let gap = if leading.is_some() && trailing.is_some() {
        gap
    } else {
        0.
    };
    let width = if leading.is_none() && trailing.is_none() {
        // 空槽没有光学边距，主题可以将空胶囊收窄到两侧内边距之和以下。
        min.min(max)
    } else {
        (left + lw + gap + rw + right).max(min).min(max)
    };
    let room = (width - left - gap - right).max(0.);
    // 遇到胶囊或单元的宽度下限，只平分多出的空白，保留两端各自的光学边距。
    let inset = if fit {
        (room - lw - rw).max(0.) * 0.5
    } else {
        0.
    };
    let slot_w = |w: f32, other: f32| w.min((room - other.min(room * 0.5)).max(0.));
    let mut out = blank(Size::new(width, height), height.min(width) * 0.5);
    out.capsule_background(views.background.as_ref(), context);
    let content_height = (height - 2. * y).max(0.);
    let tw = slot_w(rw, lw);
    m.slot(
        leading,
        Rect::new(left + inset, y, slot_w(lw, rw), content_height),
        Align::Start,
        &mut out,
    );
    m.slot(
        trailing,
        Rect::new(width - right - tw - inset, y, tw, content_height),
        Align::End,
        &mut out,
    );
    if anchor.is_some() && !out.has_elements() {
        out.size.width = if kind == CompactKind::Single {
            height.min(max)
        } else {
            0.
        };
    }
    out
}

// Minimal 宽高固定；只有竖排 Compact 按内容增高。两者都保持文字正向。
pub(crate) fn narrow(
    views: &ActivityViews,
    view: Option<&View>,
    slot: Slot,
    max_height: f32,
    anchor: Option<&Layout>,
    context: Context<'_>,
    c: &CapsuleMetrics,
) -> Layout {
    let mut m = Measure::new(context, None, anchor);
    let vertical = slot == Slot::CompactVertical;
    let (width, x, y) = if vertical {
        (
            c.segment_cross(),
            c.vertical_padding_x,
            c.vertical_padding_y,
        )
    } else {
        (c.minimal_width, c.minimal_padding_x, c.minimal_padding_y)
    };
    let inner = (width - 2. * x).max(0.);
    let node = m.root(view, slot, inner);
    let height = if vertical {
        node.as_ref()
            .map_or(0., |n| n.max.height + 2. * y)
            .max(c.vertical_segment_min_height)
            .min(c.vertical_segment_max_height)
    } else {
        c.minimal_height
    }
    .min(max_height.max(0.));
    let mut out = blank(Size::new(width, height), width.min(height) * 0.5);
    out.capsule_background(
        views
            .background_vertical
            .as_ref()
            .or(views.background.as_ref()),
        context,
    );
    m.slot(
        node,
        Rect::new(x, y, inner, (height - 2. * y).max(0.)),
        Align::Center,
        &mut out,
    );
    out
}

pub fn minimal(views: &ActivityViews, anchor: Option<&Layout>, text: &dyn TextMeasurer) -> Layout {
    let metrics = LayoutMetrics::get(text.theme().as_deref()).capsule;
    narrow(
        views,
        views.minimal.as_ref(),
        Slot::Minimal,
        metrics.minimal_height,
        anchor,
        Context::standalone(text),
        &metrics,
    )
}

pub(crate) fn more(text: &dyn TextMeasurer, side: f32) -> Layout {
    // 画布留出热区内的空白，避免分数 DPI 下圆点边缘被裁剪。
    let dots = View::canvas(
        26.,
        26.,
        [7., 13., 19.].map(|x| CanvasOp::Rect {
            rect: Rect::new(x - 1.5, 11.5, 3., 3.),
            corner: 1.5,
            color: Color::semantic(Role::Secondary).into(),
        }),
    );
    let mut m = Measure::new(Context::standalone(text), None, None);
    let node = m.root(Some(&dots), Slot::Overflow, 26.);
    let mut out = blank(square(side), side * 0.5);
    m.slot(node, Rect::new(0., 0., side, side), Align::Center, &mut out);
    out
}

// 只用 Compact 两侧内容之间的空白，不占插件 Slot 或扩张单元。
pub(crate) fn more_hint(
    out: &mut Layout,
    above: bool,
    below: bool,
    padding: f32,
    text: &dyn TextMeasurer,
) {
    let mut left = padding;
    let mut right = out.size.width - padding;
    for p in &out.primitives {
        match p.path.slot {
            Slot::CompactLeading => left = f32::max(left, p.rect.right()),
            Slot::CompactTrailing => right = right.min(p.rect.x),
            _ => {}
        }
    }
    if right - left < 16. {
        return;
    }
    let mut m = Measure::new(Context::standalone(text), None, None);
    let chevron = |name| View::symbol_with(name, Some(10.), Some(Color::semantic(Role::Secondary)));
    let hint = match (above, below) {
        (true, true) => View::vstack(0., vec![chevron("ChevronUp"), chevron("ChevronDown")]),
        (true, false) => chevron("ChevronUp"),
        (false, true) => chevron("ChevronDown"),
        _ => return,
    };
    let node = m.root(Some(&hint), Slot::Overflow, right - left);
    m.slot(
        node,
        Rect::new(left, 0., right - left, out.size.height),
        Align::Center,
        out,
    );
}

struct TierMetrics {
    x: f32,
    y: f32,
    row: f32,
    gap: f32,
}
fn tier_metrics(tier: ExpandedSize) -> TierMetrics {
    let (x, y, row, gap) = match tier {
        ExpandedSize::S => (18., 16., 52., 0.),
        ExpandedSize::M => (20., 18., 56., 12.),
        ExpandedSize::L => (20., 18., 56., 14.),
        ExpandedSize::Xl => (24., 20., 64., 16.),
    };
    TierMetrics { x, y, row, gap }
}

pub fn expanded(
    views: &ActivityViews,
    tier: ExpandedSize,
    monitor_width: f32,
    text: &dyn TextMeasurer,
) -> Layout {
    let metrics = LayoutMetrics::get(text.theme().as_deref()).tier(tier);
    let limits = Size::new(monitor_width, f32::MAX);
    expanded_with_scroll(
        views,
        tier,
        limits,
        Context::standalone(text),
        None,
        metrics,
    )
}

pub(crate) fn transient_root(
    root: &TransientRoot,
    limits: Size,
    context: Context<'_>,
    previous_scroll: Option<&Primitive>,
) -> Layout {
    fn resolve(extent: Extent, natural: f32, min: f32, max: f32, available: f32) -> f32 {
        let preferred = match extent {
            Extent::Fit if natural > 0. => natural,
            Extent::Fit => available,
            Extent::Dip(value) => value,
            Extent::Fraction(ratio) => available * ratio,
        };
        preferred.max(min).min(max).max(34.).min(available)
    }
    // 仅借用 XL 的控件度量。先定宽、重排换行，再按实际内容决定高度。
    let mut m = Measure::new(context, Some(ExpandedSize::Xl), None);
    m.previous_scroll = previous_scroll;
    let gutter = if has_page_marks(&root.view) {
        (PAGE_MARKS_WIDTH - root.view.common.padding.right).max(0.)
    } else {
        0.
    };
    let mut node = m.root(
        Some(&root.view),
        Slot::Root,
        (limits.width.min(root.max.width) - gutter).max(0.),
    );
    // 弹性控件的零基宽不含轨道。内边距和栈间距不能单独充当它的自然宽度。
    let natural = node.as_ref().map_or(0., |n| {
        if n.flex(Axis::Horizontal) {
            n.max.width
        } else {
            n.size.width
        }
    });
    let w = resolve(
        root.width,
        if natural > 0. { natural + gutter } else { 0. },
        root.min.width,
        root.max.width,
        limits.width,
    );
    let content_width = (w - gutter).max(0.);
    let natural = node.as_mut().map_or(0., |n| {
        n.fit_width(content_width, &m);
        match &n.view.kind {
            // 滚动正文没有自然高度，内边距不能独占整个视口。
            ViewKind::ScrollText { .. } => n.max.height.min(limits.height),
            ViewKind::Pager { .. } if n.children.len() > 1 => n
                .size
                .height
                .max(indicator_size(n.children.len() as u8).height + 32.),
            _ => n.size.height,
        }
    });
    let h = resolve(
        root.height,
        natural,
        root.min.height,
        root.max.height,
        limits.height,
    );
    let radius = m
        .theme
        .as_ref()
        .and_then(|t| t.expanded_radius)
        .unwrap_or(40.);
    let mut out = blank(Size::new(w, h), radius.min(w.min(h) * 0.5));
    if let Some(n) = node {
        let rect = aligned(
            &n,
            Rect::new(0., 0., content_width, h),
            Align::Center,
            Align::Center,
        );
        m.draw(&n, rect, 1., m.ink, &mut out);
    }
    out
}

pub(crate) fn expanded_with_scroll(
    views: &ActivityViews,
    tier: ExpandedSize,
    limits: Size,
    context: Context<'_>,
    previous_scroll: Option<&Primitive>,
    metrics: ExpandedMetrics,
) -> Layout {
    let v = &views.expanded;
    let (_, height, r) = tier.dimensions(f32::MAX);
    let preferred = tier.preferred_size(v.width, v.height);
    // 业务插件声明的轴保留原有尺寸契约；主题只填补缺省轴，不受内置档位下限约束。
    let w = if v.width.is_some() {
        preferred.width
    } else {
        metrics.width.unwrap_or(preferred.width)
    }
    .min(ExpandedSize::width_limit(limits.width));
    let desired_height = if v.height.is_some() {
        preferred.height
    } else {
        metrics.height.unwrap_or(preferred.height)
    };
    let h = desired_height.min(limits.height.max(1.));
    let mut spec = tier_metrics(tier);
    // 相对档位压缩时先收紧留白；加高只扩展正文，S 没有正文，唯一一行居中。
    let shortage = (height - h).max(0.);
    let trim = (shortage * 0.5).min(spec.y - 12.);
    spec.y -= trim;
    spec.gap = (spec.gap - (shortage - 2. * trim)).max(4.);
    // 极矮的来源侧可能不足最小分栏高度。等比压缩纵向度量，保留底栏且不越过锚点。
    let ratio = (h / height.min(100.)).min(1.);
    spec.row *= ratio;
    spec.y = metrics.padding_y.unwrap_or(spec.y * ratio).min(h * 0.5);
    spec.gap = metrics.row_gap.unwrap_or(spec.gap * ratio);
    // 极窄时先收紧两侧留白和空栏，尽量给顶行留出一个标准按钮的宽度。
    let spare = |width: f32| ((width - 36.) * 0.5).max(0.);
    let x = metrics
        .padding_x
        .unwrap_or_else(|| spec.x.min(spare(w)))
        .min(w * 0.5);
    let width = w - 2. * x;
    let mut m = Measure::new(context, Some(tier), None);
    m.previous_scroll = previous_scroll;
    let r = m
        .theme
        .as_ref()
        .and_then(|t| t.expanded_radius)
        .unwrap_or(r);
    let mut out = blank(Size::new(w, h), r.min(w.min(h) * 0.5));
    let background = v.background.as_ref().filter(|v| v.is_background());
    if let Some(layer) = m.root(background, Slot::Background, w) {
        m.draw(&layer, Rect::new(0., 0., w, h), 1., m.ink, &mut out);
        m.seen.clear();
    }
    // 顶行高度只分配纵向空间，左栏宽度仍按档位，避免换页时中栏文字重新换行。
    let inner = (h - 2. * spec.y).max(0.);
    // S 只有顶行，主题给零时按缺省行高排版，仍受内框限制。
    let mut row = metrics
        .header_height
        .filter(|&height| tier != ExpandedSize::S || height > 0.)
        .unwrap_or(spec.row)
        .min(inner);
    if tier == ExpandedSize::S {
        spec.y = (h - row) * 0.5;
    } else if let Some(requested) = v.header_height {
        let mut limit = inner;
        if v.bottom.is_some() {
            // 至少给正文留一个滑块的命中高度；矮屏原本不足时不再挤占。
            limit = (limit - spec.gap - SLIDER_HIT_HEIGHT * ratio).max(spec.row.min(inner));
        }
        // 只有来源侧不足时才缩放业务显式顶行。主题主动选用矮档位时仍按声明的 DIP 排版。
        let scale = (h / desired_height.min(height.min(100.))).min(1.);
        row = (requested * scale).clamp(0., limit);
    }
    let row_gap = if row == 0. {
        0.
    } else {
        spec.gap.min(inner - row)
    };
    let y = spec.y + row + row_gap;
    let bottom_height = (h - spec.y - y).max(0.);
    // 只有分页器位于本行最右侧时，它的右内边距才能抵扣本行的留白。
    let gutter = |edge: Option<&View>| {
        let padding = edge
            .filter(|v| matches!(v.kind, ViewKind::Pager { .. }))
            .map_or(0., |v| v.common.padding.right.max(0.));
        (PAGE_MARKS_WIDTH - x - padding).max(0.)
    };
    let bottom_gutter = gutter(v.bottom.as_ref());
    let grid = v
        .bottom
        .as_ref()
        .and_then(|v| GridLayout::new(v, Size::new(width, bottom_height), bottom_gutter));
    // 页码可能覆盖另一行的控件。分配列宽前补足右侧留白，让测量、绘制和命中共用同一内框。
    let marks = row > 0.
        && [&v.leading, &v.center, &v.trailing]
            .into_iter()
            .flatten()
            .any(has_page_marks)
        || tier != ExpandedSize::S
            && bottom_height > 0.
            && (v.bottom.as_ref().is_some_and(has_page_marks) || grid.is_some_and(|g| g.marks));
    if row > 0. {
        let extra = if marks {
            gutter(v.trailing.as_ref())
        } else {
            0.
        };
        let width = (width - extra).max(0.);
        let gap = metrics
            .column_gap
            .unwrap_or_else(|| 12.0f32.min(spare(width)))
            .min(width * 0.5);
        let room = width - 2. * gap;
        // 内置列宽在窄屏按比例收紧；指定列宽时只受本行剩余空间约束。
        let mut lw = metrics
            .leading_width
            .unwrap_or_else(|| spec.row.min(room * 0.25))
            .min(room);
        if metrics.leading_width.is_none() && v.leading.is_none() {
            lw = lw.min(spare(room));
        }
        let min_trailing = metrics.trailing_min_width.unwrap_or(36.);
        let max_trailing = metrics
            .trailing_max_width
            .unwrap_or_else(|| {
                88.0f32
                    .min(room * 0.5)
                    .max(metrics.trailing_min_width.unwrap_or(0.))
            })
            .min(room - lw);
        let leading = m.root(v.leading.as_ref(), Slot::Leading, lw);
        let center = m.root(v.center.as_ref(), Slot::Center, (room - lw).max(0.));
        let trailing = m.root(v.trailing.as_ref(), Slot::Trailing, max_trailing);
        let tw = match &trailing {
            Some(n) => n.max.width.max(min_trailing),
            None => metrics
                .trailing_min_width
                .unwrap_or_else(|| 36f32.min(spare(room))),
        }
        .min(max_trailing);
        let center_rect = Rect::new(x + lw + gap, spec.y, (room - lw - tw).max(0.), row);
        m.slot(
            leading,
            Rect::new(x, spec.y, lw, row),
            Align::Center,
            &mut out,
        );
        m.slot(center, center_rect, Align::Start, &mut out);
        m.slot(
            trailing,
            Rect::new(w - x - extra - tw, spec.y, tw, row),
            Align::End,
            &mut out,
        );
    }
    if tier != ExpandedSize::S {
        let extra = if marks { bottom_gutter } else { 0. };
        let width = (width - extra).max(0.);
        m.grid = grid;
        let bottom = m.root(v.bottom.as_ref(), Slot::Bottom, width);
        m.slot(
            bottom,
            Rect::new(x, y, width, bottom_height),
            Align::Start,
            &mut out,
        );
    }
    out
}

#[test]
fn bounds_button_includes_the_fractional_edge_but_not_the_gap() {
    let button = Paint::Button(Button {
        bounds: true,
        ..Default::default()
    });
    // 126 DPI 下，像素 (648, 234) 的中心恰好落在三等分后首行的下边界。
    let rect = Rect::new(424., 128., 140., 152. / 3.);
    let scale = 126. / 96.;
    let y = rect.bottom();
    assert_eq!(y, 234.5 / scale);
    for x in [rect.x, 648.5 / scale, rect.right()] {
        let hit = |y| button.control_contains(rect, 0., Point::new(x, y));
        assert!(hit(y.next_down()));
        assert!(hit(y));
        assert!(!hit(y.next_up()));
    }
}
