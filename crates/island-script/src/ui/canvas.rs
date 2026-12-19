use super::{
    options::{Finite, Options, axis, color, number, read_array},
    tree::leaf,
};
use island_core::view::{
    Canvas, CanvasBrush, CanvasGradient, CanvasOp, CanvasScroll, Color, GradientKind,
    MAX_GRADIENT_STOPS, Rect, ViewKind,
};
use mlua::{AnyUserData, Error, Function, Lua, Result, Table, UserData, UserDataMethods, Value};
use std::{mem, num::NonZeroU16, sync::Arc};

#[derive(Default)]
struct Graphics {
    ops: Vec<CanvasOp>,
    depth: u8,
}

fn point(p: Table) -> Result<(f32, f32)> {
    Ok((
        axis(&p, "x", 1)?.ok_or_else(|| Error::runtime("missing point x"))?,
        axis(&p, "y", 2)?.ok_or_else(|| Error::runtime("missing point y"))?,
    ))
}

fn bounds(x: Finite, y: Finite, w: Finite, h: Finite) -> Result<Rect> {
    let r = Rect::new(x.0, y.0, w.0, h.0);
    if r.width < 0. || r.height < 0. || !r.right().is_finite() || !r.bottom().is_finite() {
        return Err(Error::runtime(
            "expected finite bounds with nonnegative size",
        ));
    }
    Ok(r)
}

fn radius(x: Finite, y: Finite, r: Finite) -> Result<f32> {
    // 圆心和半径各自有限，相加得到的圆周坐标仍可能溢出。
    if r.0 <= 0. || !(x.0.abs().max(y.0.abs()) + r.0).is_finite() {
        return Err(Error::runtime(
            "expected a positive radius and finite circle bounds",
        ));
    }
    Ok(r.0)
}

fn width(opts: &Options, allow_zero: bool) -> Result<f32> {
    let width = opts.number("width")?.unwrap_or(1.);
    // 旧版 line、path 和 fill 接受零线宽，只有新增的曲线要求正线宽。
    if width < 0. {
        return Err(Error::runtime("stroke width must be nonnegative"));
    }
    if !allow_zero && width == 0. {
        return Err(Error::runtime("stroke width must be positive"));
    }
    Ok(width)
}

fn brush(opts: &Options) -> Result<CanvasBrush> {
    Ok(match opts.get("color")? {
        None => Color::TEXT_PRIMARY.into(),
        Some(Value::String(s)) => color(&s.to_str()?)?.into(),
        Some(Value::UserData(g)) => {
            CanvasBrush::Gradient(g.borrow::<Arc<CanvasGradient>>()?.clone())
        }
        _ => return Err(Error::runtime("expected a color or canvas gradient")),
    })
}

fn gradient(lua: &Lua, kind: GradientKind, stops: Table) -> Result<AnyUserData> {
    if !(2..=MAX_GRADIENT_STOPS).contains(&stops.raw_len()) {
        return Err(Error::runtime("gradient requires 2–16 stops"));
    }
    let mut previous = -1.;
    let stops = read_array(stops, |stop: Table| {
        let t = number(stop.raw_get(1)?)?;
        // 范围按原值检查；转成 D2D 色标后仍须严格递增。
        if !(0. ..=1.).contains(&t) || t as f32 <= previous {
            return Err(Error::runtime(
                "gradient offsets must increase within [0, 1]",
            ));
        }
        previous = t as f32;
        Ok((previous, color(&stop.raw_get::<String>(2)?)?))
    })?;
    lua.create_any_userdata(Arc::new(CanvasGradient {
        kind,
        stops: stops.into_boxed_slice(),
    }))
}

impl UserData for Graphics {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method_mut(
            "line",
            |_, g, (x1, y1, x2, y2, opts): (Finite, Finite, Finite, Finite, Options)| {
                g.ops.push(CanvasOp::Line {
                    from: (x1.0, y1.0),
                    to: (x2.0, y2.0),
                    width: width(&opts, true)?,
                    color: brush(&opts)?,
                });
                Ok(())
            },
        );
        methods.add_method_mut(
            "rect",
            |_, g, (x, y, w, h, opts): (Finite, Finite, Finite, Finite, Options)| {
                let corner = opts.number("corner")?.unwrap_or_default();
                if corner < 0. {
                    return Err(Error::runtime("corner must be nonnegative"));
                }
                g.ops.push(CanvasOp::Rect {
                    rect: bounds(x, y, w, h)?,
                    corner,
                    color: brush(&opts)?,
                });
                Ok(())
            },
        );
        for (name, fill) in [("path", false), ("fill", true)] {
            methods.add_method_mut(name, move |_, g, (points, opts): (Table, Options)| {
                // 沿用旧点列的序列语义，忽略作者附在表上的元数据。
                let mut vertices = Vec::with_capacity(points.raw_len());
                for p in points.sequence_values::<Table>() {
                    vertices.push(point(p?)?);
                }
                g.ops.push(CanvasOp::Path {
                    points: vertices.into(),
                    width: width(&opts, true)?,
                    closed: fill || opts.get("closed")?.unwrap_or(false),
                    fill,
                    color: brush(&opts)?,
                });
                Ok(())
            });
        }
        methods.add_method_mut(
            "arc",
            |_, g, (x, y, r, start, sweep, opts): (Finite, Finite, Finite, Value, Value, Options)| {
                // 多圈起始角先取余，避免转 f32 时丢失圈内角度。
                let start = number(start)? % 360.;
                let sweep = number(sweep)?;
                if !start.is_finite() {
                    return Err(Error::runtime("arc start must be finite"));
                }
                if !(-360. ..=360.).contains(&sweep) {
                    return Err(Error::runtime("arc sweep must be in [-360, 360]"));
                }
                let sweep = sweep as f32;
                let radius = radius(x, y, r)?;
                let width = width(&opts, false)?;
                let color = brush(&opts)?;
                if sweep != 0. {
                    g.ops.push(CanvasOp::Arc {
                        center: (x.0, y.0),
                        radius,
                        start: start as f32,
                        sweep,
                        width,
                        color,
                    });
                }
                Ok(())
            },
        );
        methods.add_method_mut("bezier", |_, g, (points, opts): (Table, Options)| {
            if !matches!(points.raw_len(), 3 | 4) {
                return Err(Error::runtime("bezier requires 3 or 4 points"));
            }
            let p = read_array(points, point)?;
            g.ops.push(CanvasOp::Bezier {
                from: p[0],
                control1: p[1],
                control2: (p.len() == 4).then_some(p[2]),
                to: p[p.len() - 1],
                width: width(&opts, false)?,
                color: brush(&opts)?,
            });
            Ok(())
        });
        methods.add_method(
            "linear_gradient",
            |lua, _, (x1, y1, x2, y2, stops): (Finite, Finite, Finite, Finite, Table)| {
                let from = (x1.0, y1.0);
                let to = (x2.0, y2.0);
                if from == to || !(x2.0 - x1.0).hypot(y2.0 - y1.0).is_finite() {
                    return Err(Error::runtime("expected a nonzero finite gradient axis"));
                }
                gradient(lua, GradientKind::Linear { from, to }, stops)
            },
        );
        methods.add_method(
            "radial_gradient",
            |lua, _, (x, y, r, stops): (Finite, Finite, Finite, Table)| {
                gradient(
                    lua,
                    GradientKind::Radial {
                        center: (x.0, y.0),
                        radius: radius(x, y, r)?,
                    },
                    stops,
                )
            },
        );
        methods.add_function(
            "clip",
            |_,
             (recorder, x, y, w, h, draw): (
                AnyUserData,
                Finite,
                Finite,
                Finite,
                Finite,
                Function,
            )| {
                let rect = bounds(x, y, w, h)?;
                // 回调可在同一支画笔上继续嵌套；调用 Lua 期间不持有可变借用。
                let parent = recorder.borrow_mut_scoped(|g: &mut Self| {
                    if g.depth == 8 {
                        return Err(Error::runtime("clip nesting exceeds 8"));
                    }
                    g.depth += 1;
                    Ok(mem::take(&mut g.ops))
                })??;
                let result = draw.call::<()>(&recorder);
                recorder.borrow_mut_scoped(|g: &mut Self| {
                    g.depth -= 1;
                    let ops = mem::replace(&mut g.ops, parent);
                    // 即使插件用 pcall 捕获错误，也不保留失败作用域中的半幅画。
                    if result.is_ok() && !ops.is_empty() && rect.width > 0. && rect.height > 0. {
                        g.ops.push(CanvasOp::Clip {
                            rect,
                            ops: ops.into(),
                        });
                    }
                })?;
                result
            },
        );
    }
}

fn scroll(t: Table) -> Result<CanvasScroll> {
    let vertical = match t.get::<String>("axis")?.as_str() {
        "x" => false,
        "y" => true,
        _ => return Err(Error::runtime("canvas scroll axis must be x or y")),
    };
    let Value::Integer(ms @ 500..=60000) = t.get("period_ms")? else {
        return Err(Error::runtime(
            "canvas scroll period_ms must be an integer from 500 to 60000",
        ));
    };
    Ok(CanvasScroll {
        vertical,
        period_ms: NonZeroU16::new(ms as u16).expect("周期下限大于零"),
    })
}

pub(super) fn canvas(
    lua: &Lua,
    (w, h, draw, opts): (Finite, Finite, Function, Options),
    generation: u64,
) -> Result<AnyUserData> {
    if w.0 < 0. || h.0 < 0. {
        return Err(Error::runtime("canvas dimensions must be nonnegative"));
    }
    let scroll = opts.get("scroll")?.map(scroll).transpose()?;
    let instant = opts.instant_chart()?;
    let on_hover: Option<Function> = opts.get("on_hover")?;
    let mut g = Graphics::default();
    lua.scope(|scope| draw.call::<()>(scope.create_userdata_ref_mut(&mut g)?))?;
    let element = leaf(
        lua,
        &opts,
        ViewKind::Canvas(Canvas {
            width: w.0,
            height: h.0,
            ops: g.ops.into(),
            scroll,
            instant,
            hover: on_hover.is_some(),
            generation,
        }),
    )?;
    if let Some(on_hover) = on_hover {
        element.set_nth_user_value(2, on_hover)?;
    }
    Ok(element)
}
