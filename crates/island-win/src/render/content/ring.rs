use super::*;
use island_core::theme::controls::RingStyle;

// 固定半径路径只由量程和段数决定。尺寸、方向、起点和逐帧读数均不进入缓存键。
const RADIUS: f32 = 64.;

fn track(dc: &ID2D1DeviceContext, count: u8, step: f32, arc: f32) -> Result<ID2D1PathGeometry> {
    let point = |degrees: f32| {
        let (sin, cos) = degrees.to_radians().sin_cos();
        Vector2::new(RADIUS * sin, -RADIUS * cos)
    };
    // SAFETY: 每段都是独立的开弧，接收器关闭成功后才缓存只读路径。
    unsafe {
        let path = dc.GetFactory()?.CreatePathGeometry()?;
        let sink = path.Open()?;
        for i in 0..count {
            let start = f32::from(i) * step;
            sink.BeginFigure(point(start), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: point(start + arc),
                size: D2D_SIZE_F {
                    width: RADIUS,
                    height: RADIUS,
                },
                rotationAngle: 0.,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if arc > 180. {
                    D2D1_ARC_SIZE_LARGE
                } else {
                    D2D1_ARC_SIZE_SMALL
                },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
        }
        sink.Close()?;
        Ok(path)
    }
}

impl Painter {
    pub(super) fn ring(
        &mut self,
        p: Ring,
        c: &DrawCommand<'_>,
        r: Rect,
        style: &RingStyle,
    ) -> Result<()> {
        let dc = self.dc.clone();
        let side = r.height.min(r.width);
        if c.scale <= 1e-4 || side <= 0. {
            return Ok(());
        }
        let stroke = p.stroke(side / c.scale) * c.scale;
        let radius = ((side - stroke) * 0.5).max(0.);
        let (x, y) = r.center();
        let count = p.segments.clamp(1, Ring::MAX_SEGMENTS);
        let n = f32::from(count);
        let range: f32 = if p.gauge { 270. } else { 360. };
        let value = c.progress.unwrap_or(p.value);
        let orbit = D2D1_ELLIPSE {
            point: Vector2::new(x, y),
            radiusX: radius,
            radiusY: radius,
        };
        let round = p.round && count == 1 && radius > 0.;
        // 分数 DPI 下外缘可能落在半个像素上。只给裁剪留白，圆心和笔画尺寸不变。
        let bounds = if round { r.outset(1.) } else { r };
        // 仪表两端内收至圆头与量程边界相切，粗笔画也保留 90° 开口。
        let inset = if round && p.gauge {
            (stroke * 0.5 / radius).min(1.).asin().to_degrees()
        } else {
            0.
        };
        // 整圈首尾也留缝；仪表只留内部缝，两端精确落在量程边界。
        let gap = if count == 1 {
            0.
        } else {
            (range / n * 0.2).min(6.)
        };
        let step = (range - 2. * inset + if p.gauge { gap } else { 0. }) / n;
        let arc = step - gap;
        // 连续圆头直接裁剪整圆，不能复用平头仪表的固定开口。
        let gauge_path = p.gauge && !round;
        let (shape, index) = (usize::from(gauge_path), usize::from(count - 1));
        if (gauge_path || count > 1) && self.ring_paths[shape][index].is_none() {
            self.ring_paths[shape][index] = Some(track(&dc, count, step, arc)?);
        }
        let path = if let Some(path) = self.ring_paths[shape][index].as_ref() {
            let s = radius / RADIUS;
            if s <= 0. {
                return Ok(());
            }
            let transform = Matrix3x2::scale(if p.clockwise { s } else { -s }, s)
                * Matrix3x2::rotation(p.start_angle)
                * Matrix3x2::translation(x, y);
            Some((path.clone(), transform, stroke / s))
        } else {
            None
        };
        // SAFETY: 上下文和缓存路径同属 UI 线程；绘制后恢复单位变换，所有遮罩按逆序弹出。
        unsafe {
            let draw = |brush: &ID2D1Brush| {
                if let Some((ref path, transform, width)) = path {
                    dc.SetTransform(&transform);
                    dc.DrawGeometry(path, brush, width, None);
                    dc.SetTransform(&Matrix3x2::identity());
                } else {
                    dc.DrawEllipse(&orbit, brush, stroke, None);
                }
            };
            for (t, tint, surface) in [
                (1., None, &style.background),
                (value, Some(p.color.unwrap_or(c.accent)), &style.fill),
            ] {
                // 零值不留圆点，满环走无接缝的整圆。
                if t <= 0. || (radius <= 0. && t < 1.) {
                    continue;
                }
                let full = t >= 1. && !(round && p.gauge);
                // 圆头与弧身重叠，整层统一叠加透明度。
                let pattern;
                let (brush, opacity): (&ID2D1Brush, f32) = if let Some(Surface::Canvas(canvas)) =
                    surface
                {
                    let area = if let Some((_, _, width)) = path {
                        let outer = RADIUS + width * 0.5;
                        Rect::new(-outer, -outer, 2. * outer, 2. * outer)
                    } else {
                        Rect::around(r.midpoint(), Size::new(side, side))
                    };
                    let layer = round && !full;
                    pattern = self.pattern(c, canvas, area, if layer { 1. } else { c.opacity })?;
                    if path.is_some() {
                        // 抵消分段路径的起点旋转和逆时针镜像，换量程时画布仍固定在表盘上。
                        let mut matrix = Matrix3x2::identity();
                        pattern.GetTransform(&mut matrix);
                        let flip = if p.clockwise { 1. } else { -1. };
                        pattern.SetTransform(
                            &(matrix
                                * Matrix3x2::rotation(-p.start_angle)
                                * Matrix3x2::scale(flip, 1.)),
                        );
                    }
                    (&pattern, if layer { c.opacity } else { 1. })
                } else {
                    let tint = match surface {
                        Some(Surface::Color(color)) => self.layouts.control(*color),
                        _ => match tint {
                            // 弧线与直条共用数据配色，显式指定的用途由 resolve 优先采用。
                            Some(fill) => self.layouts.tint(fill, Usage::Series),
                            None => wash(
                                self.layouts.theme().as_deref(),
                                c.accent.surface,
                                Color::SURFACE_SUBTLE,
                            ),
                        },
                    };
                    let mut ink = color(tint, c.opacity);
                    let opacity = if round && !full {
                        std::mem::replace(&mut ink.a, 1.)
                    } else {
                        1.
                    };
                    self.solid.SetColor(&ink);
                    (&self.solid, opacity)
                };
                if full {
                    draw(brush);
                    continue;
                }
                // 按有效弧长插值，跳过缝隙。逆时针区间从终点起算。
                let units = t * n;
                let sweep = units.floor() * step + units.fract() * arc;
                let start = if p.clockwise {
                    p.start_angle + inset
                } else {
                    p.start_angle - inset - sweep
                }
                .rem_euclid(360.);
                let patterned = matches!(surface, Some(Surface::Canvas(_)));
                if round && (opacity < 1. || patterned) {
                    dc.PushLayer(
                        &D2D1_LAYER_PARAMETERS1 {
                            contentBounds: rect(bounds),
                            opacity,
                            ..Default::default()
                        },
                        None,
                    );
                }
                let legacy = path.is_none() && p.start_angle == 0. && p.clockwise;
                self.clip_arc(bounds, start, sweep, legacy, || draw(brush));
                if round {
                    // 画布自身也可能半透明。圆头在隔离层内覆盖重合像素，避免叠色。
                    let blend = dc.GetPrimitiveBlend();
                    if patterned {
                        dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY);
                    }
                    for angle in [start, start + sweep] {
                        let (sin, cos) = angle.to_radians().sin_cos();
                        dc.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: Vector2::new(x + radius * sin, y - radius * cos),
                                radiusX: stroke * 0.5,
                                radiusY: stroke * 0.5,
                            },
                            brush,
                        );
                    }
                    if patterned {
                        dc.SetPrimitiveBlend(blend);
                    }
                    if opacity < 1. || patterned {
                        dc.PopLayer();
                    }
                }
            }
        }
        Ok(())
    }

    fn clip_arc(&self, r: Rect, mut start: f32, sweep: f32, legacy: bool, draw: impl Fn()) {
        let dc = &self.dc;
        let (x, y) = r.center();
        let side = r.width.min(r.height);
        // SAFETY: 裁剪与遮罩按逆序弹出，绘制期间不切换目标。
        unsafe {
            let end = start + sweep;
            // 以竖直直径拆成至多三块。整半圆只需裁剪，部分半圆取起止半平面的交集。
            while start < end {
                let half = (start / 180.).floor();
                let bounds = rect(Rect::new(
                    if half % 2. == 0. { x } else { r.x },
                    r.y,
                    r.width * 0.5,
                    r.height,
                ));
                let mask = |rotation, layer: &ID2D1Layer| {
                    let mut mask = D2D1_LAYER_PARAMETERS1 {
                        contentBounds: if legacy { bounds } else { rect(r) },
                        geometricMask: ManuallyDrop::new(Some(self.semicircle.clone())),
                        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                        maskTransform: Matrix3x2::scale(side, side)
                            * Matrix3x2::rotation(rotation)
                            * Matrix3x2::translation(x, y),
                        opacity: 1.,
                        ..Default::default()
                    };
                    dc.PushLayer(&mask, layer);
                    ManuallyDrop::drop(&mut mask.geometricMask);
                };
                let boundary = (half + 1.) * 180.;
                let head = start > half * 180.;
                let tail = end <= boundary;
                // 分数 DPI 下相接的遮罩不能各自抗锯齿，否则直径上会漏出背轨。
                // 传统整圈的起点没有相邻遮罩，保留原来的半圆边界覆盖率。
                let clip = !legacy || !tail;
                if clip {
                    dc.PushAxisAlignedClip(&bounds, D2D1_ANTIALIAS_MODE_ALIASED);
                }
                if head {
                    mask(start + 90., &self.mask_layers[0]);
                }
                if tail {
                    mask(end - 90., &self.mask_layers[1]);
                }
                draw();
                if tail {
                    dc.PopLayer();
                }
                if head {
                    dc.PopLayer();
                }
                if clip {
                    dc.PopAxisAlignedClip();
                }
                start = boundary;
            }
        }
    }
}
