use super::*;
use island_core::prefs::window::{ThemeChoice, ThemeStatus};

#[test]
fn texture_sources_use_the_plugin_directory_and_publish_decoded_pixels() {
    let _session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let root = Temp::new();
    let plugin = root.0.join("config/plugins/tint");
    fs::create_dir_all(plugin.join("assets")).unwrap();
    let path = plugin.join("assets/纹理.png");
    image::RgbaImage::from_pixel(2, 1, image::Rgba([255, 0, 0, 128]))
        .save(&path)
        .unwrap();
    let bytes = fs::read(&path)
        .unwrap()
        .iter()
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(",");
    write_entry(
        &plugin,
        "init.lua",
        "tint",
        &r#"
        local function apply(textures)
            return island.theme.apply {
                textures = textures,
                composite = [[float4 composite(float4 p : SV_Position) : SV_Target {
                    return theme_texture0.Load(int3(0,0,0));
                }]]
            }
        end
        local path = 'assets/纹理.png'
        assert(not pcall(apply, {{bytes = 'invalid'}}))
        assert(not pcall(apply, {{bytes = 42}}))
        assert(not pcall(apply, {'missing.png'}))
        assert(not pcall(apply, {path, [3] = path}))
        local many = {}
        for i = 1, 125 do many[i] = 'missing.png' end
        local ok, err = pcall(apply, many)
        assert(not ok and tostring(err):find('D3D11', 1, true))
        assert(apply {path, {bytes = string.char(PNG_BYTES)}, island.ui.image_source(path), '../tint/' .. path})
        "#
        .replace("PNG_BYTES", &bytes),
    );
    let rt = Runtime::open(&root.0);
    let inputs = rt.until(|i| matches!(i, Input::Theme(Some(_))));
    let Input::Theme(Some(theme)) = inputs.last().unwrap() else {
        unreachable!()
    };
    let textures = &theme.textures;
    assert_eq!(textures.len(), 4);
    assert!(std::sync::Arc::ptr_eq(&textures[0], &textures[1]));
    assert!(!std::sync::Arc::ptr_eq(&textures[0], &textures[2]));
    for texture in textures.iter() {
        assert_eq!(texture.natural, (2, 1));
        assert_eq!(&*texture.bgra, &[0, 0, 128, 128, 0, 0, 128, 128]);
    }
}

#[test]
fn pinned_theme_survives_restart_and_falls_back_without_losing_other_candidates() {
    let _session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let root = Temp::new();
    let config = root.0.join("config");
    let plugins = config.join("plugins");
    let file = config.join("config.toml");
    write_entry(
        &plugins,
        "b.lua",
        "b",
        r#"
        assert(island.theme.apply {radius=10})
        island.on('change', function()
            assert(island.theme.apply {radius=11})
            island.activity {priority=18}
        end)
        island.activity {priority=17}
        "#,
    );
    // 与内置选项同名的插件仍可独立指定，重启后也不能混淆。
    let pinned = "theme = 'plugin:builtin'";
    fs::write(&file, pinned).unwrap();
    let rt = Runtime::open(&root.0);
    let no_theme = |inputs: Vec<Input>| {
        assert!(!inputs.iter().any(|i| matches!(i, Input::Theme(_))));
    };
    no_theme(rt.until_upserts(&[("b", 17)]));
    let generation = rt.routes.generation("b").unwrap().handle;
    let snapshot = rt.routes.diagnostics();
    assert_eq!(
        snapshot.globals.theme,
        ThemeChoice::Plugin("builtin".into())
    );
    assert_eq!(snapshot.plugin("b").unwrap().theme, ThemeStatus::Candidate);
    write_entry(
        &plugins,
        "builtin.lua",
        "builtin",
        "assert(island.theme.apply {radius=5})",
    );
    let selected = |i: &Input| matches!(i, Input::Theme(Some(t)) if t.radius == Some(5.));
    let builtin = |i: &Input| matches!(i, Input::Theme(None));
    rt.until(selected);
    fs::write(&file, "theme = 'builtin'").unwrap();
    rt.until(builtin);
    rt.post("b", "change");
    no_theme(rt.until_upserts(&[("b", 18)]));
    fs::write(&file, "theme = 'auto'").unwrap();
    rt.until(|i| matches!(i, Input::Theme(Some(t)) if t.radius == Some(11.)));
    fs::write(&file, pinned).unwrap();
    rt.until(selected);
    assert_eq!(rt.routes.generation("b").unwrap().handle, generation);
    drop(rt);

    let rt = Runtime::open(&root.0);
    let startup = rt.until(selected);
    assert!(
        !startup
            .iter()
            .any(|i| matches!(i, Input::Theme(Some(t)) if t.radius != Some(5.)))
    );
    rt.wait_for_diagnostics(|s| {
        s.plugin("b")
            .is_some_and(|p| p.theme == ThemeStatus::Candidate)
            && s.plugin("builtin")
                .is_some_and(|p| p.theme == ThemeStatus::Active)
    });
    fs::write(&file, format!("{pinned}\n[plugins.builtin]\nenabled=false")).unwrap();
    rt.until(builtin);
    rt.wait_for_diagnostics(|s| {
        s.plugin("builtin")
            .is_some_and(|p| p.theme == ThemeStatus::Unavailable)
    });
    rt.post("b", "change");
    no_theme(rt.until_upserts(&[("b", 18)]));
    fs::write(&file, pinned).unwrap();
    rt.until(selected);
    fs::remove_file(plugins.join("builtin.lua")).unwrap();
    rt.until(builtin);
    fs::write(&file, "theme = 'plugin:b'").unwrap();
    rt.until(|i| matches!(i, Input::Theme(Some(t)) if t.radius == Some(11.)));
}
