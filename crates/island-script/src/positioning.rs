use crate::{mailbox::Sender, ui::finite_number};
use island_core::{geometry::Point, stage::PositionTarget, view::Rect};
use mlua::{Error, Function, Lua, Result, Table, Value};
use std::{
    cell::{Cell, OnceCell},
    rc::Rc,
};

#[derive(Default)]
pub(crate) struct Positioning {
    callback: OnceCell<Function>,
    revision: Cell<u64>,
    count: Cell<usize>,
}

fn integer(value: Value) -> Result<u64> {
    let n = finite_number(value)?;
    if n.fract() != 0. || !(0. ..=9_007_199_254_740_991.).contains(&n) {
        return Err(Error::runtime("定位版本和目标标识必须是非负安全整数"));
    }
    Ok(n as u64)
}

impl Positioning {
    pub fn install(lua: &Lua, island: &Table, out: &Sender) -> Result<Rc<Self>> {
        let state = Rc::new(Self::default());
        let api = lua.create_table()?;
        let register = state.clone();
        let sender = out.clone();
        api.set(
            "on_context",
            lua.create_function(move |_, callback: Function| {
                if register.callback.get().is_some() || !sender.claim_positions() {
                    return Ok(false);
                }
                register
                    .callback
                    .set(callback)
                    .map_err(|_| Error::runtime("重复注册定位回调"))?;
                Ok(true)
            })?,
        )?;
        let current = state.clone();
        let sender = out.clone();
        api.set(
            "place",
            lua.create_function(move |_, (revision, list): (Value, Table)| {
                let version = integer(revision)?;
                if version == 0 || current.revision.get() != version {
                    return Ok(false);
                }
                let n = list.raw_len();
                if n > current.count.get() {
                    return Err(Error::runtime("定位目标过多"));
                }
                // 拒绝稀疏表和非数组键，防止错误输入被当成空快照归位。
                let mut points = Vec::with_capacity(n);
                for entry in list.pairs::<Value, Table>() {
                    let (key, t) = entry?;
                    if !(1..=n as u64).contains(&integer(key)?) {
                        return Err(Error::runtime("定位目标必须为连续数组"));
                    }
                    let id = integer(t.raw_get("id")?)?;
                    let coordinate = |name| -> Result<f32> {
                        let n = finite_number(t.raw_get(name)?)? as f32;
                        if !n.is_finite() {
                            return Err(Error::runtime("临时坐标越界"));
                        }
                        Ok(n)
                    };
                    points.push((id, Point::new(coordinate("x")?, coordinate("y")?)));
                }
                if points.len() != n {
                    return Err(Error::runtime("定位目标必须为连续数组"));
                }
                Ok(sender.place_targets(version, points))
            })?,
        )?;
        let current = state.clone();
        let sender = out.clone();
        api.set(
            "restore",
            lua.create_function(move |_, value: Value| {
                let version = integer(value)?;
                Ok(version != 0
                    && current.revision.get() == version
                    && sender.place_targets(version, vec![]))
            })?,
        )?;
        island.set("positioning", api)?;
        Ok(state)
    }

    pub fn notify(&self, lua: &Lua, version: u64, targets: &[PositionTarget]) -> Result<()> {
        let Some(callback) = self.callback.get() else {
            return Ok(());
        };
        self.revision.set(version);
        self.count.set(targets.len());
        let rect = |r: Rect| -> Result<Table> {
            let t = lua.create_table_with_capacity(0, 4)?;
            t.set("x", r.x)?;
            t.set("y", r.y)?;
            t.set("width", r.width)?;
            t.set("height", r.height)?;
            Ok(t)
        };
        let list = lua.create_table_with_capacity(targets.len(), 0)?;
        for (i, ctx) in targets.iter().enumerate() {
            let t = lua.create_table_with_capacity(0, 12)?;
            t.set("id", ctx.id)?;
            t.set("kind", if ctx.id == 0 { "dock" } else { "detached" })?;
            t.set("home", rect(ctx.home)?)?;
            t.set("work_area", rect(ctx.work_area)?)?;
            t.set("monitor", rect(ctx.monitor)?)?;
            t.set("scale", ctx.scale)?;
            t.set("edge", ctx.edge.map(|e| e.name()))?;
            t.set("compact", ctx.compact)?;
            t.set("pinned", ctx.pinned)?;
            t.set("hovered", ctx.hovered)?;
            t.set("dragging", ctx.dragging)?;
            t.set("movable", ctx.movable)?;
            list.raw_set(i + 1, t)?;
        }
        let context = lua.create_table_with_capacity(0, 2)?;
        context.set("revision", version)?;
        context.set("targets", list)?;
        callback.call(context)
    }
}
