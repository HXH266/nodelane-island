mod content;
mod navigation;
mod preview;
mod surface;
#[cfg(test)]
mod tests;
mod text;

use super::{Pixels, Stats};
use crate::native::{Desktop, Projection};
use content::{Layers, Painter};
use island_core::{
    Stage, TextMeasurer,
    layout::{Paint, Slot},
    scene::{Anchor, BlobId, Cluster, Frame, MAX_CLUSTER_BLOBS},
};
use navigation::{MenuCache, Overlay};
pub use preview::PreviewRenderer;
use std::slice;
#[cfg(any(test, debug_assertions, feature = "dev-tools"))]
use std::time::{Duration, Instant};
use surface::{Constants, Surface, offset};
pub(crate) use text::TextLayouts;
use windows::{
    Win32::{
        Foundation::{D2DERR_RECREATE_TARGET, E_POINTER, HWND},
        Graphics::{
            Direct2D::D2D1CreateDevice,
            Direct3D::{
                D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0,
                D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
            },
            Direct3D11::*,
            DirectComposition::*,
            Dxgi::*,
        },
    },
    core::{Error, Interface, Result},
};

// 将 D2D/WIC 的预乘 BGRA 转为直通透明度，保持通道顺序。
pub fn unpremultiply(bgra: &mut [u8]) {
    for pixel in bgra.as_chunks_mut::<4>().0 {
        let a = u16::from(pixel[3]);
        if (1..255).contains(&a) {
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

pub(crate) fn device_loss(error: &Error) -> bool {
    matches!(
        error.code(),
        DXGI_ERROR_DEVICE_REMOVED
            | DXGI_ERROR_DEVICE_HUNG
            | DXGI_ERROR_DEVICE_RESET
            | D2DERR_RECREATE_TARGET
            | DXGI_ERROR_NOT_CURRENTLY_AVAILABLE
    )
}

fn finish_draw(draw: Result<()>, end: Result<()>) -> Result<()> {
    match (draw, end) {
        (Err(first), Err(last)) if device_loss(&last) && !device_loss(&first) => Err(last),
        (first, last) => first.and(last),
    }
}

fn created<T>(create: impl FnOnce(&mut Option<T>) -> Result<()>) -> Result<T> {
    let mut object = None;
    create(&mut object)?;
    object.ok_or_else(|| Error::from(E_POINTER))
}

#[cfg(any(test, debug_assertions, feature = "dev-tools"))]
#[derive(Default)]
pub(crate) struct Measurements {
    pub creates: Vec<Duration>,
    pub resizes: Vec<Duration>,
    pub offsets: Vec<Duration>,
}

// 桌面与预览分别持有设备，只有桌面需要 DComp 和交换链。
struct Pipeline {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    constants: ID3D11Buffer,
    painter: Painter,
}

pub(crate) struct Renderer {
    _target: IDCompositionTarget,
    root: IDCompositionVisual,
    composition: IDCompositionDevice,
    factory: IDXGIFactory2,
    pipeline: Pipeline,
    layouts: TextLayouts,
    scale: f32,
    #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
    capture: bool,
    pool: Vec<Surface>,
    order: Vec<usize>,
    next: Vec<usize>,
    menu_cache: MenuCache,
    #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
    pub measurements: Option<Measurements>,
    #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
    pub presents: u64,
    #[cfg(test)]
    draw_commits: u64,
    stats_chain: Option<usize>,
}

impl Drop for Renderer {
    fn drop(&mut self) {
        // 末帧可能正用 DComp 图集过渡。销毁前解绑快照，否则共享设备会保留图集句柄。
        for surface in &mut self.pool {
            let _ = surface.restore_chain();
        }
    }
}

impl Pipeline {
    fn new(layouts: TextLayouts, scale: f32) -> Result<Self> {
        // SAFETY: D3D11 和 D2D 共用设备并由创建线程独占，着色器字节码在调用期间有效。
        unsafe {
            let device = created(|out| {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_HARDWARE,
                    Default::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_SINGLETHREADED,
                    Some(&[D3D_FEATURE_LEVEL_11_0]),
                    D3D11_SDK_VERSION,
                    Some(out),
                    None,
                    None,
                )
            })?;
            let context = device.GetImmediateContext()?;
            let dxgi: IDXGIDevice = device.cast()?;
            let vertex = created(|out| {
                device.CreateVertexShader(
                    include_bytes!(concat!(env!("OUT_DIR"), "/blob.vs.cso")),
                    None,
                    Some(out),
                )
            })?;
            let pixel = created(|out| {
                device.CreatePixelShader(
                    include_bytes!(concat!(env!("OUT_DIR"), "/blob.ps.cso")),
                    None,
                    Some(out),
                )
            })?;
            let constants = created(|out| {
                device.CreateBuffer(
                    &D3D11_BUFFER_DESC {
                        ByteWidth: size_of::<Constants>() as u32,
                        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(out),
                )
            })?;
            let d2d = D2D1CreateDevice(&dxgi, None)?;
            let painter = Painter::new(&d2d, layouts, scale)?;
            Ok(Self {
                device,
                context,
                vertex,
                pixel,
                constants,
                painter,
            })
        }
    }
}

impl Renderer {
    pub fn new(
        hwnd: HWND,
        scale: f32,
        layouts: TextLayouts,
        #[cfg(any(test, debug_assertions, feature = "dev-tools"))] capture: bool,
    ) -> Result<Self> {
        let pipeline = Pipeline::new(layouts.clone(), scale)?;
        Self::attach(
            hwnd,
            scale,
            layouts,
            pipeline,
            #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
            capture,
        )
    }

    pub fn sibling(&self, hwnd: HWND, scale: f32, layouts: TextLayouts) -> Result<Self> {
        // SAFETY: Both pipelines submit serially on this UI thread. Each has its own D2D
        // context and brushes, and composite binds every D3D input before each draw.
        let d2d = unsafe { self.pipeline.painter.dc.GetDevice()? };
        let pipeline = Pipeline {
            device: self.pipeline.device.clone(),
            context: self.pipeline.context.clone(),
            vertex: self.pipeline.vertex.clone(),
            pixel: self.pipeline.pixel.clone(),
            constants: self.pipeline.constants.clone(),
            painter: Painter::new(&d2d, layouts.clone(), scale)?,
        };
        Self::attach(
            hwnd,
            scale,
            layouts,
            pipeline,
            #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
            self.capture,
        )
    }

    fn attach(
        hwnd: HWND,
        scale: f32,
        layouts: TextLayouts,
        pipeline: Pipeline,
        #[cfg(any(test, debug_assertions, feature = "dev-tools"))] capture: bool,
    ) -> Result<Self> {
        // SAFETY: 桌面 HWND 和对应设备的合成树均由当前 UI 线程持有。
        unsafe {
            let dxgi: IDXGIDevice = pipeline.device.cast()?;
            let factory = dxgi.GetAdapter()?.GetParent()?;
            let composition: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let target = composition.CreateTargetForHwnd(hwnd, true)?;
            let root = composition.CreateVisual()?;
            target.SetRoot(&root)?;
            composition.Commit()?;
            Ok(Self {
                _target: target,
                root,
                composition,
                factory,
                pipeline,
                layouts,
                scale,
                #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
                capture,
                pool: Vec::new(),
                order: Vec::new(),
                next: Vec::new(),
                menu_cache: MenuCache::default(),
                #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
                measurements: None,
                #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
                presents: 0,
                #[cfg(test)]
                draw_commits: 0,
                stats_chain: None,
            })
        }
    }

    /// Remove the old monitor's surfaces before USER32 moves their visible HWND.
    pub fn detach_visuals(&mut self) -> Result<()> {
        if self.order.is_empty() {
            return Ok(());
        }
        for &i in &self.order {
            self.pool[i].restore_chain()?;
        }
        // SAFETY: Both COM objects belong to the UI thread. A Commit is asynchronous,
        // so finish this single removal before the HWND can appear on its new monitor.
        unsafe {
            self.root.RemoveAllVisuals()?;
            self.composition.Commit()?;
            self.composition.WaitForCommitCompletion()?;
        }
        for i in self.order.drain(..) {
            self.pool[i].last = None;
            self.pool[i].members.clear();
        }
        self.stats_chain = None;
        Ok(())
    }

    pub fn set_scale(&mut self, scale: f32) {
        self.scale = scale;
        // SAFETY: No draw is open while handling WM_DPICHANGED. Only the D2D
        // bitmap targets embed the old DPI. Keep the device, chains and visuals.
        unsafe {
            self.pipeline.painter.dc.SetDpi(96. * scale, 96. * scale);
            self.pipeline.context.OMSetRenderTargets(None, None);
        }
        for surface in &mut self.pool {
            surface.buffers = None;
            surface.last = None;
        }
    }

    pub fn is_valid(&self) -> Result<bool> {
        // SAFETY: Query the owning composition device after WM_PAINT.
        unsafe { self.composition.CheckDeviceState().map(|v| v.as_bool()) }
    }

    fn assign(
        &mut self,
        frame: &Frame,
        overlays: &[Option<Overlay<'_>>; 2],
        project: impl Fn(f32) -> Projection,
    ) -> Result<()> {
        self.next.clear();
        let count = frame.clusters.len() + overlays.iter().flatten().count();
        if self.order.len() == count
            && self.order.iter().zip(&frame.clusters).all(|(&i, c)| {
                self.pool[i]
                    .members
                    .iter()
                    .eq(c.blobs().iter().map(|&j| &frame.blobs[j].id))
            })
            && self.order[frame.clusters.len()..]
                .iter()
                .zip(overlays.iter().flatten())
                .all(|(&i, overlay)| {
                    self.pool[i]
                        .last
                        .as_ref()
                        .is_some_and(|c| c.pass == overlay.pass())
                })
        {
            self.next.extend_from_slice(&self.order);
            return Ok(());
        }
        self.next.resize(count, usize::MAX);
        // Reserve continuing surfaces first. A merged cluster inherits the larger
        // of its old chains, and unrelated clusters cannot take a continuing chain.
        for (ci, c) in frame.clusters.iter().enumerate().rev() {
            let candidate = self
                .order
                .iter()
                .copied()
                .filter(|i| {
                    !self.next.contains(i)
                        && c.blobs()
                            .iter()
                            .any(|&j| self.pool[*i].members.contains(&frame.blobs[j].id))
                })
                .max_by_key(|&i| {
                    let (w, h) = self.pool[i].size;
                    u64::from(w) * u64::from(h)
                });
            if let Some(i) = candidate {
                self.next[ci] = i;
            }
        }
        for (slot, overlay) in overlays.iter().flatten().enumerate() {
            if let Some(&i) = self.order.iter().find(|&&i| {
                self.pool[i]
                    .last
                    .as_ref()
                    .is_some_and(|c| c.pass == overlay.pass())
            }) {
                self.next[frame.clusters.len() + slot] = i;
            }
        }
        let sizes = frame
            .clusters
            .iter()
            .map(|c| {
                let scale = project(c.bounds.midpoint().x).scale;
                c.morph_bounds
                    .map_or_else(|| c.bucket(scale), |r| surface::morph_canvas(r, scale).1)
            })
            .chain(
                overlays
                    .iter()
                    .flatten()
                    .map(|o| o.bucket(project(o.bounds().midpoint().x).scale)),
            );
        for (ci, size) in sizes.enumerate() {
            if self.next[ci] != usize::MAX {
                continue;
            }
            let i = if let Some(i) = (0..self.pool.len())
                .filter(|i| !self.next.contains(i))
                .min_by_key(|&i| {
                    let (w, h) = self.pool[i].size;
                    (
                        w < size.0 || h < size.1,
                        u64::from(w.abs_diff(size.0)) + u64::from(h.abs_diff(size.1)),
                    )
                }) {
                i
            } else {
                #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
                let t = Instant::now();
                self.pool.push(Surface::new(
                    &self.factory,
                    &self.pipeline.device,
                    &self.composition,
                    size,
                )?);
                #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
                if let Some(m) = &mut self.measurements {
                    m.creates.push(t.elapsed());
                }
                self.pool.len() - 1
            };
            self.next[ci] = i;
        }
        Ok(())
    }

    #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
    pub fn draw<M: TextMeasurer>(&mut self, stage: &Stage<M>, stats: Option<&Stats>) -> Result<()> {
        self.draw_desktop(stage, stats, None)
    }

    pub fn draw_desktop<M: TextMeasurer>(
        &mut self,
        stage: &Stage<M>,
        stats: Option<&Stats>,
        desktop: Option<&Desktop>,
    ) -> Result<()> {
        let local = Projection::local(self.scale);
        let project = |x| desktop.map_or(local, |d| d.project(x, false));
        let frame = stage.frame();
        self.layouts.check()?;
        if self.layouts.next_frame() {
            self.pipeline.painter.prune_caches();
        }
        // Back to front, above all complete cluster silhouettes and shadows.
        let overlays = [
            stage
                .focus_ring()
                .map(|ring| Overlay::focus(ring, frame, project(ring.contour.center.x).scale)),
            stage.menu().map(Overlay::Menu),
        ];
        self.assign(frame, &overlays, project)?;
        let reordered = self.next != self.order;
        let overlay_blob = stats.and_then(|_| {
            frame
                .blobs
                .iter()
                .rposition(|b| b.interactive && matches!(b.id, BlobId::Expanded(_)))
                .or_else(|| {
                    frame
                        .blobs
                        .iter()
                        .position(|b| b.id == BlobId::Anchor(Anchor::Dock))
                })
        });
        let mut changed = reordered;
        let mut submitted = None;
        #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
        let mut offset_time = Duration::ZERO;
        // SAFETY: Visual offsets and ordering are batched into one composition
        // commit. Surfaces removed from the tree stay owned by the swap-chain pool.
        unsafe {
            if reordered {
                self.root.RemoveAllVisuals()?;
                for &i in &self.next {
                    // 无参照时 false 表示置于所有兄弟之上，按簇、焦点环、菜单从后往前叠放。
                    self.root.AddVisual(&self.pool[i].visual, false, None)?;
                }
                for &i in &self.order {
                    if !self.next.contains(&i) {
                        self.pool[i].restore_chain()?;
                        self.pool[i].last = None;
                        self.pool[i].members.clear();
                    }
                }
            }
            for (ci, c) in frame.clusters.iter().enumerate() {
                let i = self.next[ci];
                let s = &mut self.pool[i];
                // 末帧即便复用上一帧的光栅，也要释放本轮动效的临时位图。
                if c.settled
                    && let Some(layers) = s.buffers.as_mut().and_then(|b| b.layers.as_mut())
                {
                    layers.scratch.take();
                }
                let same = s
                    .members
                    .iter()
                    .eq(c.blobs().iter().map(|&j| &frame.blobs[j].id));
                let overlay =
                    stats.zip(overlay_blob.and_then(|j| c.blobs().binary_search(&j).ok()));
                let overlay_changed = s.has_overlay != overlay.is_some();
                let projection = project(c.bounds.midpoint().x);
                let scale = projection.scale;
                if same
                    && s.projection == projection
                    && !overlay_changed
                    && s.last.is_some()
                    && !c.dirty
                    && c.settled
                {
                    continue;
                }
                let was_pinned = s.pinned && !s.members.is_empty();
                s.pinned =
                    c.morph_bounds.is_some() || (was_pinned && !c.settled && !stage.capturing());
                let (fixed, size) = if s.pinned {
                    let (xy, size) = s.fixed_canvas(projection, c.morph_bounds.unwrap_or(c.bounds));
                    (Some(xy), size)
                } else {
                    (None, c.bucket(scale))
                };
                let (origin, visual) = offset(c.bounds, &frame.blobs[c.blobs()[0]], scale, fixed);
                let rebind = !s.members.is_empty()
                    && (s.pinned || was_pinned)
                    && !s.placed_at(projection, visual);
                if rebind {
                    #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
                    let start = self.measurements.as_ref().map(|_| Instant::now());
                    let size = if c.settled {
                        size
                    } else {
                        (size.0.max(s.size.0), size.1.max(s.size.1))
                    };
                    s.rebind(
                        &self.factory,
                        &self.pipeline.device,
                        &self.pipeline.context,
                        size,
                    )?;
                    #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
                    if let (Some(m), Some(start)) = (&mut self.measurements, start) {
                        m.creates.push(start.elapsed());
                    }
                }
                #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
                let t = self.measurements.as_ref().map(|_| Instant::now());
                if s.place(projection, visual)? {
                    #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
                    if let Some(t) = t {
                        offset_time += t.elapsed();
                    }
                    changed = true;
                }
                let _elapsed = s.resize(&self.pipeline.context, size, c.settled)?;
                #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
                if let Some(elapsed) = _elapsed
                    && let Some(m) = &mut self.measurements
                {
                    m.resizes.push(elapsed);
                }
                let raster = if c.raster_stable { visual } else { origin };
                let constants = Constants::from_cluster(frame, c, scale, raster, stage);
                let mut revisions = [0; MAX_CLUSTER_BLOBS];
                for (slot, &j) in c.blobs().iter().enumerate() {
                    revisions[slot] = frame.blobs[j].content_revision;
                }
                if same
                    && s.revisions == revisions
                    && overlay.is_none()
                    && !overlay_changed
                    && s.last
                        .as_ref()
                        .is_some_and(|last| constants.same_raster(last))
                {
                    continue;
                }
                if !same {
                    s.members.clear();
                    s.members
                        .extend(c.blobs().iter().map(|&j| frame.blobs[j].id));
                }
                if rebind {
                    s.snapshot = true;
                } else {
                    changed |= s.restore_chain()?;
                }
                self.paint(stage, ci, i, &constants, origin, overlay)?;
                self.pool[i].revisions = revisions;
                self.pool[i].last = Some(constants);
                self.pool[i].has_overlay = overlay.is_some();
                if submitted.is_none() || self.stats_chain == Some(i) {
                    submitted = Some(i);
                }
            }
            for (slot, overlay) in overlays.iter().flatten().enumerate() {
                let i = self.next[frame.clusters.len() + slot];
                let (moved, presented) = self.draw_overlay(
                    i,
                    overlay,
                    project(overlay.bounds().midpoint().x),
                    stage.is_settled(),
                )?;
                changed |= moved;
                if presented && (submitted.is_none() || self.stats_chain == Some(i)) {
                    submitted = Some(i);
                }
            }
            if changed {
                #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
                let t = self.measurements.as_ref().map(|_| Instant::now());
                self.composition.Commit()?;
                #[cfg(test)]
                {
                    self.draw_commits += 1;
                }
                #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
                if let (Some(m), Some(t)) = (&mut self.measurements, t)
                    && !reordered
                    && !offset_time.is_zero()
                {
                    m.offsets.push(offset_time + t.elapsed());
                }
            }
        }
        self.stats_chain = submitted;
        std::mem::swap(&mut self.next, &mut self.order);
        // 运动中保留分裂/融合所需的热池。静止只留一条小链，三张 BGRA 后备缓冲合计至多 3 MiB。
        let settled = stage.is_settled() && !stage.capturing();
        let spare = if settled {
            usize::from(!self.order.is_empty())
        } else {
            4
        };
        while self.pool.len() > self.order.len() {
            let idle = (0..self.pool.len())
                .filter(|i| !self.order.contains(i))
                .max_by_key(|&i| {
                    let (w, h) = self.pool[i].size;
                    u64::from(w) * u64::from(h)
                })
                .expect("pool contains more surfaces than active clusters");
            let (w, h) = self.pool[idle].size;
            if self.pool.len() <= self.order.len() + spare
                && (!settled || u64::from(w) * u64::from(h) <= 256 * 1024)
            {
                if settled
                    && let Some(layers) = self.pool[idle]
                        .buffers
                        .as_mut()
                        .and_then(|b| b.layers.as_mut())
                {
                    layers.scratch.take();
                }
                break;
            }
            self.pool.swap_remove(idle);
            // swap_remove moved the previous last surface into the vacant slot.
            if let Some(i) = self.order.iter_mut().find(|i| **i == self.pool.len()) {
                *i = idle;
            }
            if self.stats_chain == Some(self.pool.len()) {
                self.stats_chain = Some(idle);
            }
        }
        Ok(())
    }

    fn paint<M: TextMeasurer>(
        &mut self,
        stage: &Stage<M>,
        ci: usize,
        i: usize,
        constants: &Constants,
        offset: (f32, f32),
        overlay: Option<(&Stats, usize)>,
    ) -> Result<()> {
        let s = &mut self.pool[i];
        let c = &stage.frame().clusters[ci];
        let scale = s.projection.scale;
        let origin = (offset.0 / scale, offset.1 / scale);
        let buffers = s.prepare(
            &self.pipeline.device,
            &self.pipeline.painter.dc,
            constants.layers,
            scale,
            #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
            self.capture,
        )?;
        self.pipeline.painter.cluster(
            stage,
            c,
            constants,
            origin,
            buffers.content_layers(),
            overlay,
        )?;
        self.present_surface(i, constants)
    }
}

impl Painter {
    fn cluster<M: TextMeasurer>(
        &mut self,
        stage: &Stage<M>,
        c: &Cluster,
        constants: &Constants,
        origin: (f32, f32),
        layers: &Layers,
        overlay: Option<(&Stats, usize)>,
    ) -> Result<()> {
        // SAFETY: 同一设备上的每个内容层均在绑定为着色器输入前结束绘制并解绑。
        unsafe {
            let mut target = 0;
            self.dc.SetTarget(layers.target(target));
            self.dc.BeginDraw();
            for layer in 0..constants.layers as usize {
                if layer != target {
                    target = layer;
                    self.dc.SetTarget(layers.target(target));
                }
                self.dc.Clear(None);
                for (slot, &j) in c.blobs().iter().enumerate() {
                    if constants.blobs[slot].group as usize == layer {
                        let id = &stage.frame().blobs[j].id;
                        stage.segment_surfaces(id, |rect, alpha| self.segment(rect, alpha, origin));
                    }
                }
            }
            let mut result = Ok(());
            stage.draw_cluster(c, |cmd| {
                // 原生编辑子窗可半透明，下面不能再绘制阅读态的旧正文。
                if result.is_err()
                    || stage.editing()
                        && matches!(cmd.paint, Paint::ScrollText(run) if run.editor.is_some())
                {
                    return;
                }
                let slot = c
                    .blobs()
                    .iter()
                    .position(|&i| &stage.frame().blobs[i].id == cmd.blob)
                    .expect("绘制命令属于当前簇");
                let b = &constants.blobs[slot];
                let layer = if cmd.path.slot == Slot::Background {
                    debug_assert_ne!(b.background, 0);
                    b.background
                } else {
                    b.group
                } as usize;
                if layer != target {
                    target = layer;
                    self.dc.SetTarget(layers.target(target));
                }
                result = self.command(cmd, origin, layers, target);
            });
            if let Some((stats, slot)) = overlay
                && result.is_ok()
            {
                self.dc
                    .SetTarget(layers.target(constants.blobs[slot].group as usize));
                let mut r = stage.frame().blobs[c.blobs()[slot]].contour.rect();
                r.x -= origin.0;
                r.y -= origin.1;
                result = self.stats(r, stats);
            }
            let end = self.dc.EndDraw(None, None);
            self.dc.SetTarget(None);
            finish_draw(result, end)
        }
    }
}

impl Pipeline {
    fn composite(
        &self,
        size: (u32, u32),
        output: &ID3D11RenderTargetView,
        layers: Option<&Layers>,
        constants: &Constants,
    ) {
        // SAFETY: 内容层已 EndDraw；全屏三角形覆写整个预乘 BGRA 目标，随后解绑输入。
        unsafe {
            self.context.UpdateSubresource(
                &self.constants,
                0,
                None,
                (constants as *const Constants).cast(),
                0,
                0,
            );
            self.context
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.context.VSSetShader(&self.vertex, None);
            self.context.PSSetShader(&self.pixel, None);
            self.context
                .PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            self.context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: size.0 as f32,
                Height: size.1 as f32,
                MaxDepth: 1.,
                ..Default::default()
            }]));
            self.context
                .OMSetRenderTargets(Some(&[Some(output.clone())]), None);
            self.context
                .PSSetShaderResources(0, Some(&[layers.map(|layers| layers.view.clone())]));
            self.context.Draw(3, 0);
            self.context.PSSetShaderResources(0, Some(&[None]));
        }
    }

    fn readback(&self, source: &ID3D11Texture2D) -> Result<Pixels> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: 仅映射同设备 BGRA 副本的首层；按 RowPitch 跳过行尾填充，在解绑前拷完像素。
        unsafe {
            source.GetDesc(&mut desc);
            let copy = surface::staging(&self.device, desc)?;
            self.context.CopyResource(&copy, source);
            let stride = desc.Width as usize * 4;
            let mut bgra = Vec::with_capacity(stride * desc.Height as usize);
            self.context
                .Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            for y in 0..desc.Height as usize {
                let row = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
                bgra.extend_from_slice(slice::from_raw_parts(row, stride));
            }
            self.context.Unmap(&copy, 0);
            Ok(Pixels {
                left: 0,
                top: 0,
                width: desc.Width,
                height: desc.Height,
                bgra,
            })
        }
    }
}

impl Renderer {
    fn present_surface(&mut self, i: usize, constants: &Constants) -> Result<()> {
        let s = &mut self.pool[i];
        let buffers = s.buffers.as_ref().expect("prepared swap-chain buffers");
        self.pipeline
            .composite(s.size, &buffers.output, buffers.layers.as_ref(), constants);
        if s.snapshot {
            s.show_snapshot(&self.composition, &self.pipeline.context)?;
        }
        // SAFETY: 全屏三角形已覆盖整个后备缓冲，诊断读取在翻转前复制到同设备暂存纹理。
        unsafe {
            #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
            if let Some(staging) = &buffers.readback {
                self.pipeline.context.CopyResource(staging, &buffers.back);
            }
            s.chain.Present(1, DXGI_PRESENT(0)).ok()?;
        }
        #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
        {
            s.presents += 1;
            self.presents += 1;
        }
        Ok(())
    }

    #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
    pub fn cluster_presents(&self) -> impl Iterator<Item = (&[island_core::scene::BlobId], u64)> {
        self.order
            .iter()
            .filter(|&&i| !self.pool[i].members.is_empty())
            .map(|&i| (self.pool[i].members.as_slice(), self.pool[i].presents))
    }

    pub fn submitted(&self) -> Result<Option<(usize, u32)>> {
        let Some(i) = self.stats_chain else {
            return Ok(None);
        };
        let chain = &self.pool[i].chain;
        // SAFETY: The selected chain was presented by this UI thread.
        unsafe {
            Ok(Some((
                chain.as_raw() as usize,
                chain.GetLastPresentCount()?,
            )))
        }
    }

    pub fn statistics(&self) -> Result<Option<(usize, DXGI_FRAME_STATISTICS)>> {
        let Some(i) = self.stats_chain else {
            return Ok(None);
        };
        let mut sample = DXGI_FRAME_STATISTICS::default();
        // SAFETY: GetFrameStatistics writes into a live, initialized output slot.
        unsafe {
            self.pool[i].chain.GetFrameStatistics(&mut sample)?;
        }
        Ok((sample.SyncQPCTime != 0).then_some((self.pool[i].chain.as_raw() as usize, sample)))
    }

    #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
    pub fn adapter(&self) -> Result<String> {
        // SAFETY: The DXGI adapter description contains a fixed UTF-16 name.
        let name = unsafe {
            self.pipeline
                .device
                .cast::<IDXGIDevice>()?
                .GetAdapter()?
                .GetDesc()?
                .Description
        };
        Ok(String::from_utf16_lossy(
            &name[..name.iter().position(|&c| c == 0).unwrap_or(name.len())],
        ))
    }

    #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
    pub fn capture(&self, monitor: (u32, u32)) -> Result<Pixels> {
        let mut bounds = (monitor.0 as i32, monitor.1 as i32, 0, 0);
        for &i in &self.order {
            let s = &self.pool[i];
            let (x, y) = s.offset.expect("visible surface has offset");
            bounds = (
                bounds.0.min(x.round() as i32),
                bounds.1.min(y.round() as i32),
                bounds.2.max(x.round() as i32 + s.size.0 as i32),
                bounds.3.max(y.round() as i32 + s.size.1 as i32),
            );
        }
        let (left, top, right, bottom) = (
            bounds.0.max(0),
            bounds.1.max(0),
            bounds.2.min(monitor.0 as i32),
            bounds.3.min(monitor.1 as i32),
        );
        let width = (right - left).max(1) as u32;
        let height = (bottom - top).max(1) as u32;
        let mut pixels = Pixels {
            left,
            top,
            width,
            height,
            bgra: vec![0; (width as usize) * (height as usize) * 4],
        };
        for &i in &self.order {
            let s = &self.pool[i];
            let texture = s
                .buffers
                .as_ref()
                .and_then(|b| b.readback.as_ref())
                .ok_or(E_POINTER)?;
            let (x, y) = s.offset.expect("visible surface has offset");
            let (x, y) = (x.round() as i32 - left, y.round() as i32 - top);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            // SAFETY: Map synchronizes the diagnostic staging copy. Only visible
            // initialized BGRA pixels of each row are read, respecting RowPitch.
            unsafe {
                self.pipeline
                    .context
                    .Map(texture, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
                for row in (-y).max(0)..(height as i32 - y).min(s.size.1 as i32) {
                    let x0 = (-x).max(0);
                    let x1 = (width as i32 - x).min(s.size.0 as i32);
                    if x1 <= x0 {
                        continue;
                    }
                    let n = (x1 - x0) as usize * 4;
                    let ptr = map
                        .pData
                        .cast::<u8>()
                        .add(row as usize * map.RowPitch as usize + x0 as usize * 4);
                    let start = (((row + y) as u32 * width + (x + x0) as u32) * 4) as usize;
                    let dst = pixels.bgra[start..start + n].as_chunks_mut::<4>().0;
                    let src = slice::from_raw_parts(ptr, n).as_chunks::<4>().0;
                    for (dst, src) in dst.iter_mut().zip(src) {
                        let remaining = 255 - u16::from(src[3]);
                        for (d, &v) in dst.iter_mut().zip(src) {
                            *d = v.saturating_add(((u16::from(*d) * remaining + 127) / 255) as u8);
                        }
                    }
                }
                self.pipeline.context.Unmap(texture, 0);
            }
        }
        Ok(pixels)
    }
}
