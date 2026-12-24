use super::*;
use island_core::{hotkey::CommandTarget, stage::StageEvent};
use island_script::{bindings_from_overrides, discover};

const HEADER: &str = "==Commands==
start = {label='开始', description='开始一次计时'}
==/Commands==\n";

#[test]
fn command_declarations_and_bindings_are_checked_before_running_lua() {
    let root = Temp::new();
    let plugins = root.0.join("plugins");
    for invalid in [
        "x = {kind='action', label='开始', hotkey='Ctrl+K'}",
        "x = {kind='toggle_activity', label='查看', activity='timer'}",
        "x = {kind='action', label='开始', activity='timer'}",
        "x = {kind='action', label=' '}",
        "'a.b' = {kind='action', label='开始'}",
        "x = {kind='macro', label='开始'}",
    ] {
        write_entry_with_header(
            &plugins,
            "t.lua",
            "t",
            &format!("==Commands==\n{invalid}\n==/Commands==\n"),
            "",
        );
        let found = discover(&root.0).unwrap();
        assert!(found.plugins.is_empty(), "{invalid}");
        assert_eq!(found.rejected[0].line, Some(9));
    }
    let keys = |header: &str| {
        write_entry_with_header(&plugins, "t.lua", "t", header, "");
        discover(&root.0).unwrap().plugins[0].commands.clone()
    };
    let base = keys(HEADER);
    assert_eq!(base[0].key, keys(&HEADER.replace("开始", "启动"))[0].key);
    assert_eq!(
        base[0].key,
        keys(&HEADER.replace("{label", "{kind='action', label"))[0].key
    );
    fs::rename(plugins.join("t.lua"), plugins.join("new.lua")).unwrap();
    assert_ne!(
        base[0].key,
        discover(&root.0).unwrap().plugins[0].commands[0].key
    );

    let read = |s: &str| bindings_from_overrides(&s.parse().unwrap());
    assert!(read("[shortcuts]\n'host.pause'='alt+win+i'\n'host.preferences'='Win+Alt+I'").is_err());
    // 旧版顶层配置不再占键，原组合可以自由分配。
    assert!(
        read("hotkey='Ctrl+K'\nhotkey_enabled=true")
            .unwrap()
            .is_empty()
    );
    let keys =
        read("hotkey='Win+Alt+I'\n[shortcuts]\n'host.pause'={binding='Win+Alt+I',enabled=false}")
            .unwrap();
    assert_eq!(keys.len(), 1);
    assert!(!keys[PAUSE].enabled);
}

#[test]
fn existing_plugin_gets_activity_shortcuts_only_while_published() {
    let _session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let root = Temp::new();
    let plugins = root.0.join("config/plugins");
    let body = r#"
        local act
        island.on("show", function() act = island.activity {} end)
        island.on("hide", function() act:finish() end)
        island.on("update", function()
            act:set { n = 1 }
            island.transient {view = {compact = {leading = island.ui.text("临时")}, expanded = {center = island.ui.text("详情")}}}
        end)
    "#;
    write_entry(&plugins, "t.lua", "t", body);
    let rt = Runtime::open(&root.0);
    rt.wait_for_scan();
    let show = || {
        rt.post("t", "show");
        let seen = rt.until(|i| matches!(i, Input::Commands(_, _, c) if !c.is_empty()));
        let Input::Commands(_, _, commands) = seen.last().unwrap() else {
            unreachable!()
        };
        assert_eq!(commands.len(), 1);
        let (key, target) = commands.first_key_value().unwrap();
        assert_eq!(target, &CommandTarget::Activity("main".into()));
        assert!(rt.routes.has_command(key));
        key.clone()
    };
    let key = show();
    rt.post("t", "update");
    let seen = rt.until(|i| matches!(i, Input::Command(HostCommand::Transient(_))));
    assert!(!seen.iter().any(|i| matches!(i, Input::Commands(..))));
    rt.post("t", "hide");
    rt.until(|i| matches!(i, Input::Commands(_, _, c) if c.is_empty()));
    assert!(!rt.routes.has_command(&key));
    assert_eq!(show(), key);
    // 换入口后同名活动也不能继承旧键。
    fs::rename(plugins.join("t.lua"), plugins.join("other.lua")).unwrap();
    rt.wait_for_diagnostics(|s| {
        s.plugin("t")
            .is_some_and(|p| p.spec.source.ends_with("other.lua") && p.generation.is_some())
    });
    assert_ne!(show(), key);
    assert!(!rt.routes.has_command(&key));
}

#[test]
fn documented_counter_runs_in_the_background_and_expands_only_on_reset() {
    let _session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let root = Temp::new();
    let plugins = root.0.join("config/plugins");
    fs::create_dir_all(&plugins).unwrap();
    let example = include_str!("../../../../docs/plugin-api/commands.md")
        .split("```")
        .nth(1)
        .unwrap()
        .strip_prefix("lua")
        .unwrap()
        .trim();
    fs::write(plugins.join("counter.lua"), example).unwrap();
    let rt = Runtime::open(&root.0);
    let seen = rt.until(|i| matches!(i, Input::Commands(_, _, commands) if commands.len() == 3));
    let Input::Commands(plugin, generation, _) = seen.last().unwrap() else {
        unreachable!()
    };
    let run = |id: &str, serial| {
        assert!(rt.routes.route(StageEvent::Command {
            plugin: plugin.clone(),
            generation: *generation,
            id: id.into(),
            serial
        }))
    };
    let value = |i: &Input, n: &str| {
        matches!(i, Input::Command(HostCommand::Upsert(a))
        if matches!(a.views.compact_trailing.as_ref().map(|v| &v.kind), Some(ViewKind::Text(t)) if &*t.content == n))
    };
    run("increment", 1);
    rt.until(|i| value(i, "1"));
    run("reset", 2);
    let seen = rt.until(|i| matches!(i, Input::ExpandCommand(id, _, 2, _) if &*id.id == "main"));
    assert!(seen.iter().any(|i| value(i, "0")));
    assert!(
        !seen
            .iter()
            .any(|i| matches!(i, Input::ExpandCommand(_, _, 1, _)))
    );
}

#[test]
fn alert_activation_expands_the_updated_activity_only_after_a_successful_callback() {
    use island_core::activity::AlertEndReason;
    let _session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let root = Temp::new();
    write_entry(
        &root.0.join("config/plugins"),
        "t.lua",
        "t",
        r#"
        local text = island.ui.text("提醒")
        local view = {compact={leading=text}, expanded={center=text}}
        local act = island.activity {view=function() return view end}
        assert(not pcall(island.expand, act))
        for i = 1, 3 do
            island.alert {id=tostring(i), view=view, on_click=function()
                act:set {page=i}
                island.expand(act)
                assert(not pcall(island.expand, act))
                assert(not pcall(island.transient, {initial="expanded", view=view}))
                if i == 1 then error("abort expansion") end
                if i == 2 then act = island.activity {} end
            end, on_end=function() assert(not pcall(island.expand, act)) end}
        end
        "#,
    );
    let rt = Runtime::open(&root.0);
    let alerts =
        rt.until(|i| matches!(i, Input::Command(HostCommand::Alert(a)) if &*a.id.id == "3"));
    for i in alerts {
        if let Input::Command(HostCommand::Alert(a)) = i {
            let serial = a.id.id.parse().unwrap();
            assert!(rt.routes.route(StageEvent::AlertEnded(
                a.id,
                a.revision,
                AlertEndReason::Activated(serial)
            )));
        }
    }
    let seen = rt.until(|i| matches!(i, Input::ExpandActivity(..)));
    assert!(
        matches!(seen.last(), Some(Input::ExpandActivity(id, 3, life)) if &*id.id == "main" && life.active())
    );
    assert!(seen.iter().any(|i| upsert(i, "t", 50)));
}

#[test]
fn direct_transient_and_activity_share_one_command_grant_and_abort_on_error() {
    use island_core::activity::{TransientAnchor, TransientStart};
    let _session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let root = Temp::new();
    write_entry_with_header(
        &root.0.join("config/plugins"),
        "t.lua",
        "t",
        HEADER,
        r#"
        local n, ui = 0, island.ui
        local act = island.activity {}
        local spec = {anchor={x=-900,y=50,w=42,h=26},initial="expanded",
            view={expanded={root=ui.text("detail"),size={w="fill",h="fit"}}}}
        island.commands {start=function(ctx)
            n = n + 1
            if n == 1 then
                ctx:expand(act)
                assert(not pcall(island.expand, act))
                assert(not pcall(island.transient, spec))
                return
            end
            if n == 4 then
                spec.anchor = act
                island.transient(spec)
                act = island.activity {}
                return
            end
            if n == 5 then
                spec.anchor = act
                local t = island.transient(spec)
                t:dismiss()
                t:update {view=spec.view}
                assert(not pcall(ctx.expand, ctx, act))
                island.activity {id="checked"}
                return
            end
            local t = island.transient(spec)
            assert(not pcall(ctx.expand, ctx, act))
            t:update {view=spec.view}
            if n == 2 then error("abort panel") end
        end}
    "#,
    );
    let rt = Runtime::open(&root.0);
    let seen = rt.until(|i| matches!(i, Input::Commands(_, _, c) if c.len() == 2));
    let Input::Commands(plugin, generation, _) = seen.last().unwrap() else {
        unreachable!()
    };
    let run = |serial| {
        assert!(rt.routes.route(StageEvent::Command {
            plugin: plugin.clone(),
            generation: *generation,
            id: "start".into(),
            serial
        }))
    };
    run(1);
    rt.until(|i| matches!(i, Input::ExpandCommand(_, _, 1, _)));
    run(2);
    let seen = rt.until(|i| banner(i, &["abort panel"]));
    assert!(
        !seen
            .iter()
            .any(|i| matches!(i, Input::Command(HostCommand::Transient(_))))
    );
    run(3);
    let seen = rt.until(|i| matches!(i, Input::Command(HostCommand::Transient(_))));
    let Input::Command(HostCommand::Transient(t)) = seen.last().unwrap() else {
        unreachable!()
    };
    assert_eq!(
        t.initial,
        TransientStart::Command {
            generation: *generation,
            serial: 3
        }
    );
    assert_eq!(
        t.anchor,
        TransientAnchor::ScreenRect {
            left: -900,
            top: 50,
            right: -858,
            bottom: 76
        }
    );
    run(4);
    run(5);
    let seen =
        rt.until(|i| matches!(i, Input::Command(HostCommand::Upsert(a)) if &*a.id.id == "checked"));
    assert!(!seen.iter().any(|i| matches!(
        i,
        Input::Command(
            HostCommand::Transient(_) | HostCommand::UpdateTransient(_) | HostCommand::End(_)
        )
    )));
}

#[test]
fn command_context_is_single_use_and_generations_recover_after_failure() {
    let _session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let root = Temp::new();
    let config = root.0.join("config");
    let plugins = config.join("plugins");
    let write = |body| write_entry_with_header(&plugins, "t.lua", "t", HEADER, body);
    let good = r#"
        assert(island.command_hotkey('start') == 'Ctrl+Alt+T')
        assert(not pcall(island.command_hotkey, 'show'))
        assert(not pcall(island.command_hotkey, 'host.pause'))
        assert(not pcall(island.commands, {show=function() end}))
        island.on('check', function()
            assert(island.command_hotkey('start') == nil)
            island.activity {id='checked', priority=82}
        end)
        local previous
        island.commands {
            start=function(ctx)
                local dead = island.activity {id='temp'}
                dead:finish()
                assert(not pcall(ctx.expand, ctx, dead))
                local act = island.activity {id='timer', priority=81}
                if previous then
                    assert(not pcall(previous.expand, previous, act))
                end
                ctx:expand(act)
                assert(not pcall(ctx.expand, ctx, act))
                if not previous then
                    previous = ctx
                    error('deliberate command failure')
                end
            end
        }
        assert(not pcall(island.commands, {start=function() end}))
    "#;
    write(good);
    let key = discover(&config).unwrap().plugins[0].commands[0]
        .key
        .clone();
    let bindings = format!("[shortcuts]\n'{key}'='Ctrl+Alt+T'\n");
    let path = config.join("config.toml");
    fs::write(&path, &bindings).unwrap();
    assert!(
        discover(&config)
            .unwrap()
            .hotkey
            .unwrap()
            .contains_key(&key)
    );
    let rt = Runtime::open(&root.0);
    let ready = || {
        let events = rt.until(
            |i| matches!(i, Input::Commands(_, _, c) if c.len() == 1 && c.contains_key(&key)),
        );
        let Input::Commands(_, generation, _) = events.last().unwrap() else {
            unreachable!()
        };
        *generation
    };
    let generation = ready();
    let trigger = |generation, serial| {
        rt.routes.route(StageEvent::Command {
            plugin: "t".into(),
            generation,
            id: "start".into(),
            serial,
        })
    };
    assert!(trigger(generation, 1));
    let seen = rt.until(|i| banner(i, &["deliberate command failure"]));
    assert!(!seen.iter().any(|i| matches!(i, Input::ExpandCommand(..))));
    assert!(trigger(generation, 2));
    let seen = rt.until(
        |i| matches!(i, Input::ExpandCommand(id, g, 2, _) if *g == generation && &*id.id == "timer"),
    );
    let Input::ExpandCommand(_, _, _, lifetime) = seen.last().unwrap() else {
        unreachable!()
    };
    assert!(lifetime.active());
    assert!(seen.iter().any(|i| upsert(i, "t", 81)));
    assert!(
        !seen
            .iter()
            .any(|i| matches!(i, Input::ExpandCommand(_, _, 1, _)))
    );

    fs::write(
        &path,
        format!("[shortcuts]\n'{key}'={{binding='Ctrl+Alt+T',enabled=false}}\n"),
    )
    .unwrap();
    rt.wait_for_diagnostics(|s| s.globals.hotkey.get(&key).is_some_and(|v| !v.enabled));
    rt.post("t", "check");
    rt.until(|i| upsert(i, "t", 82));
    assert_eq!(rt.routes.generation("t").unwrap().handle, generation);
    fs::write(&path, &bindings).unwrap();
    rt.wait_for_diagnostics(|s| s.globals.hotkey.get(&key).is_some_and(|v| v.enabled));
    write("island.commands {}");
    let seen = rt.until(|i| banner(i, &["启动失败", "start"]));
    assert!(!lifetime.active());
    assert!(
        seen.iter()
            .any(|i| matches!(i, Input::Commands(_, _, c) if c.is_empty()))
    );
    assert!(!trigger(generation, 3));
    write(good);
    let next = ready();
    assert_ne!(generation, next);
    assert!(!trigger(generation, 4));
    fs::write(&path, format!("{bindings}[plugins.t]\nenabled=false")).unwrap();
    rt.until(|i| matches!(i, Input::Commands(_, g, c) if *g == next && c.is_empty()));
    assert!(!trigger(next, 5));
    fs::write(&path, bindings).unwrap();
    assert_ne!(next, ready());
}
