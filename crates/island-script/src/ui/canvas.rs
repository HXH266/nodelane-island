use super::{
    options::{Finite, Options, axis, color, number, read_array},
    tree::leaf,
};
use island_core::view::{
    Canvas, CanvasBrush, CanvasGradient, CanvasOp, CanvasScroll, Color, GradientKind, Rect,
    ViewKind,
};
use mlua::{
    AnyUserData, Error, Function, Lua, Result, Table, Thread, UserDataFields, UserDataMethods,
    Value,
};
use std::{num::NonZeroU16, sync::Arc};

#[derive(Default)]
struct Graphics {
    ops: Vec<CanvasOp>,
    clips: Vec<(Rect, usize)>,
    clip_owner: Option<Thread>,
    pending: usize,
}

impl Graphics {
    // LuaJIT 的 pcall 可挂起。裁剪结束前禁止其他协程插入指令，否则回滚会误删它们。
    fn check_writer(&self) -> Result<()> {
        if self.clip_owner.as_ref().is_some_and(|t| !t.is_running()) {
            return Err(Error::runtime(
                "another coroutine owns the open canvas clip",
            ));
        }
        Ok(())
    }

    // 只打包当前交集内连续的指令，快照、偏好传输和 D2D 回放都只需一层裁剪。
    fn flush(&mut self) {
        if let Some(&(rect, _)) = self.clips.last()
            && self.pending < self.ops.len()
        {
            if rect.width > 0. && rect.height > 0. {
                let ops = self.ops.drain(self.pending..).collect();
                self.ops.push(CanvasOp::Clip { rect, ops });
            } else {
                self.ops.truncate(self.pending);
            }
        }
        self.pending = self.ops.len();
    }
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
    if stops.raw_len() < 2 {
        return Err(Error::runtime("gradient requires at least 2 stops"));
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

pub(super) fn install(lua: &Lua, ui: &Table, generation: u64) -> Result<()> {
    let begin = lua.create_function(
        |lua, (g, x, y, w, h, _): (AnyUserData, Finite, Finite, Finite, Finite, Function)| {
            let mut rect = bounds(x, y, w, h)?;
            g.borrow_mut_scoped(|g: &mut Graphics| {
                g.check_writer()?;
                g.clip_owner.get_or_insert_with(|| lua.current_thread());
                g.flush();
                if let Some(&(parent, _)) = g.clips.last() {
                    rect = rect.intersection(parent);
                }
                let depth = g.clips.len();
                g.clips.push((rect, g.pending));
                Ok(depth)
            })?
        },
    )?;
    let finish = lua.create_function(|_, (g, depth, ok): (AnyUserData, usize, bool)| {
        g.borrow_mut_scoped(|g: &mut Graphics| {
            g.check_writer()?;
            let Some(&(_, start)) = g.clips.get(depth) else {
                return Err(Error::runtime("clip scopes closed out of order"));
            };
            if ok && depth + 1 == g.clips.len() {
                g.flush();
            } else {
                // 父回调失败时连同已完成的子裁剪一起撤销，保留进入前的指令。
                g.pending = start;
                g.ops.truncate(g.pending);
            }
            g.clips.truncate(depth);
            if depth == 0 {
                g.clip_owner = None;
            }
            Ok(())
        })?
    })?;
    // 回调嵌套留在 Lua 栈上。每层只短暂进入 Rust，避免递归占用插件线程的原生栈。
    let clip = lua
        .load(
            r#"
        local begin, finish = ...
        local pcall, error = pcall, error
        return function(g, x, y, w, h, draw)
            local depth = begin(g, x, y, w, h, draw)
            local ok, err = pcall(draw, g)
            finish(g, depth, ok)
            if not ok then error(err, 0) end
        end
    "#,
        )
        .call::<Function>((begin, finish))?;
    lua.register_userdata_type::<Graphics>(|methods| {
        methods.add_field("clip", clip);
        methods.add_method_mut(
            "line",
            |_, g, (x1, y1, x2, y2, opts): (Finite, Finite, Finite, Finite, Options)| {
                g.check_writer()?;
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
                g.check_writer()?;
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
                g.check_writer()?;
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
                g.check_writer()?;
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
            g.check_writer()?;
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
    })?;
    ui.set(
        "canvas",
        lua.create_function(move |lua, args| canvas(lua, args, generation))?,
    )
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

fn canvas(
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
    lua.scope(|scope| draw.call::<()>(scope.create_any_userdata_ref_mut(&mut g)?))?;
    if !g.clips.is_empty() {
        return Err(Error::runtime("unfinished canvas clip"));
    }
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
