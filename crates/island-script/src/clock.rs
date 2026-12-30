//! 在插件线程创建时钟和进度绑定；传给宿主的快照只包含内核值。
use crate::{subscriptions::Subscriptions, ui::finite_number};
use island_core::clock::{Clock, ProgressBinding, epoch};
use mlua::{Error, Function, Lua, Result, Table, UserData, UserDataMethods, Value};
use std::rc::Weak;

struct LuaClock {
    clock: Clock,
    // 回调可以捕获自身的时钟；时钟不能反过来延长订阅或代次的生命周期。
    subscriptions: Weak<Subscriptions>,
}

pub(crate) fn install(lua: &Lua, island: &Table, subscriptions: Weak<Subscriptions>) -> Result<()> {
    island.set(
        "clock",
        lua.create_function(move |_, options: Table| {
            let position = finite_number(options.raw_get("position_ms")?)?;
            let rate = match options.raw_get("rate")? {
                Value::Nil => 1.,
                value => finite_number(value)?,
            };
            let clock = Clock::new(epoch().elapsed(), position, rate)
                .ok_or_else(|| Error::runtime("clock rate must be nonnegative"))?;
            Ok(LuaClock {
                clock,
                subscriptions: subscriptions.clone(),
            })
        })?,
    )
}

impl UserData for LuaClock {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("now_ms", |_, this, ()| {
            Ok(this.clock.now_ms(epoch().elapsed()))
        });
        methods.add_method("progress", |lua, this, (from, to): (Value, Value)| {
            let binding = this
                .clock
                .progress(finite_number(from)?, finite_number(to)?)
                .ok_or_else(|| Error::runtime("clock:progress requires to_ms > from_ms"))?;
            lua.create_any_userdata(binding)
        });
        methods.add_method("at", |lua, this, (target, callback): (Value, Function)| {
            let target = finite_number(target)?;
            let at = if this.clock.is_paused() {
                // 暂停时仅已到达的目标入队；过期也交给消息泵，不能同步重入插件。
                (target <= this.clock.now_ms(epoch().elapsed())).then(epoch)
            } else {
                let at = this
                    .clock
                    .deadline(target)
                    .and_then(|offset| epoch().checked_add(offset))
                    .ok_or_else(|| Error::runtime("clock deadline is out of range"))?;
                Some(at)
            };
            this.subscriptions
                .upgrade()
                .ok_or_else(|| Error::runtime("clock subscription has expired"))?
                .once(lua, at, callback)
        });
    }
}

pub(crate) fn progress(value: Value) -> Result<ProgressBinding> {
    match value {
        Value::UserData(data) => data
            .borrow::<ProgressBinding>()
            .map(|binding| *binding)
            .map_err(|_| Error::runtime("expected a clock:progress binding")),
        value => crate::ui::normalized(value).map(ProgressBinding::fixed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GenerationState, ui, watchdog::Watchdog};
    use island_core::view::ViewKind;
    use std::{path::Path, time::Duration};
    use windows::Win32::System::Threading::INFINITE;

    #[test]
    fn immutable_clock_bindings_reach_read_only_views_without_relaxing_validation() -> Result<()> {
        let lua = Lua::new();
        let island = lua.create_table()?;
        install(&lua, &island, Weak::new())?;
        lua.globals().set("island", island)?;
        lua.globals()
            .set("ui", ui::install(&lua, Path::new("."), 0)?)?;
        let (table, live): (Table, Value) = lua
            .load(
                r#"
                local base = 2^40
                local opts = {position_ms=base+.25, rate=0}
                local c = island.clock(opts)
                opts.rate, opts.position_ms = 1, 0
                assert(c:now_ms() == base+.25)
                assert(not pcall(function() c.rate = 1 end))
                assert(not pcall(island.clock, {}))
                assert(not pcall(island.clock, {position_ms=0, rate=-1}))
                for _, v in ipairs {0/0, 1/0, -1/0, "1", false, {}} do
                    assert(not pcall(island.clock, {position_ms=v}))
                    assert(not pcall(island.clock, {position_ms=0, rate=v}))
                    assert(not pcall(c.progress, c, v, 1))
                    assert(not pcall(c.progress, c, 0, v))
                end
                assert(not pcall(c.progress, c, 1, 1))
                assert(not pcall(c.progress, c, 2, 1))
                local p = c:progress(base, base+1)
                assert(not pcall(ui.progress, c))
                assert(not pcall(ui.progress, p, {indeterminate=true}))
                assert(not pcall(ui.ring, p, {segments=61}))
                assert(not pcall(ui.slider, p, function() end))
                assert(not pcall(ui.waveform, {0, p}))
                assert(not pcall(ui.sparkline, {0, 1}, {progress=p}))
                local live = island.clock{position_ms=0}
                return {
                    compact={leading=ui.progress(p), trailing=ui.ring(p)},
                    minimal=ui.gauge(p),
                    expanded={center=ui.progress(p, {buffer=.1, segments=2}),
                              bottom=ui.waveform({0,1}, {progress=p})}
                }, live:progress(0, 1000)
                "#,
            )
            .eval()?;
        let live = progress(live)?;
        assert_eq!(
            live.deadline(1.).unwrap() - live.deadline(0.).unwrap(),
            Duration::from_secs(1)
        );
        let (views, _) = ui::views(table)?;
        let (
            ViewKind::Progress(p),
            ViewKind::Ring(r),
            ViewKind::Ring(g),
            ViewKind::ProgressBar(bar),
            ViewKind::Series(wave),
        ) = (
            views.compact_leading.unwrap().kind,
            views.compact_trailing.unwrap().kind,
            views.minimal.unwrap().kind,
            views.expanded.center.unwrap().kind,
            views.expanded.bottom.unwrap().kind,
        )
        else {
            panic!("缺少绑定的进度、环、仪表或波形")
        };
        assert!(g.ring.gauge && !r.ring.gauge);
        assert_eq!(p.binding.unwrap().sample(Duration::MAX), 0.25);
        assert_eq!(bar.buffer, Some(0.25));
        for (value, binding) in [
            (p.value, p.binding),
            (r.ring.value, r.ring.binding),
            (g.ring.value, g.ring.binding),
            (bar.progress.value, bar.progress.binding),
            (wave.progress, wave.binding),
        ] {
            assert_eq!((value, binding), (0.25, p.binding));
        }
        assert_eq!(progress(Value::Number(0.5))?, ProgressBinding::fixed(0.5));
        for invalid in [-1e-60, 1. + 1e-9, f64::NAN] {
            assert!(progress(Value::Number(invalid)).is_err());
        }
        Ok(())
    }

    #[test]
    fn timers_use_the_binding_deadline_and_leave_no_wait_when_paused_or_canceled() -> Result<()> {
        let lua = Lua::new();
        let island = lua.create_table()?;
        let watchdog = Watchdog::start().unwrap();
        let state = GenerationState::register(
            "clock",
            Default::default(),
            &watchdog,
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .unwrap();
        let subs = Subscriptions::install(&lua, &island, state.clone(), String::new())?;
        lua.globals().set("island", island)?;
        let live = progress(
            lua.load(
                r#"
                local paused = island.clock{position_ms=10, rate=0}
                idle = paused:at(11, error)
                live = island.clock{position_ms=10, rate=2}
                for _, v in ipairs {0/0, 1/0, "1", 1e100} do
                    assert(not pcall(live.at, live, v, error))
                end
                assert(not pcall(live.at, live, 0, "callback"))
                ticket = live:at(2010, error)
                return live:progress(10, 2010)
                "#,
            )
            .eval()?,
        )?;
        let deadline = epoch() + live.deadline(1.).unwrap();
        let mut ids = Vec::new();
        let mut handles = Vec::new();
        subs.due(deadline - Duration::from_nanos(1), &mut ids);
        assert!(ids.is_empty());
        subs.due(deadline, &mut ids);
        assert_eq!(ids.len(), 1);
        lua.load("ticket:cancel(); ticket:cancel()").exec()?;
        for _ in 0..2 {
            assert_eq!(
                subs.wait_set(state.inbox.handle(), None, &mut handles, &mut ids),
                INFINITE
            );
            assert!(ids.is_empty());
            assert_eq!(handles, [state.inbox.handle()]);
        }
        lua.load("idle:cancel(); idle:cancel()").exec()?;
        state.stop();
        watchdog.close();
        lua.load("assert(not pcall(live.at, live, 0, error))")
            .exec()
    }
}
