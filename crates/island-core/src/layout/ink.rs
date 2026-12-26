use super::*;
use std::collections::HashMap;

/// 遍历时按值传递。离开栈或按钮后，兄弟节点继续使用原来的底面和前景。
#[derive(Clone, Copy)]
pub(super) struct Ink<'a> {
    pub button: Option<&'a NodeId>,
    pub in_control: bool,
    pub accent: Color,
    pub disabled: bool,
    foreground: Option<Color>,
}

impl<'a> Ink<'a> {
    pub fn new(accent: Color) -> Self {
        Self {
            button: None,
            in_control: false,
            accent,
            disabled: false,
            foreground: None,
        }
    }

    pub fn stack(mut self, common: &Common) -> Self {
        if common.surface != SurfaceId::Root {
            self.accent.surface = common.surface;
            if !self.disabled {
                self.foreground = None;
            }
        }
        if let Some(tint) = common.tint {
            self.accent = self.color(tint);
        }
        self
    }

    pub fn button(mut self, id: &'a NodeId, options: &Button, m: &Measure<'_>) -> Self {
        self.button = Some(id);
        self.disabled |= options.disabled;
        let style = m.controls().button.appearance(options.bounds);
        // plain 常态没有自己的底色，沿用上级前景；选中和禁用仍可分别指定配套色。
        if self.disabled {
            self.foreground = m.control_color(style.disabled_foreground);
        } else if options.selected && style.selected_foreground.is_some() {
            self.foreground = m.control_color(style.selected_foreground);
        } else if !options.plain {
            self.foreground = m.control_color(style.foreground);
        }
        self
    }

    pub fn color(self, color: Color) -> Color {
        if color.role == Role::Accent {
            // 自动徽标已在 C.accent 上叠乘透明度，替换为局部强调色时须保留这层衰减。
            let alpha = u16::from(self.accent.a) * u16::from(color.a);
            Color {
                a: ((alpha + 127) / 255) as u8,
                ..self.accent
            }
        } else {
            Color {
                surface: self.accent.surface,
                ..color
            }
        }
    }

    /// 禁用覆盖显式色。其余情况依次取子项、控件、底面前景，根底面留给字号角色。
    pub fn foreground(self, explicit: Option<Color>, disabled: Color) -> Option<Color> {
        let surface = self.accent.surface;
        if self.disabled {
            let fallback = if surface == SurfaceId::Root {
                disabled
            } else {
                Color {
                    role: Role::Disabled,
                    ..disabled
                }
            };
            return Some(self.color(self.foreground.unwrap_or(fallback)));
        }
        explicit
            .or(self.foreground)
            .map(|c| self.color(c))
            .or_else(|| (surface != SurfaceId::Root).then(|| Color::on_surface(surface)))
    }

    pub fn text(self, text: &mut Text) {
        text.color = self.foreground(text.color, Color::TEXT_DISABLED);
        if self.disabled {
            // 局部画刷和进度着色都优先于整段颜色，禁用时一并撤掉。
            text.spans = Arc::default();
            text.fill_color = None;
            return;
        }
        text.fill_color = text.fill_color.map(|c| self.color(c));
        if text
            .spans
            .iter()
            .any(|s| s.color.is_some_and(|c| self.color(c) != c))
        {
            for span in Arc::make_mut(&mut text.spans) {
                span.color = span.color.map(|c| self.color(c));
            }
        }
    }

    pub fn canvas(self, canvas: &Canvas) -> Canvas {
        let mut canvas = canvas.clone();
        canvas.hover &= !self.disabled;
        // 只在重排时改写需要继承颜色的画刷。普通画布继续共享插件录制的整棵指令树。
        if self.accent != Color::semantic(Role::Accent) {
            self.apply(&mut canvas.ops, &mut HashMap::new());
        }
        canvas
    }

    fn canvas_color(self, c: Color) -> Color {
        // 画布的普通色值不随底面变化；旧主题的纯色查表仍由绘制端处理。
        if c.role == Role::Raw {
            c
        } else {
            self.color(c)
        }
    }

    fn apply(
        self,
        ops: &mut Arc<[CanvasOp]>,
        gradients: &mut HashMap<*const CanvasGradient, Arc<CanvasGradient>>,
    ) -> bool {
        let mut changed = false;
        for i in 0..ops.len() {
            let mut op = ops[i].clone();
            match &mut op {
                CanvasOp::Clip { ops, .. } => {
                    if !self.apply(ops, gradients) {
                        continue;
                    }
                }
                CanvasOp::Line { color, .. }
                | CanvasOp::Rect { color, .. }
                | CanvasOp::Path { color, .. }
                | CanvasOp::Arc { color, .. }
                | CanvasOp::Bezier { color, .. } => match color {
                    CanvasBrush::Solid(c) => {
                        let local = self.canvas_color(*c);
                        if local == *c {
                            continue;
                        }
                        *c = local;
                    }
                    CanvasBrush::Gradient(g) => {
                        // 同一画刷可跨裁剪复用。每张画布只派生一份色标，保留绘制端按地址缓存的能力。
                        let local = gradients.entry(Arc::as_ptr(g)).or_insert_with(|| {
                            let mut local = g.clone();
                            for (j, &(_, c)) in g.stops.iter().enumerate() {
                                let tint = self.canvas_color(c);
                                if tint != c {
                                    Arc::make_mut(&mut local).stops[j].1 = tint;
                                }
                            }
                            local
                        });
                        if Arc::ptr_eq(g, local) {
                            continue;
                        }
                        *g = local.clone();
                    }
                },
            }
            Arc::make_mut(ops)[i] = op;
            changed = true;
        }
        changed
    }
}

impl Measure<'_> {
    // 主题给定的控件前景已经是最终颜色，不能再当成业务文字种子校正。旧主题保留换色表。
    pub(super) fn control_color(&self, color: Option<Color>) -> Option<Color> {
        color.map(|c| {
            if c.role == Role::Raw && self.theme.as_ref().is_some_and(|t| t.palette.is_some()) {
                Color {
                    role: Role::Fixed,
                    ..c
                }
            } else {
                c
            }
        })
    }
}
