use super::{Painter, blend, color, rect, rounded};
use island_core::{
    DrawCommand, TextMeasurer,
    layout::{Paint, Slot},
    theme::{
        Theme,
        palette::{Role, Usage},
    },
    view::{CanvasBrush, CanvasGradient, CanvasOp, Color, GradientKind, Rect},
};
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, Weak},
};
use windows::{
    Win32::{
        Foundation::E_INVALIDARG,
        Graphics::Direct2D::{Common::*, *},
    },
    core::Result,
};
use windows_numerics::Vector2;

#[derive(Default)]
pub(super) struct Cache {
    paths: HashMap<usize, (Weak<[CanvasOp]>, ID2D1PathGeometry)>,
    theme: Option<Weak<Theme>>,
    gradients: HashMap<(usize, Usage), (Weak<CanvasGradient>, ID2D1Brush)>,
    stops: Vec<D2D1_GRADIENT_STOP>,
}

impl Cache {
    pub(super) fn prune(&mut self) {
        self.paths.retain(|_, (ops, _)| ops.strong_count() > 0);
        self.gradients.retain(|_, (g, _)| g.strong_count() > 0);
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.paths.len() + self.gradients.len()
    }
}

fn point((x, y): (f32, f32)) -> Vector2 {
    Vector2::new(x, y)
}

type LastStops<'a> = Option<(&'a CanvasGradient, Usage, ID2D1GradientStopCollection1)>;

fn gradient_stops(
    dc: &ID2D1DeviceContext,
    g: &CanvasGradient,
    theme: Option<&Theme>,
    usage: Usage,
    stops: &mut Vec<D2D1_GRADIENT_STOP>,
) -> Result<ID2D1GradientStopCollection1> {
    if g.stops.len() < 2 || u32::try_from(g.stops.len()).is_err() {
        return Err(E_INVALIDARG.into());
    }
    // 仅新画刷需要转换，复用同一设备的暂存空间。
    stops.clear();
    stops.extend(g.stops.iter().map(|&(position, tint)| D2D1_GRADIENT_STOP {
        position,
        // 原色渐变从不查旧主题的 colors；只有显式引用才参与解析。
        color: color(
            if tint.role == Role::Raw {
                tint
            } else {
                tint.resolve(theme, usage)
            },
            1.,
        ),
    }));
    // SAFETY: 色标在创建时复制。输入为直通颜色，D2D 在 sRGB 中按预乘透明度插值。
    unsafe {
        dc.CreateGradientStopCollection(
            stops,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_BUFFER_PRECISION_8BPC_UNORM,
            D2D1_EXTEND_MODE_CLAMP,
            D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
        )
    }
}

fn gradient<'a>(
    dc: &ID2D1DeviceContext,
    g: &'a CanvasGradient,
    theme: Option<&Theme>,
    usage: Usage,
    last: &mut LastStops<'a>,
    scratch: &mut Vec<D2D1_GRADIENT_STOP>,
) -> Result<ID2D1Brush> {
    // 一次画布回放只借用上次新建的色标；中心、半径和方向仍由各自的画刷决定。
    let stops = match last {
        Some((prev, u, stops)) if *u == usage && prev.stops == g.stops => &*stops,
        _ => {
            &last
                .insert((g, usage, gradient_stops(dc, g, theme, usage, scratch)?))
                .2
        }
    };
    // SAFETY: 色标集合与画刷在同一设备上创建，画刷持有集合引用。
    unsafe {
        Ok(match g.kind {
            GradientKind::Linear { from, to } => dc
                .CreateLinearGradientBrush(
                    &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: point(from),
                        endPoint: point(to),
                    },
                    None,
                    stops,
                )?
                .into(),
            GradientKind::Radial { center, radius } => dc
                .CreateRadialGradientBrush(
                    &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                        center: point(center),
                        radiusX: radius,
                        radiusY: radius,
                        ..Default::default()
                    },
                    None,
                    stops,
                )?
                .into(),
        })
    }
}

fn geometry(dc: &ID2D1DeviceContext, op: &CanvasOp) -> Result<ID2D1PathGeometry> {
    // SAFETY: 每条路径只写一次，BeginFigure / EndFigure 成对，Close 成功后才加入缓存。
    unsafe {
        let path = dc.GetFactory()?.CreatePathGeometry()?;
        let sink = path.Open()?;
        match *op {
            CanvasOp::Path {
                ref points, fill, ..
            } => {
                let (&first, tail) = points.split_first().ok_or(E_INVALIDARG)?;
                sink.BeginFigure(
                    point(first),
                    if fill {
                        D2D1_FIGURE_BEGIN_FILLED
                    } else {
                        D2D1_FIGURE_BEGIN_HOLLOW
                    },
                );
                for &p in tail {
                    sink.AddLine(point(p));
                }
            }
            CanvasOp::Arc {
                center,
                radius,
                start,
                sweep,
                ..
            } => {
                // 先以双精度计算端点，避免起始角加近整圈扫角时舍入成整圈。
                let (start, sweep, r) = (f64::from(start), f64::from(sweep), f64::from(radius));
                let at = |degrees: f64| {
                    let (sin, cos) = degrees.to_radians().sin_cos();
                    Vector2::new(
                        (f64::from(center.0) + r * cos) as f32,
                        (f64::from(center.1) + r * sin) as f32,
                    )
                };
                let arc = |end| D2D1_ARC_SEGMENT {
                    point: at(end),
                    size: D2D_SIZE_F {
                        width: radius,
                        height: radius,
                    },
                    rotationAngle: 0.,
                    sweepDirection: if sweep > 0. {
                        D2D1_SWEEP_DIRECTION_CLOCKWISE
                    } else {
                        D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE
                    },
                    arcSize: D2D1_ARC_SIZE_SMALL,
                };
                sink.BeginFigure(at(start), D2D1_FIGURE_BEGIN_HOLLOW);
                // D2D 会忽略首尾重合的弧段。大弧对半分，确保每段两端分离。
                if sweep.abs() > 180. {
                    sink.AddArc(&arc(start + sweep * 0.5));
                }
                sink.AddArc(&arc(start + sweep));
            }
            CanvasOp::Bezier {
                from,
                control1,
                control2,
                to,
                ..
            } => {
                sink.BeginFigure(point(from), D2D1_FIGURE_BEGIN_HOLLOW);
                if let Some(second) = control2 {
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: point(control1),
                        point2: point(second),
                        point3: point(to),
                    });
                } else {
                    sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                        point1: point(control1),
                        point2: point(to),
                    });
                }
            }
            _ => unreachable!("只有路径和曲线需要几何资源"),
        }
        sink.EndFigure(if matches!(op, CanvasOp::Path { closed: true, .. }) {
            D2D1_FIGURE_END_CLOSED
        } else {
            D2D1_FIGURE_END_OPEN
        });
        sink.Close()?;
        Ok(path)
    }
}

#[test]
fn canvas_large_arcs_keep_their_length_in_both_directions() -> Result<()> {
    use crate::{
        native::Apartment,
        render::{Pipeline, TextLayouts},
    };

    let _apartment = Apartment::init()?;
    let gpu = Pipeline::new(TextLayouts::new()?, 1.)?;
    for start in (-360..=360).step_by(30) {
        for sweep in [359.99997, -359.99997, 270., -270., 180.01, -180.01] {
            let op = CanvasOp::Arc {
                center: (11., 11.),
                radius: 8.,
                start: start as f32,
                sweep,
                width: 1.,
                color: Color::TEXT_PRIMARY.into(),
            };
            let path = geometry(&gpu.painter.dc, &op)?;
            // SAFETY: 路径已关闭，在创建设备的线程按本地 DIP 测量。
            let length = unsafe { path.ComputeLength(None, 0.001)? };
            let expected = 8. * sweep.abs().to_radians();
            assert!(
                (length - expected).abs() < 0.02,
                "{start}° {sweep}°: {length} != {expected}"
            );
        }
    }
    Ok(())
}

impl Painter {
    pub(super) fn canvas(
        &mut self,
        bounds: Rect,
        ops: &Arc<[CanvasOp]>,
        c: &DrawCommand<'_>,
    ) -> Result<()> {
        // SAFETY: 所有裁剪都在画布本地变换下嵌套，资源创建失败也先逐层恢复再返回。
        unsafe {
            self.dc
                .PushAxisAlignedClip(&rect(bounds), D2D1_ANTIALIAS_MODE_ALIASED);
            let mut last = None;
            let result = ops
                .iter()
                .try_for_each(|op| self.canvas_op(ops, op, c, &mut last));
            self.dc.PopAxisAlignedClip();
            result
        }
    }

    fn canvas_op<'a>(
        &mut self,
        ops: &Arc<[CanvasOp]>,
        op: &'a CanvasOp,
        c: &DrawCommand<'_>,
        last: &mut LastStops<'a>,
    ) -> Result<()> {
        let paint = match op {
            CanvasOp::Clip { rect, ops } => return self.canvas(*rect, ops, c),
            CanvasOp::Path { points, .. } if points.is_empty() => return Ok(()),
            CanvasOp::Line { color, .. }
            | CanvasOp::Rect { color, .. }
            | CanvasOp::Arc { color, .. }
            | CanvasOp::Bezier { color, .. }
            | CanvasOp::Path { color, .. } => color,
        };
        let usage = match op {
            CanvasOp::Rect { .. } | CanvasOp::Path { fill: true, .. } => Usage::Fill,
            _ => Usage::Stroke,
        };
        let dc = &self.dc;
        let cache = &mut self.canvas_cache;
        // SAFETY: 所有画刷和几何资源都由当前设备创建；每次绘制重新指定 View 透明度。
        unsafe {
            let brush: &ID2D1Brush = match paint {
                CanvasBrush::Solid(tint) => {
                    let ink = if c.path.slot == Slot::Overflow {
                        // 更多入口只让三点随交互反馈过渡到主前景色，不画按钮底。
                        blend(
                            self.layouts.tint(*tint, Usage::Icon),
                            self.layouts.tint(Color::TEXT_PRIMARY, Usage::Text),
                            c.button_feedback.min(1.),
                            c.opacity,
                        )
                    } else {
                        color(self.layouts.tint(*tint, usage), c.opacity)
                    };
                    self.solid.SetColor(&ink);
                    &self.solid
                }
                CanvasBrush::Gradient(g) => {
                    // 换主题或切换系统明暗时，同一画布也须重新解析色标。
                    let theme = self.layouts.theme();
                    if cache.theme.as_ref().map(Weak::as_ptr) != theme.as_ref().map(Arc::as_ptr) {
                        cache.gradients.clear();
                        cache.theme = theme.as_ref().map(Arc::downgrade);
                    }
                    let key = (Arc::as_ptr(g) as usize, usage);
                    let entry = cache.gradients.entry(key);
                    let (_, brush) = match entry {
                        Entry::Occupied(entry) => entry.into_mut(),
                        Entry::Vacant(entry) => {
                            let brush =
                                gradient(dc, g, theme.as_deref(), usage, last, &mut cache.stops)?;
                            entry.insert((Arc::downgrade(g), brush))
                        }
                    };
                    brush.SetOpacity(c.opacity);
                    brush
                }
            };
            match *op {
                CanvasOp::Line {
                    from, to, width, ..
                } => dc.DrawLine(point(from), point(to), brush, width, None),
                CanvasOp::Rect {
                    rect: r, corner, ..
                } => {
                    // 铺满图块的矩形与裁剪框共用像素边界，避免拼接处二次抗锯齿露底。
                    if corner == 0.
                        && let Paint::Canvas(tile) = c.paint
                        && tile.scroll.is_some()
                        && r.contains(0., 0.)
                        && r.contains(tile.width, tile.height)
                    {
                        let aa = dc.GetAntialiasMode();
                        dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
                        dc.FillRectangle(&rect(r), brush);
                        dc.SetAntialiasMode(aa);
                    } else {
                        dc.FillRoundedRectangle(&rounded(r, corner), brush);
                    }
                }
                // 起终点重合的 D2D 弧段为空，整圆用椭圆图元，避免接缝。
                CanvasOp::Arc {
                    center,
                    radius,
                    sweep,
                    width,
                    ..
                } if sweep.abs() == 360. => {
                    dc.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: point(center),
                            radiusX: radius,
                            radiusY: radius,
                        },
                        brush,
                        width,
                        None,
                    );
                }
                CanvasOp::Path { width, .. }
                | CanvasOp::Arc { width, .. }
                | CanvasOp::Bezier { width, .. } => {
                    // 指令在不可变切片内地址稳定，Weak 防止缓存清理前地址被复用。
                    let entry = cache.paths.entry(std::ptr::from_ref(op) as usize);
                    let (_, path) = match entry {
                        Entry::Occupied(entry) => entry.into_mut(),
                        Entry::Vacant(entry) => {
                            entry.insert((Arc::downgrade(ops), geometry(dc, op)?))
                        }
                    };
                    if matches!(op, CanvasOp::Path { fill: true, .. }) {
                        dc.FillGeometry(&*path, brush, None);
                    } else {
                        dc.DrawGeometry(&*path, brush, width, None);
                    }
                }
                CanvasOp::Clip { .. } => unreachable!(),
            }
        }
        Ok(())
    }
}
