use super::{Layers, created, finish_draw};
use crate::native::Projection;
use island_core::{
    Stage, TextMeasurer,
    arbiter::Owner,
    geometry::bucket_pixels,
    scene::{BlobId, Cluster, FocusRing, Frame, MAX_CLUSTER_BLOBS, SceneBlob},
    theme::palette::Usage,
    view::Rect,
};
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::{E_INVALIDARG, POINT, RECT},
        Graphics::{
            Direct2D::{Common::D2D_RECT_F, ID2D1DeviceContext},
            Direct3D11::*,
            DirectComposition::*,
            Dxgi::{Common::*, *},
        },
    },
    core::{Interface, Result},
};

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Blob {
    center: [f32; 2],
    half: [f32; 2],
    radius: f32,
    exponent: f32,
    opacity: f32,
    pub group: u32,
    stroke: [f32; 4],
    bottom: f32,
    key: [f32; 3],
    contact: [f32; 3],
    pub background: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq)]
struct Edge {
    a: u32,
    b: u32,
    k: f32,
    group: u32,
}
// Matches the raster passes in island.hlsl.
#[repr(u32)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Pass {
    #[default]
    Cluster = 0,
    FocusRing = 1,
    Menu = 2,
}

#[repr(C, align(16))]
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Constants {
    count: u32,
    pub groups: u32,
    links: u32,
    pub pass: Pass,
    pub layers: u32,
    focus_width: f32,
    flat_slot: u32,
    flat_edge: f32,
    pub blobs: [Blob; MAX_CLUSTER_BLOBS],
    edges: [Edge; MAX_CLUSTER_BLOBS - 1],
    pub theme: ThemeInputs,
}
const _: () = {
    // Scene 只在末尾追加整组 16 字节，旧主题字节码仍按原偏移读取。
    let prefix = 32 + 8 * 80 + 7 * 16 + 80 + 8 * 48 + 32;
    assert!(std::mem::offset_of!(Constants, theme.alert_mask) == prefix);
    assert!(std::mem::offset_of!(Constants, theme.expanded_shape_mask) == prefix + 4);
    assert!(size_of::<Constants>() == prefix + 16);
};

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct ThemeInputs {
    time: f32,
    scale: f32,
    pointer: [f32; 2],
    expanded: u32,
    pointer_present: u32,
    reduced: u32,
    transient: u32,
    hovered: u32,
    pressed: u32,
    dragging: u32,
    retiring: u32,
    menu: u32,
    navigating: u32,
    editing: u32,
    pub revision: u32,
    pub size: [f32; 2],
    pub origin: [f32; 2],
    motion: [[f32; 4]; MAX_CLUSTER_BLOBS],
    velocity: [[f32; 4]; MAX_CLUSTER_BLOBS],
    taskbar_px: [[f32; 4]; MAX_CLUSTER_BLOBS],
    base: [f32; 4],
    light: u32,
    high_contrast: u32,
    reduce_transparency: u32,
    has_palette: u32,
    alert_mask: u32,
    expanded_shape_mask: u32,
    padding: [u32; 2],
}

impl ThemeInputs {
    pub fn finish(&mut self, surface: &Surface, revision: u32) {
        self.revision = revision;
        self.size = [surface.size.0 as f32, surface.size.1 as f32];
        self.origin = surface.offset.expect("已放置表面").into();
    }

    pub fn new(stage: &Stage<impl TextMeasurer>, scale: f32, offset: (f32, f32)) -> Self {
        let Some(theme) = stage.theme() else {
            return Self::default();
        };
        // 内置合成同样需要色板；没有自定义程序时，不让指针、时间等输入触发重绘。
        let base = theme.base();
        let appearance = Self {
            base: [base.r, base.g, base.b, 255].map(|v| f32::from(v) / 255.),
            light: theme.is_light().into(),
            high_contrast: theme.high_contrast.into(),
            reduce_transparency: theme.reduce_transparency.into(),
            has_palette: theme.palette.is_some().into(),
            ..Default::default()
        };
        if theme.shader.is_none() {
            return appearance;
        }
        let (time, pointer, reduced) = stage.theme_inputs();
        Self {
            time,
            scale,
            pointer: pointer.map_or([0.; 2], |p| {
                [p.x - offset.0 / scale, p.y - offset.1 / scale]
            }),
            pointer_present: pointer.is_some().into(),
            reduced: reduced.into(),
            transient: stage.is_transient().into(),
            menu: stage.menu_open().into(),
            navigating: stage.navigating().into(),
            editing: stage.editing().into(),
            ..appearance
        }
    }
}

impl Constants {
    pub fn from_cluster(
        frame: &Frame,
        c: &Cluster,
        scale: f32,
        offset: (f32, f32),
        stage: &Stage<impl TextMeasurer>,
    ) -> Self {
        let mut result = Self {
            count: c.blobs().len() as u32,
            theme: ThemeInputs::new(stage, scale, offset),
            ..Default::default()
        };
        // An explicit edge joins the silhouettes even when its smoothing width is zero.
        // Name each connected component by its highest Z slot, in paint order.
        let mut roots = std::array::from_fn::<_, MAX_CLUSTER_BLOBS, _>(|i| i);
        for e in c.folds() {
            let (a, b) = (roots[e.a as usize], roots[e.b as usize]);
            for r in &mut roots {
                if *r == a || *r == b {
                    *r = a.max(b);
                }
            }
        }
        for i in 0..c.blobs().len() {
            if roots[i] != i {
                continue;
            }
            for (j, &root) in roots.iter().enumerate() {
                if root == i {
                    result.blobs[j].group = result.groups;
                }
            }
            result.groups += 1;
        }
        result.layers = result.groups;
        let theme = stage.theme().map(AsRef::as_ref);
        let shader = theme.is_some_and(|t| t.shader.is_some());
        let palette = theme.filter(|t| t.palette.is_some());
        for (slot, &i) in c.blobs().iter().enumerate() {
            let b = &frame.blobs[i];
            // 纯色板无需为不可见的装饰分配切片；自定义合成和后处理仍可直接采样背景。
            let has_background = (palette.is_none() || shader) && stage.has_background(&b.id);
            let background = if has_background { result.layers } else { 0 };
            result.layers += u32::from(has_background);
            let contour = b.contour;
            let shape = contour.blob;
            // 每簇至多一个 Dock，复用常量缓冲的两个空位即可。
            if contour.flat_edge != 0. {
                result.flat_slot = slot as u32;
                result.flat_edge = contour.flat_edge;
            }
            let half = [shape.width * scale * 0.5, shape.height * scale * 0.5];
            let (x, top) = raster_anchor(b, scale, c.raster_stable);
            let center = [x - offset.0, top - offset.1 + half[1]];
            let shadow =
                |s: island_core::scene::Shadow| [s.offset_y * scale, s.sigma * scale, s.opacity];
            let stroke = b.stroke.resolve(palette, Usage::Stroke);
            let alpha = f32::from(stroke.a) / 255.;
            result.blobs[slot] = Blob {
                center,
                half,
                radius: shape.radius * scale,
                exponent: shape.exponent,
                opacity: b.opacity,
                group: result.blobs[slot].group,
                stroke: [
                    f32::from(stroke.r) / 255.,
                    f32::from(stroke.g) / 255.,
                    f32::from(stroke.b) / 255.,
                    b.stroke_alpha.0 * alpha,
                ],
                bottom: b.stroke_alpha.1 * alpha,
                key: shadow(b.shadows.key),
                contact: shadow(b.shadows.contact),
                background,
            };
        }
        if shader {
            let t = &mut result.theme;
            for (slot, &i) in c.blobs().iter().enumerate() {
                let b = &frame.blobs[i];
                let state = stage.theme_motion(b.id);
                t.expanded |= u32::from(matches!(b.id, BlobId::Expanded(_))) << slot;
                t.alert_mask |= u32::from(matches!(b.owner, Some(Owner::Alert(_)))) << slot;
                t.expanded_shape_mask |= u32::from(b.uses_expanded_shape) << slot;
                t.hovered |= u32::from(state.hovered) << slot;
                t.pressed |= u32::from(state.pressed) << slot;
                t.dragging |= u32::from(state.dragging) << slot;
                t.retiring |= u32::from(state.retiring) << slot;
                t.motion[slot] = [
                    state.scale,
                    state.outline,
                    state.reveal,
                    state.expansion_time,
                ];
                t.velocity[slot] = state.velocity;
            }
        }
        for (slot, e) in result.edges.iter_mut().zip(c.folds()) {
            result.links += 1;
            *slot = Edge {
                a: e.a.into(),
                b: e.b.into(),
                k: e.k * scale,
                group: result.blobs[e.a as usize].group,
            };
        }
        result
    }

    pub fn focus(ring: &FocusRing, scale: f32, origin: (f32, f32)) -> Self {
        let c = ring.contour;
        let ink = ring.color;
        let mut result = Self {
            pass: Pass::FocusRing,
            focus_width: ring.width * scale,
            ..Default::default()
        };
        result.blobs[0] = Blob {
            center: [c.center.x * scale - origin.0, c.center.y * scale - origin.1],
            half: [c.blob.width * scale * 0.5, c.blob.height * scale * 0.5],
            radius: c.blob.radius * scale,
            exponent: c.blob.exponent,
            stroke: [ink.r, ink.g, ink.b, ink.a].map(|v| f32::from(v) / 255.),
            opacity: ring.opacity,
            ..Default::default()
        };
        result
    }

    pub fn menu(opacity: f32) -> Self {
        let mut result = Self {
            pass: Pass::Menu,
            groups: 1,
            layers: 1,
            ..Default::default()
        };
        result.blobs[0].opacity = opacity;
        result
    }

    // Float cancellation from (world - visual origin) can change the final
    // mantissa bits on a rigid translation. Compare only local centers with tolerance.
    pub fn same_raster(mut self, other: &Self) -> bool {
        // 时间和指针只影响最后一次合成，不改变 Direct2D 离屏纹理。
        self.theme = other.theme;
        for (a, b) in self.blobs.iter_mut().zip(&other.blobs) {
            if (a.center[0] - b.center[0]).abs() > 0.001
                || (a.center[1] - b.center[1]).abs() > 0.001
            {
                return false;
            }
            a.center = b.center;
        }
        self == *other
    }
}

#[test]
fn alert_mask_distinguishes_peek_and_expanded_alerts_from_activities() {
    use island_core::{
        activity::{
            InterruptionLevel::{Banner, Peek, Prominent},
            Presentation::Compact,
        },
        layout::Monospace,
        prefs::PreviewResponse,
        stage::preview,
        theme::Theme,
    };

    let sample = PreviewResponse {
        views: Default::default(),
        accent: None,
    };
    let theme = Some(
        Theme {
            shader: Some([0].into()),
            ..Default::default()
        }
        .into(),
    );
    for level in [None, Some(Peek), Some(Banner), Some(Prominent)] {
        let stage =
            preview::settled_with_theme(&sample, Compact, level, Monospace, theme.clone()).unwrap();
        let f = stage.frame();
        let inputs = Constants::from_cluster(f, &f.clusters[0], 1., (0., 0.), &stage).theme;
        match level {
            None => assert_eq!(inputs.alert_mask, 0),
            Some(Peek) => assert_eq!((inputs.alert_mask, inputs.expanded), (1, 0)),
            Some(_) => assert!(inputs.alert_mask != 0 && inputs.alert_mask == inputs.expanded),
        }
    }
}

pub(super) struct Buffers {
    pub back: ID3D11Texture2D,
    pub output: ID3D11RenderTargetView,
    pub layers: Option<Layers>,
    pub targets: super::passes::Targets,
    #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
    pub readback: Option<ID3D11Texture2D>,
}

impl Buffers {
    pub fn content_layers(&self) -> &Layers {
        self.layers
            .as_ref()
            .expect("content pass has at least one D2D layer")
    }
}

pub(super) fn staging(
    device: &ID3D11Device,
    mut desc: D3D11_TEXTURE2D_DESC,
) -> Result<ID3D11Texture2D> {
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    desc.MiscFlags = 0;
    // SAFETY: 保留源纹理的尺寸、格式与子资源数，副本只供 CPU 读取。
    unsafe { created(|out| device.CreateTexture2D(&desc, None, Some(out))) }
}

pub(super) struct Surface {
    pub visual: IDCompositionVisual,
    pub chain: IDXGISwapChain1,
    pub snapshot: bool,
    pub pinned: bool,
    pub size: (u32, u32),
    pub offset: Option<(f32, f32)>,
    pub projection: Projection,
    pub members: Vec<BlobId>,
    pub revisions: [u64; MAX_CLUSTER_BLOBS],
    pub last: Option<Constants>,
    pub taskbar: Option<TaskbarClip>,
    pub has_overlay: bool,
    pub buffers: Option<Buffers>,
    #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
    pub presents: u64,
}

// 同屏的两侧胶囊在拖动时可能属于同一簇。以交换链原点换算空隙，保留中间的系统按钮。
#[derive(Default, PartialEq)]
pub(super) struct TaskbarClip {
    rects: [RECT; MAX_CLUSTER_BLOBS + 3],
    count: usize,
}

impl TaskbarClip {
    pub fn new(
        top: Option<f32>,
        slots: impl Iterator<Item = Option<Rect>>,
        scale: f32,
        origin: (f32, f32),
        size: (u32, u32),
        inputs: &mut ThemeInputs,
    ) -> Option<Self> {
        let (w, h) = (size.0 as i32, size.1 as i32);
        let x = |v: f32| (v * scale - origin.0).round();
        let y = |v: f32| (v * scale - origin.1).round();
        let top = (y(top?) as i32).clamp(0, h);
        let mut bottom = h;
        let mut gaps = [(0, 0); MAX_CLUSTER_BLOBS];
        let mut n = 0;
        let mut in_work_area = false;
        for (i, slot) in slots.enumerate() {
            if let Some(r) = slot {
                // 同屏左右槽共用任务栏上下边。渐隐和最终裁切都以真实交换链原点为准。
                let (left, right) = (x(r.x), x(r.right()));
                inputs.taskbar_px[i] = [left, y(r.y), right, y(r.bottom())];
                gaps[n] = ((left as i32).clamp(0, w), (right as i32).clamp(0, w));
                bottom = (y(r.bottom()) as i32).clamp(top, h);
                n += 1;
            } else {
                in_work_area = true;
            }
        }
        if top == h && in_work_area {
            return None;
        }
        gaps[..n].sort_unstable();
        let mut result = Self::default();
        let mut clear = |left, top, right, bottom| {
            if left < right && top < bottom {
                result.rects[result.count] = RECT {
                    left,
                    top,
                    right,
                    bottom,
                };
                result.count += 1;
            }
        };
        // 展开体和液桥仍可绘制到工作区；单独的胶囊只保留槽内像素。
        if !in_work_area {
            clear(0, 0, w, top);
        }
        let mut left = 0;
        for &(start, end) in &gaps[..n] {
            clear(left, top, start, bottom);
            left = left.max(end);
        }
        clear(left, top, w, bottom);
        clear(0, bottom, w, h);
        (result.count > 0).then_some(result)
    }

    pub fn excluded(&self) -> &[RECT] {
        &self.rects[..self.count]
    }
}

pub(super) fn offset(
    bounds: Rect,
    reference: &SceneBlob,
    scale: f32,
    fixed: Option<(f32, f32)>,
) -> ((f32, f32), (f32, f32)) {
    // 簇首在画布内落整像素，纯平移可复用光栅。先对齐世界锚点再减去画布内偏移，
    // 避免负出血区的半像素与静止描边向相反方向取整。
    let (x, y) = (reference.raster_x * scale, reference.raster_y * scale);
    let visual = fixed.unwrap_or_else(|| {
        let dx = ((reference.raster_x - bounds.x) * scale).round();
        let dy = ((reference.raster_y - bounds.y) * scale).round();
        (x.round() - dx, y.round() - dy)
    });
    (
        (visual.0 + (x - x.round()), visual.1 + (y - y.round())),
        visual,
    )
}

pub(super) fn morph_canvas(bounds: Rect, scale: f32) -> ((f32, f32), (u32, u32)) {
    // 给弹簧过冲留余量，打断后若仍越界则按实时轮廓重新计算。
    let r = bounds.outset(16.);
    let (x, y) = ((r.x * scale).floor(), (r.y * scale).floor());
    (
        (x, y),
        (
            bucket_pixels(r.right() * scale - x, 1.),
            bucket_pixels(r.bottom() * scale - y, 1.),
        ),
    )
}

/// World-space center X and top Y used by the Blob shader, in physical pixels.
pub(super) fn raster_anchor(b: &SceneBlob, scale: f32, settled: bool) -> (f32, f32) {
    let contour = b.contour;
    let x = contour.center.x * scale;
    let top = contour.rect().y * scale;
    if settled {
        // 画布、静止轮廓和焦点环须沿用同一参照，避免收放末帧重新对齐中心。
        let anchor_x = b.raster_x * scale;
        // 黑条高度在自定义 DPI 下可能不是整数像素，贴底时应对齐底边，避免最后一行透底。
        let top = if contour.flat_edge > 0. && contour.blob.width >= contour.blob.height {
            let height = contour.blob.height * scale;
            (top + height).round() - height
        } else {
            let anchor_y = b.raster_y * scale;
            top + (anchor_y.round() - anchor_y)
        };
        (x + (anchor_x.round() - anchor_x), top)
    } else {
        (x, top)
    }
}

impl Surface {
    pub fn reset_theme(&mut self) {
        self.last = None;
        if let Some(buffers) = &mut self.buffers {
            buffers.targets = Default::default();
        }
    }

    pub fn reset_members(&mut self) {
        self.last = None;
        self.members.clear();
        if let Some(buffers) = &mut self.buffers {
            // 簇分裂或合并时保留同尺寸的中间纹理，下一次绘制前清空历史。
            buffers.targets.history_pass = None;
        }
    }

    fn swap_chain(
        factory: &IDXGIFactory2,
        device: &ID3D11Device,
        size: (u32, u32),
    ) -> Result<IDXGISwapChain1> {
        // SAFETY: The factory and device share the UI thread and adapter.
        unsafe {
            let mut desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: size.0,
                Height: size.1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 3,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            match factory.CreateSwapChainForComposition(device, &desc, None) {
                Err(e)
                    if matches!(
                        e.code(),
                        DXGI_ERROR_INVALID_CALL | DXGI_ERROR_UNSUPPORTED | E_INVALIDARG
                    ) =>
                {
                    desc.SwapEffect = DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL;
                    factory.CreateSwapChainForComposition(device, &desc, None)
                }
                result => result,
            }
        }
    }

    pub fn new(
        factory: &IDXGIFactory2,
        device: &ID3D11Device,
        composition: &IDCompositionDevice,
        size: (u32, u32),
    ) -> Result<Self> {
        let chain = Self::swap_chain(factory, device, size)?;
        // SAFETY: The chain, visual and device share the UI thread and adapter.
        unsafe {
            let visual = composition.CreateVisual()?;
            visual.SetContent(&chain)?;
            Ok(Self {
                visual,
                chain,
                snapshot: false,
                pinned: false,
                size,
                offset: None,
                projection: Projection::local(1.),
                members: Vec::with_capacity(MAX_CLUSTER_BLOBS),
                revisions: [0; MAX_CLUSTER_BLOBS],
                last: None,
                taskbar: None,
                has_overlay: false,
                buffers: None,
                #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
                presents: 0,
            })
        }
    }

    pub fn fixed_canvas(&self, p: Projection, r: Rect) -> ((f32, f32), (u32, u32)) {
        if self.projection == p
            && let Some((x, y)) = self.offset
        {
            let (x, y) = (x - p.x as f32, y - p.y as f32);
            if x <= r.x * p.scale
                && y <= r.y * p.scale
                && x + self.size.0 as f32 >= r.right() * p.scale
                && y + self.size.1 as f32 >= r.bottom() * p.scale
            {
                return ((x, y), self.size);
            }
        }
        morph_canvas(r, p.scale)
    }

    pub fn rebind(
        &mut self,
        factory: &IDXGIFactory2,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        size: (u32, u32),
    ) -> Result<()> {
        self.chain = Self::swap_chain(factory, device, size)?;
        // SAFETY: 与 resize 一样，在释放旧后备缓冲前解绑绘制目标。
        unsafe { context.OMSetRenderTargets(None, None) };
        self.size = size;
        self.buffers = None;
        self.last = None;
        Ok(())
    }

    pub fn restore_chain(&mut self) -> Result<bool> {
        if !self.snapshot {
            return Ok(false);
        }
        // SAFETY: 新链已提交上一帧，只在下次实际绘制时替换首帧快照。
        unsafe { self.visual.SetContent(&self.chain)? };
        self.snapshot = false;
        Ok(true)
    }

    // 新交换链的首次 Present 可能晚于 Commit，首帧让 DComp 连同新偏移一起提交。
    pub fn show_snapshot(
        &self,
        composition: &IDCompositionDevice,
        context: &ID3D11DeviceContext,
    ) -> Result<()> {
        // SAFETY: 同设备等大 BGRA 纹理，复制到 BeginDraw 指定的图集区域，失败也配对 EndDraw。
        unsafe {
            let back: ID3D11Texture2D = self.chain.GetBuffer(0)?;
            let surface = composition.CreateSurface(
                self.size.0,
                self.size.1,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_PREMULTIPLIED,
            )?;
            let mut point = POINT::default();
            let atlas: IDXGISurface = surface.BeginDraw(None, &mut point)?;
            let copy = atlas.cast::<ID3D11Texture2D>().map(|dest| {
                context.CopySubresourceRegion(
                    &dest,
                    0,
                    point.x as u32,
                    point.y as u32,
                    0,
                    &back,
                    0,
                    None,
                );
            });
            drop(atlas);
            finish_draw(copy, surface.EndDraw())?;
            self.visual.SetContent(&surface)
        }
    }

    pub fn placed_at(&self, p: Projection, origin: (f32, f32)) -> bool {
        self.projection == p && self.offset == Some((origin.0 + p.x as f32, origin.1 + p.y as f32))
    }

    pub fn place(&mut self, p: Projection, origin: (f32, f32)) -> Result<bool> {
        if self.placed_at(p, origin) {
            return Ok(false);
        }
        let offset = (origin.0 + p.x as f32, origin.1 + p.y as f32);
        // 只有本簇的位图带旧 DPI；其他屏的缓存与交换链继续复用。
        if self.projection.scale != p.scale {
            self.buffers = None;
            self.last = None;
        }
        // SAFETY: visual 属于当前 UI 线程。裁切用画布内的坐标，防止阴影透到相邻屏。
        unsafe {
            self.visual.SetOffsetX2(offset.0)?;
            self.visual.SetOffsetY2(offset.1)?;
            if let Some(r) = p.clip {
                self.visual.SetClip2(&D2D_RECT_F {
                    left: r.left as f32 - offset.0,
                    top: r.top as f32 - offset.1,
                    right: r.right as f32 - offset.0,
                    bottom: r.bottom as f32 - offset.1,
                })?;
            } else if self.projection.clip.is_some() {
                self.visual.SetClip(None)?;
            }
        }
        self.projection = p;
        self.offset = Some(offset);
        Ok(true)
    }

    // 同屏动效结束再缩桶；跨屏时旧宽和新高可能组合成两块屏都容纳不下的交换链。
    pub fn target_size(&self, p: Projection, want: (u32, u32), settled: bool) -> (u32, u32) {
        if settled || self.projection != p {
            want
        } else {
            (self.size.0.max(want.0), self.size.1.max(want.1))
        }
    }

    pub fn resize(
        &mut self,
        context: &ID3D11DeviceContext,
        size: (u32, u32),
    ) -> Result<Option<Duration>> {
        if self.size == size {
            return Ok(None);
        }
        // SAFETY: Release all direct and context-held references to the old back
        // buffer before resizing. The DComp visual keeps its chain throughout.
        unsafe {
            context.OMSetRenderTargets(None, None);
            self.buffers = None;
            let start = cfg!(any(test, debug_assertions, feature = "dev-tools")).then(Instant::now);
            self.chain.ResizeBuffers(
                0,
                size.0,
                size.1,
                DXGI_FORMAT_UNKNOWN,
                DXGI_SWAP_CHAIN_FLAG(0),
            )?;
            let elapsed = start.map(|t| t.elapsed());
            self.size = size;
            self.last = None;
            Ok(elapsed)
        }
    }

    pub fn prepare(
        &mut self,
        device: &ID3D11Device,
        dc: &ID2D1DeviceContext,
        layer_count: u32,
        scale: f32,
        #[cfg(any(test, debug_assertions, feature = "dev-tools"))] capture: bool,
    ) -> Result<&Buffers> {
        // SAFETY: 各簇串行绘制，切换目标前没有进行中的 BeginDraw。
        unsafe { dc.SetDpi(96. * scale, 96. * scale) };
        if let Some(buffers) = &mut self.buffers {
            // 同一簇增加背景切片时，只扩充内容层，历史帧仍对应当前画布。
            if buffers.layers.as_ref().map_or(0, |l| l.count) < layer_count {
                buffers.layers = Some(Layers::new(device, dc, self.size, layer_count, scale)?);
            }
        } else {
            // SAFETY: Buffer zero and the RTV belong to the current bucket. Only
            // diagnostic renderers allocate a CPU-readable copy before each flip.
            unsafe {
                let back: ID3D11Texture2D = self.chain.GetBuffer(0)?;
                let output = created(|out| device.CreateRenderTargetView(&back, None, Some(out)))?;
                let layers = (layer_count > 0)
                    .then(|| Layers::new(device, dc, self.size, layer_count, scale))
                    .transpose()?;
                #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
                let readback = if capture {
                    let mut desc = D3D11_TEXTURE2D_DESC::default();
                    back.GetDesc(&mut desc);
                    Some(staging(device, desc)?)
                } else {
                    None
                };
                self.buffers = Some(Buffers {
                    back,
                    output,
                    layers,
                    targets: Default::default(),
                    #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
                    readback,
                });
            }
        }
        Ok(self.buffers.as_ref().expect("initialized cluster buffers"))
    }
}
