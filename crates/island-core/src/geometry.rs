//! SDF geometry in screen DIP. A level set of the specified rounded rectangle is the
//! Minkowski sum of its inner rectangle and an L-n ball (or an inset rectangle below -r).
pub use crate::view::Rect;
use crate::{activity::Placement, view::Size};

pub const TOP_MARGIN: f32 = 8.0;
pub(crate) const MIN_COMPACT: Size = Size::new(168., 34.);
pub(crate) const DROP_MARGIN: f32 = 16.;
pub(crate) const BRIDGE_GAP: f32 = 6.5;
pub(crate) const SWITCH_MARGIN: f32 = 8.;
pub const BLEED: f32 = 48.0;

// 两端物理坐标各自舍入到 f32 DIP，差值最多偏一个坐标末位。
pub(crate) fn rounding_error(a: f32, b: f32) -> f32 {
    let magnitude = a.abs().max(b.abs());
    magnitude.next_up() - magnitude
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Blob {
    pub width: f32,
    pub height: f32,
    pub radius: f32,
    pub exponent: f32,
}

impl Blob {
    /// Raw SDF used by the shader. Both coordinates are relative to the Blob center.
    pub fn sdf_distance(&self, x: f32, y: f32) -> f32 {
        if !x.is_finite() || !y.is_finite() {
            return f32::INFINITY;
        }
        let qx = x.abs() - (self.width * 0.5 - self.radius);
        let qy = y.abs() - (self.height * 0.5 - self.radius);
        let distance = if qx <= 0.0 || qy <= 0.0 {
            qx.max(qy)
        } else if self.exponent == 2.0 {
            qx.hypot(qy)
        } else {
            // 和着色器一样先归一化，避免高次幂在大轮廓上溢出。
            let m = qx.max(qy);
            m * (1. + (qx.min(qy) / m).powf(self.exponent)).powf(self.exponent.recip())
        };
        distance - self.radius
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}
impl Point {
    // 换向时把抓取偏移收进新轮廓，避免用长边的偏移把短边推离指针。
    pub(crate) fn dragged_center(self, grab: Point, size: Size) -> Self {
        let offset = |v: f32, span: f32| v.clamp(-span * 0.5, span * 0.5);
        Self::new(
            self.x - offset(grab.x, size.width),
            self.y - offset(grab.y, size.height),
        )
    }

    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
    pub fn distance(self, other: Self) -> f32 {
        (self.x - other.x).hypot(self.y - other.y)
    }
}

/// 主题持有归一化顶点；帧快照和输入区缓存只共享这份不可变数据。
#[derive(Clone, Debug)]
pub struct Polygon(std::sync::Arc<[Point]>);

impl PartialEq for Polygon {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

impl Polygon {
    pub fn new(mut points: Vec<Point>) -> Option<Self> {
        let unit = 0. ..=1.;
        if points
            .iter()
            .any(|p| !unit.contains(&p.x) || !unit.contains(&p.y))
        {
            return None;
        }
        points.dedup();
        if points.first() == points.last() {
            points.pop();
        }
        let [a, b, rest @ ..] = points.as_slice() else {
            return None;
        };
        // 自交多边形的有向面积可以为零，按是否存在非共线点判断退化。
        if rest
            .iter()
            .all(|p| (b.x - a.x) * (p.y - a.y) == (b.y - a.y) * (p.x - a.x))
        {
            return None;
        }
        Some(Self(points.into()))
    }

    pub fn points(&self) -> &[Point] {
        &self.0
    }

    pub fn sdf(&self, c: Contour, p: Point) -> f32 {
        if !p.x.is_finite() || !p.y.is_finite() {
            return f32::INFINITY;
        }
        // 先缩放再算线段距离，非等比伸缩时仍与像素着色器、液桥同量纲。
        let local = |v: Point| Point::new((v.x - 0.5) * c.blob.width, (v.y - 0.5) * c.blob.height);
        let p = Point::new(p.x - c.center.x, p.y - c.center.y);
        let mut a = local(self.0[self.0.len() - 1]);
        let mut nearest = f32::INFINITY;
        let mut inside = false;
        for &v in self.points() {
            let b = local(v);
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let (x, y) = (p.x - a.x, p.y - a.y);
            let cross = dx * y - dy * x;
            // 水平射线按奇偶填充。半开区间只计一次公共顶点，边界距离为零。
            if (a.y > p.y) != (b.y > p.y) && cross * dy > 0. {
                inside = !inside;
            }
            let along = x * dx + y * dy;
            let len2 = dx * dx + dy * dy;
            let d2 = if along <= 0. {
                x * x + y * y
            } else if along >= len2 {
                let (x, y) = (p.x - b.x, p.y - b.y);
                x * x + y * y
            } else {
                cross * cross / len2
            };
            nearest = nearest.min(d2);
            a = b;
        }
        let distance = nearest.sqrt();
        if inside { -distance } else { distance }
    }
}

impl Rect {
    pub(crate) fn capsule_radius(self) -> f32 {
        self.width.min(self.height) * 0.5
    }

    pub fn midpoint(self) -> Point {
        let (x, y) = self.center();
        Point::new(x, y)
    }
    pub fn around(center: Point, size: Size) -> Self {
        Self::new(
            center.x - size.width * 0.5,
            center.y - size.height * 0.5,
            size.width,
            size.height,
        )
    }
    pub fn outset(self, d: f32) -> Self {
        Self::new(
            self.x - d,
            self.y - d,
            self.width + 2. * d,
            self.height + 2. * d,
        )
    }
    pub fn intersection(self, other: Self) -> Self {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        Self::new(
            x,
            y,
            (self.right().min(other.right()) - x).max(0.),
            (self.bottom().min(other.bottom()) - y).max(0.),
        )
    }
    pub fn union(self, other: Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Self::new(
            x,
            y,
            self.right().max(other.right()) - x,
            self.bottom().max(other.bottom()) - y,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub monitor: Rect,
    pub work: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockEdge {
    Top,
    Bottom,
    Left,
    Right,
}

impl DockEdge {
    pub fn vertical(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Top, Self::Bottom, Self::Left, Self::Right]
            .into_iter()
            .find(|edge| edge.name() == s)
    }

    pub(crate) fn along(self, p: Point) -> f32 {
        if self.vertical() { p.y } else { p.x }
    }

    // 用未吸附的抓取点判断，避免换向后胶囊长边变化导致反复进出。角落换边留 8 DIP 回差。
    pub(crate) fn snap(work: Rect, p: Point, previous: Option<Self>) -> Option<Self> {
        let distance = |edge| match edge {
            Self::Top => p.y - work.y,
            Self::Bottom => work.bottom() - p.y,
            Self::Left => p.x - work.x,
            Self::Right => work.right() - p.x,
        };
        let mut edge = Self::Top;
        for next in [Self::Bottom, Self::Left, Self::Right] {
            if distance(next) < distance(edge) {
                edge = next;
            }
        }
        if let Some(old) = previous
            && distance(old) <= 40.
            && (distance(old) <= distance(edge) + SWITCH_MARGIN || distance(edge) > 24.)
        {
            return Some(old);
        }
        (distance(edge) <= 24.).then_some(edge)
    }

    pub(crate) fn place(self, viewport: Viewport, center: Point, size: Size) -> Rect {
        let work = viewport.work;
        let mut r = Rect::around(center, size);
        match self {
            Self::Top => r.y = work.y + TOP_MARGIN,
            Self::Bottom => r.y = work.bottom() - TOP_MARGIN - size.height,
            Self::Left => r.x = work.x + TOP_MARGIN,
            Self::Right => r.x = work.right() - TOP_MARGIN - size.width,
        }
        viewport.fit_rect(r.x, r.y, size)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DockPosition {
    TopLeft,
    #[default]
    TopCenter,
    TopRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
    LeftCenter,
    RightCenter,
    /// 胶囊中心在工作区主轴上的万分比，换屏、改变缩放后仍按原比例定位。
    Custom {
        edge: DockEdge,
        offset: u16,
    },
    TaskbarLeft,
    TaskbarRight,
    /// 自由停放时同时保留胶囊中心在工作区内的横纵万分比。
    Free {
        x: u16,
        y: u16,
    },
}

/// 底部任务栏与两段实测空隙，均为所在显示器的桌面 DIP 坐标。
#[derive(Clone, Debug, PartialEq)]
pub struct Taskbar {
    pub bounds: Rect,
    pub left: std::ops::Range<f32>,
    pub right: std::ops::Range<f32>,
}

impl Taskbar {
    pub(crate) fn slot(&self, position: DockPosition, minimum: Size) -> Option<Rect> {
        let gap = match position {
            DockPosition::TaskbarLeft => &self.left,
            DockPosition::TaskbarRight => &self.right,
            _ => return None,
        };
        // 两端各留 8 DIP，剩余实测宽度全部用于排版和悬停。
        let start = gap.start.max(self.bounds.x);
        let end = gap.end.min(self.bounds.right());
        // 混合缩放的副屏坐标相减可能损失最后一位，恰好够宽的空隙仍应可用。
        let width = end - start - 2. * TOP_MARGIN;
        if width <= 0.
            || self.bounds.height <= 0.
            || end - start + rounding_error(start, end) < minimum.width
            || self.bounds.height + rounding_error(self.bounds.y, self.bounds.bottom())
                < minimum.height
        {
            return None;
        }
        Some(Rect::new(
            start + TOP_MARGIN,
            self.bounds.y,
            width,
            self.bounds.height,
        ))
    }
}

impl Placement {
    pub(crate) fn taskbar_side(self) -> Option<DockPosition> {
        self.taskbar.then_some(if self.fx == 0. {
            DockPosition::TaskbarLeft
        } else {
            DockPosition::TaskbarRight
        })
    }
}

impl DockPosition {
    pub(crate) fn in_slot(self, slot: Rect, size: Size) -> Rect {
        let x = if self == Self::TaskbarLeft {
            slot.x
        } else {
            slot.right() - size.width
        };
        let y = slot.midpoint().y - size.height * 0.5;
        Rect::new(x, y, size.width, size.height)
    }

    pub fn taskbar(self) -> bool {
        matches!(self, Self::TaskbarLeft | Self::TaskbarRight)
    }

    pub(crate) fn switches_taskbar(self, next: Self) -> bool {
        self != next && (self.taskbar() || next.taskbar())
    }

    /// Dock 与脱离 Blob 共用工作区比例，贴边时垂直于边的坐标取端点。
    pub fn placement(self) -> Placement {
        use DockEdge::*;
        let unit = |n: u16| f32::from(n) / 10000.;
        let (edge, offset) = match self {
            Self::TopLeft => (Top, 0.),
            Self::TopCenter => (Top, 0.5),
            Self::TopRight => (Top, 1.),
            Self::BottomLeft => (Bottom, 0.),
            Self::BottomCenter => (Bottom, 0.5),
            Self::BottomRight => (Bottom, 1.),
            Self::LeftCenter => (Left, 0.5),
            Self::RightCenter => (Right, 0.5),
            Self::Custom { edge, offset } => (edge, unit(offset)),
            Self::TaskbarLeft => return Placement::on_taskbar(None, 0.),
            Self::TaskbarRight => return Placement::on_taskbar(None, 1.),
            Self::Free { x, y } => return Placement::clamped(unit(x), unit(y)),
        };
        let (fx, fy) = match edge {
            Top => (offset, 0.),
            Bottom => (offset, 1.),
            Left => (0., offset),
            Right => (1., offset),
        };
        Placement {
            edge: Some(edge),
            ..Placement::clamped(fx, fy)
        }
    }

    pub(crate) fn raster_x(self, viewport: Viewport, contour: Contour, slot: Option<Rect>) -> f32 {
        let r = contour.rect();
        // 自定义中心被工作区钳制时，也和左右预设一样从固定端生长。
        let fraction = self.placement().fx;
        let margin = TOP_MARGIN + r.width * 0.5;
        let (edge, end) = if fraction < 0.5 && fraction * viewport.work.width <= margin {
            (r.x, slot.map_or(viewport.work.x + TOP_MARGIN, |s| s.x))
        } else if fraction > 0.5 && (1. - fraction) * viewport.work.width <= margin {
            (
                r.right(),
                slot.map_or(viewport.work.right() - TOP_MARGIN, Rect::right),
            )
        } else {
            return contour.center.x;
        };
        // 分数宽度从中心反算会跨过半像素。贴边时直接用槽位或工作区边界，移动中仍跟随轮廓。
        if (edge - end).abs() < crate::SpringLimits::DIP.displacement {
            end
        } else {
            edge
        }
    }

    pub(crate) fn rect(self, viewport: Viewport, size: Size) -> Rect {
        let rect = Rect::around(viewport.restore(self.placement()), size);
        viewport.fit_rect(rect.x, rect.y, size)
    }
}

impl Viewport {
    /// 每屏独占一段逻辑横轴。偏心拖动时簇中心可能越过屏幕边缘，投影与裁剪仍须选同一屏。
    pub fn nearest_x<T>(screens: &[T], x: f32, view: impl Fn(&T) -> Self) -> Option<&T> {
        let distance = |screen: &T| {
            let r = view(screen).monitor;
            (r.x - x).max(x - r.right()).max(0.)
        };
        screens
            .iter()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
    }

    /// 底部保留带在 UIA 空隙不可用时仍属于系统。
    pub fn taskbar_top(self) -> Option<f32> {
        let y = self.work.bottom();
        (y < self.monitor.bottom()).then_some(y)
    }

    pub fn dock(self) -> Point {
        self.dock_zone().midpoint()
    }
    pub fn dock_limit(self) -> f32 {
        (self.work.width - 288.)
            .max(320.)
            .min((self.work.width - 64.).max(MIN_COMPACT.width))
    }
    pub fn detached_limit(self) -> f32 {
        (self.work.width - 96.)
            .max(240.)
            .min((self.work.width - 16.).max(MIN_COMPACT.width))
    }
    /// Minimum attraction zone while the Dock is Idle or hidden.
    pub fn dock_zone(self) -> Rect {
        DockPosition::default()
            .rect(self, MIN_COMPACT)
            .outset(DROP_MARGIN)
    }
    pub fn placement(self, p: Point) -> Placement {
        Placement::clamped(
            (p.x - self.work.x) / self.work.width.max(f32::MIN_POSITIVE),
            (p.y - self.work.y) / self.work.height.max(f32::MIN_POSITIVE),
        )
    }
    pub(crate) fn dock_position(self, center: Point, edge: Option<DockEdge>) -> DockPosition {
        let p = self.placement(center);
        let [x, y] = [p.fx, p.fy].map(|v| (v * 10000.).round() as u16);
        match edge {
            Some(edge) => DockPosition::Custom {
                edge,
                offset: if edge.vertical() { y } else { x },
            },
            None => DockPosition::Free { x, y },
        }
    }
    pub fn restore(self, p: Placement) -> Point {
        Point::new(
            self.work.x + self.work.width * p.fx.clamp(0., 1.),
            self.work.y + self.work.height * p.fy.clamp(0., 1.),
        )
    }

    pub(crate) fn parked(self, p: Placement, size: Size) -> Point {
        let center = self.restore(p);
        p.edge
            .map_or(center, |edge| edge.place(self, center, size).midpoint())
    }

    // 沿锚点主轴至少重叠一个端盖直径，以便液桥连续。
    fn align_attachment(start: f32, span: f32, center: f32, length: f32, diameter: f32) -> f32 {
        let overlap = diameter.min(span).min(length);
        (center - length * 0.5).clamp(start - (length - overlap), start + (span - overlap))
    }

    // 侧边只改变附着方向，展开体和更多行内部仍按正常阅读方向布局。
    pub(crate) fn side_rect(
        self,
        anchor: Rect,
        cy: f32,
        size: Size,
        left: bool,
        absorbed: bool,
        gap: f32,
    ) -> Rect {
        let x = match (left, absorbed) {
            (true, true) => anchor.x,
            (false, true) => anchor.right() - size.width,
            (true, false) => anchor.right() + gap,
            (false, false) => anchor.x - gap - size.width,
        };
        let y = Self::align_attachment(anchor.y, anchor.height, cy, size.height, anchor.width);
        self.fit_rect(x, y, size)
    }

    pub fn attached_rect(self, anchor: Rect, cx: f32, size: Size, absorbed: bool) -> Rect {
        self.attached_rect_with_gap(anchor, cx, size, absorbed, 6.)
    }

    pub(crate) fn attached_rect_with_gap(
        self,
        anchor: Rect,
        cx: f32,
        size: Size,
        absorbed: bool,
        gap: f32,
    ) -> Rect {
        let x = Self::align_attachment(anchor.x, anchor.width, cx, size.width, anchor.height);
        if anchor.y >= self.work.bottom() {
            // 任务栏内的锚点已留出液桥间距，正文贴工作区下沿，不能再多扣 8 DIP。
            let mut rect = self.fit_rect(x, self.work.bottom(), size);
            rect.y = (self.work.bottom().min(anchor.y - gap) - size.height).max(self.work.y);
            return rect;
        }
        // 净距大于整屏余量时先压缩间隔，避免顶边锚点错误翻面后被展开体覆盖。
        let room = self.work.height - 2. * TOP_MARGIN - anchor.height - size.height;
        let gap = gap.min(room.max(0.));
        let below = anchor.bottom() + gap;
        let y = if absorbed {
            anchor.y
        } else if below + size.height > self.work.bottom() - 8. {
            anchor.y - gap - size.height
        } else {
            below
        };
        let mut rect = self.fit_rect(x, y, size);
        if anchor.y < self.work.y + TOP_MARGIN && y + size.height <= self.work.bottom() - 8. {
            rect.y = y.max(self.monitor.y);
        }
        rect
    }

    pub(crate) fn fit_rect(self, x: f32, y: f32, size: Size) -> Rect {
        fn axis(start: f32, length: f32, size: f32, at: f32) -> f32 {
            // 分数 DPI 下先求余量再加原点，铺满时两端不会因舍入而倒置。
            let free = length - size;
            if free >= 16. {
                at.clamp(start + 8., start + (free - 8.))
            } else {
                start + free * 0.5
            }
        }
        Rect::new(
            axis(self.work.x, self.work.width, size.width, x),
            axis(self.work.y, self.work.height, size.height, y),
            size.width,
            size.height,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contour {
    pub center: Point,
    pub blob: Blob,
    /// 小黑条沿短轴压平：负值为上或左，正值为下或右。
    pub flat_edge: f32,
}
impl Contour {
    pub fn new(rect: Rect, radius: f32, exponent: f32) -> Self {
        Self {
            center: rect.midpoint(),
            flat_edge: 0.,
            blob: Blob {
                width: rect.width,
                height: rect.height,
                radius: radius.clamp(0., rect.capsule_radius()),
                exponent,
            },
        }
    }
    pub fn rect(self) -> Rect {
        Rect::around(self.center, Size::new(self.blob.width, self.blob.height))
    }
    fn shape_at(self, p: Point) -> Blob {
        let mut shape = self.blob;
        let normal = if shape.width < shape.height {
            p.x - self.center.x
        } else {
            p.y - self.center.y
        };
        if normal * self.flat_edge > 0. {
            shape.radius *= 1. - self.flat_edge.abs();
        }
        shape
    }
    pub fn sdf(self, p: Point) -> f32 {
        self.shape_at(p)
            .sdf_distance(p.x - self.center.x, p.y - self.center.y)
    }
    /// 墨迹矩形最远角的距离。贴边时两侧圆角不同，须检查四个角。
    pub(crate) fn ink_distance(self, ink: Rect) -> f32 {
        let dx = (ink.x - self.center.x)
            .abs()
            .max((ink.right() - self.center.x).abs());
        if self.flat_edge != 0. {
            let distance = |y| {
                self.sdf(Point::new(ink.x, y))
                    .max(self.sdf(Point::new(ink.right(), y)))
            };
            return distance(ink.y).max(distance(ink.bottom()));
        }
        let dy = (ink.y - self.center.y)
            .abs()
            .max((ink.bottom() - self.center.y).abs());
        self.blob.sdf_distance(dx, dy)
    }
}

pub fn smooth_min(a: f32, b: f32, k: f32) -> f32 {
    let h = (k - (a - b).abs()).max(0.) / k.max(1e-4);
    a.min(b) - 0.25 * h * h * k.max(0.)
}
pub(crate) fn smoothstep(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}
pub fn k_meta(g: f32) -> f32 {
    14. * smoothstep(9.5, 6., g)
}
pub fn k_attach(g: f32) -> f32 {
    20. * smoothstep(-24., -8., g)
}
pub fn stretch(g: f32, connected: &mut bool) -> f32 {
    if *connected {
        *connected = g < 12.;
    } else {
        *connected = g <= BRIDGE_GAP;
    }
    if *connected {
        24. * smoothstep(-24., -8., g)
    } else {
        k_meta(g)
    }
}

/// 2 * min_p max(d_a(p), d_b(p)), including containment. For capsule pairs the
/// midpoint level follows directly from the distance between the two spine segments.
pub fn contour_gap(a: Contour, b: Contour) -> f32 {
    let dx = f64::from((a.center.x - b.center.x).abs());
    let dy = f64::from((a.center.y - b.center.y).abs());
    let shape = |s: Blob| {
        (
            f64::from(s.width) * 0.5,
            f64::from(s.height) * 0.5,
            f64::from(s.radius),
            f64::from(s.exponent),
        )
    };
    let (ax, ay, ar, an) = shape(a.shape_at(b.center));
    let (bx, by, br, bn) = shape(b.shape_at(a.center));
    let floor = -ax.min(ay).min(bx.min(by));
    let x = dx - (ax - ar + bx - br);
    let y = dy - (ay - ar + by - br);
    // Intersection of the two axis projections is sufficient when the inner
    // rectangles overlap on the other axis, even during deep containment.
    let projected = (dx - ax - bx).max(dy - ay - by).max(2. * floor);
    let inner = |half: f64, r: f64, t: f64| half - r + (r + t).min(0.);
    let t = projected * 0.5;
    if dx <= inner(ax, ar, t) + inner(bx, br, t) || dy <= inner(ay, ar, t) + inner(by, br, t) {
        return projected as f32;
    }
    if an == bn {
        let (x, y) = (x.max(0.), y.max(0.));
        let norm = if an == 2. {
            x.hypot(y)
        } else {
            let m = x.max(y);
            m * (1. + (x.min(y) / m).powf(an)).powf(1. / an)
        };
        let g = (norm - ar - br).max(2. * floor);
        if g * 0.5 >= -ar.min(br) {
            return g as f32;
        }
    }

    // At level t, intersect two inner rectangles dilated by balls of radii r+t.
    // For unlike exponents, the upper boundary of the sum is the maximum of
    // y_a(u)+y_b(x-u). Its derivative decreases monotonically on the feasible interval.
    let intersects = |t: f64| {
        let x = (dx - inner(ax, ar, t) - inner(bx, br, t)).max(0.);
        let y = (dy - inner(ay, ar, t) - inner(by, br, t)).max(0.);
        let (ra, rb) = ((ar + t).max(0.), (br + t).max(0.));
        if x > ra + rb || y > ra + rb {
            return false;
        }
        if x == 0. || y == 0. {
            return true;
        }
        let ordinate = |r: f64, n: f64, u: f64| {
            if r == 0. {
                0.
            } else {
                r * (1. - (u / r).powf(n)).max(0.).powf(1. / n)
            }
        };
        let mut lo = (x - rb).max(0.);
        let mut hi = x.min(ra);
        for _ in 0..40 {
            let u = (lo + hi) * 0.5;
            let a = ordinate(ra, an, u);
            let b = ordinate(rb, bn, x - u);
            if a + b >= y {
                return true;
            }
            if (u / a).powf(an - 1.) > ((x - u) / b).powf(bn - 1.) {
                hi = u;
            } else {
                lo = u;
            }
        }
        let u = (lo + hi) * 0.5;
        ordinate(ra, an, u) + ordinate(rb, bn, x - u) >= y
    };
    let mut lo = floor;
    let mut hi = if an < 2. || bn < 2. {
        dx + dy
    } else {
        dx.hypot(dy)
    };
    for _ in 0..48 {
        let mid = (hi + lo) * 0.5;
        if intersects(mid) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    (2. * hi) as f32
}

pub fn bucket_pixels(dip: f32, dpi_scale: f32) -> u32 {
    ((dip.max(0.) * dpi_scale).ceil() as u32)
        .div_ceil(64)
        .saturating_mul(64)
}
