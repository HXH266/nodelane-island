use super::*;
use island_core::{
    theme::{Theme, controls::States},
    view::Canvas,
};

#[derive(Default)]
pub(super) struct Cache {
    theme: Weak<Theme>,
    brushes: HashMap<usize, ID2D1ImageBrush>,
}

impl Cache {
    pub(super) fn prune(&mut self) {
        if self.theme.strong_count() == 0 {
            self.brushes.clear();
        }
    }
}

impl Painter {
    fn record(&mut self, canvas: &Canvas, c: &DrawCommand<'_>) -> Result<ID2D1ImageBrush> {
        let bounds = Rect::new(0., 0., canvas.width, canvas.height);
        // 单独录制一次，避免把当前页的裁剪、淡入透明度和变换录进其他控件共用的画刷。
        // SAFETY: 两个上下文共用当前线程的 D2D 设备，失败时也恢复绘制上下文并结束录制。
        unsafe {
            let dc = self
                .dc
                .GetDevice()?
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let list = dc.CreateCommandList()?;
            dc.SetTarget(&list);
            dc.BeginDraw();
            let original = std::mem::replace(&mut self.dc, dc);
            let draw = self.canvas(bounds, &canvas.ops, &DrawCommand { opacity: 1., ..*c });
            let recorder = std::mem::replace(&mut self.dc, original);
            let end = recorder.EndDraw(None, None);
            recorder.SetTarget(None);
            super::super::finish_draw(draw, end)?;
            list.Close()?;
            self.dc.CreateImageBrush(
                &list,
                &D2D1_IMAGE_BRUSH_PROPERTIES {
                    sourceRectangle: rect(bounds),
                    interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                    ..Default::default()
                },
                None,
            )
        }
    }

    pub(super) fn pattern(
        &mut self,
        c: &DrawCommand<'_>,
        canvas: &Canvas,
        r: Rect,
        opacity: f32,
    ) -> Result<ID2D1ImageBrush> {
        // 指令切片在同一快照中地址稳定。新主题即使复用了同一幅画布，也需重新应用颜色映射。
        let theme = self.layouts.theme().expect("控件画布属于当前主题");
        let cache = &mut self.control_cache;
        if cache.theme.as_ptr() != Arc::as_ptr(&theme) {
            cache.brushes.clear();
            cache.theme = Arc::downgrade(&theme);
        }
        let key = canvas.ops.as_ptr() as usize;
        let brush = match cache.brushes.get(&key) {
            Some(brush) => brush.clone(),
            None => {
                let brush = self.record(canvas, c)?;
                self.control_cache.brushes.insert(key, brush.clone());
                brush
            }
        };
        // SAFETY: 画刷由当前绘制线程独占，D2D 在提交每个图元时复制变换和透明度。
        unsafe {
            if let Some((x, y)) = canvas.scale_to(r) {
                brush.SetTransform(&(Matrix3x2::scale(x, y) * Matrix3x2::translation(r.x, r.y)));
                brush.SetOpacity(opacity);
            } else {
                brush.SetOpacity(0.);
            }
        }
        Ok(brush)
    }

    pub(super) fn part(
        &mut self,
        c: &DrawCommand<'_>,
        r: Rect,
        radius: f32,
        surface: Option<&Surface>,
        fallback: Color,
        opacity: f32,
    ) -> Result<()> {
        if opacity <= 0. || r.width <= 0. || r.height <= 0. {
            return Ok(());
        }
        let bounds = rounded(r, radius.min(r.width.min(r.height) * 0.5));
        let alpha = opacity * c.opacity;
        // SAFETY: 图案和纯色都由同一实时轮廓裁剪，画刷与当前目标属于同一设备。
        unsafe {
            match surface {
                Some(Surface::Canvas(canvas)) => {
                    let brush = self.pattern(c, canvas, r, alpha)?;
                    self.dc.FillRoundedRectangle(&bounds, &brush);
                }
                _ => {
                    let color = match surface {
                        Some(Surface::Color(color)) => *color,
                        _ => fallback,
                    };
                    self.dc
                        .FillRoundedRectangle(&bounds, self.ink(color, alpha));
                }
            }
        }
        Ok(())
    }

    pub(super) fn feedback(
        &mut self,
        c: &DrawCommand<'_>,
        r: Rect,
        radius: f32,
        states: &States,
        opacity: f32,
    ) -> Result<()> {
        // 两层按同一反馈弹簧依次叠入，快速移出或反向时无需再记录画布。
        for (surface, t) in [
            (&states.hover, c.button_feedback.min(1.)),
            (&states.pressed, (c.button_feedback - 1.).max(0.)),
        ] {
            if let Some(surface) = surface {
                let alpha = opacity * t;
                self.part(c, r, radius, Some(surface), Color::TEXT_PRIMARY, alpha)?;
            }
        }
        Ok(())
    }

    pub(super) fn base(
        &mut self,
        c: &DrawCommand<'_>,
        r: Rect,
        radius: f32,
        states: &States,
        accent: Option<Color>,
    ) -> Result<()> {
        let opacity = 1. + c.button_state.min(0.);
        if let Some(surface) = &states.background {
            self.part(c, r, radius, Some(surface), Color::SURFACE_SUBTLE, opacity)?;
        } else {
            // SAFETY: 沿用内置按钮、开关和滑块的反馈画刷。
            unsafe {
                self.dc
                    .FillRoundedRectangle(&rounded(r, radius), self.surface(accent, c));
            }
        }
        Ok(())
    }
}
