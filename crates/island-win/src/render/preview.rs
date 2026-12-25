//! 按需渲染静止的 Island，返回原生预乘 BGRA 像素。
use super::{Constants, Layers, Pipeline, Pixels, Stage, TextLayouts, created, device_loss};
use island_core::{
    activity::InterruptionLevel, prefs::PreviewResponse, stage::preview, view::Rect,
};
use windows::{
    Win32::{
        Foundation::{E_INVALIDARG, E_UNEXPECTED},
        Graphics::Direct3D11::ID3D11Texture2D,
    },
    core::{Interface, Result},
};

pub struct PreviewRenderer {
    layouts: TextLayouts,
    pipeline: Option<Pipeline>,
}

impl PreviewRenderer {
    pub fn new() -> Result<Self> {
        Ok(Self {
            layouts: TextLayouts::new()?,
            pipeline: None,
        })
    }

    pub fn pixels(
        &mut self,
        response: &PreviewResponse,
        presentation: impl Into<preview::Mode>,
        level: Option<InterruptionLevel>,
        scale: f32,
        max_height: f32,
    ) -> Result<Pixels> {
        if !(1.0..=2.0).contains(&scale) || !max_height.is_finite() || max_height < 1. {
            return Err(E_INVALIDARG.into());
        }
        self.layouts.next_frame();
        let stage = preview::settled(response, presentation, level, self.layouts.clone());
        self.layouts.check()?;
        let stage = stage.ok_or(E_UNEXPECTED)?;
        match self.render(&stage, scale, max_height) {
            Err(error) if device_loss(&error) => self.render(&stage, scale, max_height),
            result => result,
        }
    }

    fn render(
        &mut self,
        stage: &Stage<TextLayouts>,
        scale: f32,
        max_height: f32,
    ) -> Result<Pixels> {
        let frame = stage.frame();
        let [cluster] = frame.clusters.as_slice() else {
            return Err(E_UNEXPECTED.into());
        };
        // island.hlsl 的主阴影在 2σ 处归零，范围覆盖接触阴影；不带桌面交换链的分桶空白。
        let bounds = frame
            .blobs
            .iter()
            .map(|blob| {
                let shadow = blob.shadows.key;
                let mut rect = blob.contour.rect().outset(2. * shadow.sigma);
                rect.y += shadow.offset_y;
                rect
            })
            .reduce(Rect::union)
            .ok_or(E_UNEXPECTED)?;
        // 连同阴影按舞台高度直接栅格化，避免缩小 XL 时丢掉单像素强调色描边，也减少读回量。
        let scale = scale * (max_height / bounds.height).min(1.);
        let origin = ((bounds.x * scale).floor(), (bounds.y * scale).round());
        let size = (
            ((bounds.right() * scale).ceil() - origin.0) as u32,
            (bounds.height * scale).round() as u32,
        );
        let constants = Constants::from_cluster(frame, cluster, scale, origin, stage);
        // 只交还成功完成读回的设备。发生设备丢失时，重试会从同一份静止帧重建。
        let mut gpu = match self.pipeline.take() {
            Some(gpu) => gpu,
            None => Pipeline::new(self.layouts.clone(), scale)?,
        };
        gpu.painter.prune_caches();
        // SAFETY: 当前上下文尚未开始绘制，内容层与 SDF 使用相同的物理像素密度。
        unsafe { gpu.painter.dc.SetDpi(96. * scale, 96. * scale) };
        let layers = Layers::new(&gpu.device, &gpu.painter.dc, size, constants.layers, scale)?;
        gpu.painter.cluster(
            stage,
            cluster,
            &constants,
            (origin.0 / scale, origin.1 / scale),
            &layers,
            None,
        )?;
        // SAFETY: 内容层已结束绘制，复用不再作为模糊输入的临时位图作为合成目标。
        // 读回前解绑，避免立即上下文继续持有本次预览的纹理。
        let texture: ID3D11Texture2D = unsafe {
            let texture = layers
                .scratch(&gpu.painter.dc)?
                .GetSurface()?
                .cast::<ID3D11Texture2D>()?;
            let output =
                created(|out| gpu.device.CreateRenderTargetView(&texture, None, Some(out)))?;
            gpu.composite(size, &output, Some(&layers), &constants, None);
            gpu.context.OMSetRenderTargets(None, None);
            texture
        };
        let pixels = gpu.readback(&texture)?;
        self.pipeline = Some(gpu);
        Ok(pixels)
    }
}
