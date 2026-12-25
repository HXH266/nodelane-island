use super::*;
use island_core::{prefs::window::ThemeStatus, stage::StageEvent};

#[test]
fn temporary_positions_have_one_owner_and_recover_after_watchdog_and_reload() {
    let _session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let root = Temp::new();
    let plugins = root.0.join("config/plugins");
    write_entry(
        &plugins,
        "a.lua",
        "a",
        r#"
        local api = island.positioning
        assert(island.theme.apply {radius=8})
        local last
        assert(api.on_context(function(ctx)
            last = ctx.revision
            local t = ctx.targets[1]
            assert(t.kind == 'dock' and t.edge == 'top')
            assert(not api.restore(last - 1))
            assert(not pcall(api.place, last, {{id=t.id, x=0/0, y=0}}))
            assert(not pcall(api.place, last, {oops=42}))
            assert(api.place(last, {{id=t.id, x=300, y=80}}))
        end))
        island.on('stall', function()
            local ffi = require 'ffi'
            ffi.cdef "void Sleep(unsigned long);"
            ffi.C.Sleep(2300)
            assert(not api.restore(last))
            assert(not island.theme.reset())
            assert(not island.theme.update {})
            assert(not island.theme.apply {radius=11})
            island.activity {priority=17}
        end)
        island.on('recover', function()
            assert(not island.theme.update {})
            assert(island.theme.apply {radius=12})
        end)
    "#,
    );
    fs::write(root.0.join("config/config.toml"), "theme = 'plugin:a'").unwrap();
    let rt = Runtime::open(&root.0);
    let provider = |i: &Input| matches!(i, Input::PositionProvider(Some(_)));
    let mut first = rt.until(provider);
    let mut stage = Stage::new(
        Viewport {
            monitor: Rect::new(0., 0., 1000., 800.),
            work: Rect::new(0., 0., 1000., 760.),
        },
        true,
        Monospace,
    );
    stage.handle(first.pop().unwrap(), Duration::ZERO);
    let event = stage.drain_events().last().unwrap();
    let StageEvent::PositionContext { generation, .. } = event else {
        panic!()
    };
    assert!(rt.routes.route(event.clone()));
    rt.until(|i| matches!(i, Input::TemporaryPositions{generation:g,points,..} if *g == generation && points[0].1.y == 80.));
    write_entry(
        &plugins,
        "b.lua",
        "b",
        r#"
        assert(not island.positioning.on_context(function() end))
        assert(island.theme.apply {radius=17})
        island.activity {priority=11}
    "#,
    );
    rt.until_upserts(&[("b", 11)]);
    rt.post("a", "stall");
    let mut revoked = false;
    rt.until(|i| {
        revoked |= matches!(i, Input::PositionProvider(None));
        revoked && matches!(i, Input::Theme(None))
    });
    rt.until_upserts(&[("a", 17)]);
    let snapshot = rt.routes.diagnostics();
    assert_eq!(
        snapshot.plugin("a").unwrap().theme,
        ThemeStatus::Unavailable
    );
    assert_eq!(snapshot.plugin("b").unwrap().theme, ThemeStatus::Candidate);
    rt.post("a", "recover");
    rt.until(|i| matches!(i, Input::Theme(Some(t)) if t.radius == Some(12.)));
    rt.host.as_ref().unwrap().reload_plugin("a");
    rt.until(|i| matches!(i, Input::PositionProvider(Some((_,g))) if *g != generation));
    assert!(!rt.routes.route(event));
    fs::remove_file(plugins.join("a.lua")).unwrap();
    rt.until(|i| matches!(i, Input::PositionProvider(None)));
}
