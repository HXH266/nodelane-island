use super::*;
use island_core::{
    layout::ViewPath,
    scene::BlobId,
    theme::controls::{ButtonAppearance, States},
    view::Canvas,
};

struct ButtonEdge {
    blob: BlobId,
    owner: Owner,
    path: ViewPath,
    region: Region,
    strokes: [(f32, D2D1_COLOR_F); 3],
}

#[derive(Default)]
pub(super) struct Cache {
    theme: Weak<Theme>,
    brushes: HashMap<usize, ID2D1ImageBrush>,
    edges: Vec<ButtonEdge>,
}

impl Cache {
    pub(super) fn prune(&mut self) {
        if self.theme.strong_count() == 0 {
            self.brushes.clear();
        }
    }
}

impl Painter {
    pub(super) fn button_edge(
        &mut self,
        c: &DrawCommand<'_>,
        region: Region,
        bounds: bool,
        style: &ButtonAppearance,
    ) {
        let r = region.rect;
        let width = (style.border_width.unwrap_or(1.5) * c.scale).min(r.width.min(r.height) * 0.5);
        // 显式边线独立响应选中动画，关闭选中描边不应把它一起关掉。
        let selected = if width > 0. || bounds && style.edge.is_some() {
            c.button_state.max(0.)
        } else {
            0.
        };
        let feedback = if bounds {
            c.button_feedback * (1. + c.button_state.min(0.))
        } else {
            0.
        };
        if selected == 0. && feedback == 0. {
            return;
        }
        let tint = style.border.map_or_else(
            || {
                self.layouts
                    .tint(Color::on_surface(c.accent.surface), Usage::Text)
            },
            |tint| self.layouts.control(tint),
        );
        let alpha = if style.border.is_some() { 1. } else { 0.8 };
        let border = color(tint, c.opacity * selected * alpha);
        if !bounds {
            // SAFETY: 普通按钮仍在内容之前绘制选中内描边，画刷属于当前设备。
            unsafe {
                self.dc.DrawRoundedRectangle(
                    &rounded(r.outset(-width * 0.5), (c.radius - width * 0.5).max(0.)),
                    self.brush(border),
                    width,
                    None,
                );
            }
            return;
        }
        let (outer, inner) = match style.edge {
            // 显式透明也跳过旧主题换色，避免被映射回不透明色。
            Some(edge) if edge.a == 0 => Default::default(),
            Some(edge) => {
                // 反馈弹簧在悬停时为 1，按下时为 2；按下或选中取完整主题色。
                let strength = selected.max(feedback * 0.5);
                (
                    color(self.layouts.control(edge), c.opacity * strength),
                    D2D1_COLOR_F::default(),
                )
            }
            // 满幅子图可能盖住底色或与描边同色，缺省时保留明暗双线。
            None => (
                color(Color::TEXT_PRIMARY, (border.a + c.opacity * feedback) * 0.3),
                color(
                    Color::ISLAND_BG,
                    border.a * 0.5 + c.opacity * feedback * 0.2,
                ),
            ),
        };
        let line = c.scale * selected.max(feedback).min(1.);
        let strokes = [(width * selected, border), (line, outer), (line, inner)];
        if !strokes.iter().any(|(width, ink)| *width > 0. && ink.a > 0.) {
            return;
        }
        self.control_cache.edges.push(ButtonEdge {
            blob: *c.blob,
            owner: c.owner.clone(),
            path: c.path.clone(),
            region,
            strokes,
        });
    }

    pub(in crate::render) fn finish_buttons(
        &mut self,
        next: Option<&DrawCommand<'_>>,
        layers: &Layers,
        index: usize,
    ) -> Result<()> {
        // 图元按树序到达。先结束当前子树再画兄弟节点，避免选中描边穿过上层遮挡。
        while let Some(edge) = self.control_cache.edges.last() {
            if next.is_some_and(|c| {
                c.blob == &edge.blob
                    && c.owner == &edge.owner
                    && c.path.slot == edge.path.slot
                    && c.path.children.len() > edge.path.children.len()
                    && c.path.children.starts_with(&edge.path.children)
            }) {
                break;
            }
            let edge = self.control_cache.edges.pop().expect("栈顶按钮仍在");
            self.clipped(edge.region, layers, index, |p| {
                let mut r = edge.region.rect;
                // SAFETY: 延迟描边复用当前内容层，先撤掉最后一个子项的局部变换。
                unsafe {
                    p.dc.SetTransform(&Matrix3x2::identity());
                    for (width, ink) in edge.strokes {
                        // 整框描边在内容之上，极大的主题线宽也须为正文保留空间。
                        let width = width.min(r.width.min(r.height) * 0.25);
                        if width > 0. && ink.a > 0. {
                            p.dc.DrawRectangle(
                                &rect(r.outset(-width * 0.5)),
                                p.brush(ink),
                                width,
                                None,
                            );
                            r = r.outset(-width);
                        }
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    pub(in crate::render) fn discard_button_edges(&mut self) {
        self.control_cache.edges.clear();
    }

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
                        Some(Surface::Color(color)) => self.layouts.control(*color),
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
        // plain 和分段选项没有常态按钮底，主题未指定反馈时仍保留内置悬停、按下层。
        if states.hover.is_none() && states.pressed.is_none() {
            if c.button_feedback > 0.
                && (matches!(c.paint, Paint::Choice(_))
                    || matches!(c.paint, Paint::Button(b) if b.plain))
            {
                let tint = self
                    .layouts
                    .tint(Color::on_surface(c.accent.surface), Usage::Text);
                self.part(c, r, radius, None, tint, 0.06 * c.button_feedback * opacity)?;
            }
            return Ok(());
        }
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
