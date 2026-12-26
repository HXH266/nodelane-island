#![cfg(any(debug_assertions, feature = "dev-tools"))]

use island_core::{geometry::Point, scene::BlobId, theme::Theme};
use island_script::{PluginEvent, PluginRouter, Supervisor};
use island_win::{DesktopProbe, Error, Options, Pixels, Sample};
use std::{
    env, fs,
    path::PathBuf,
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Default, Debug)]
enum Step {
    #[default]
    Start,
    Slider(u8, Instant),
    Restore,
    Idle(Duration, u64, u64),
    Hover,
    Press,
    Opening,
    Interrupted,
    Expanded,
    Closing,
    Closed,
    Builtin,
    Animate,
    Playing(Duration, u64, u64, u64),
    Effects,
    Parameter(u8),
    Reset(u8),
    Done,
}

#[derive(Default)]
struct Probe {
    routes: PluginRouter,
    step: Step,
    frames: Vec<(&'static str, Pixels)>,
    uniforms: Option<(u64, u64, Arc<Theme>)>,
}

impl Probe {
    fn transparency(&self, percent: u8) {
        let mut settings = toml::Table::new();
        settings.insert("transparency".into(), i64::from(percent).into());
        assert!(
            self.routes
                .send("vesper-tide", PluginEvent::Settings(settings))
        );
    }

    fn post(&self, name: &str) {
        assert!(self.routes.send(
            "vesper-tide",
            PluginEvent::Custom {
                name: name.into(),
                payload: None
            }
        ));
    }

    fn check_update(&self, s: &Sample<'_>, count: u64) {
        let (presents, rasters, program) = self.uniforms.as_ref().unwrap();
        assert!(program.same_program(s.stage().theme().unwrap()));
        assert_eq!(s.rasterizations(), *rasters);
        assert_eq!(s.presents(), presents + count);
    }
}

impl DesktopProbe for Probe {
    fn deadline(&self) -> Option<Duration> {
        Some(match self.step {
            Step::Idle(until, ..) => until,
            _ => Duration::from_secs(20),
        })
    }

    fn observe(&mut self, s: Sample<'_>) -> Result<bool, Error> {
        use Step::*;
        assert!(
            s.now < Duration::from_secs(20),
            "主题测试超时：{:?}",
            self.step
        );
        let stage = s.stage();
        let blobs = &stage.frame().blobs;
        let Some(dock) = blobs.iter().find(|b| matches!(b.id, BlobId::Anchor(_))) else {
            return Ok(false);
        };
        let rect = dock.contour.rect();
        let center = rect.midpoint();
        // 同一点落在暮汐 13 DIP 圆角内和内置 17 DIP 圆角外。
        let corner = Point::new(rect.x + 4.5, rect.y + 4.5);
        let motion = stage.theme_motion(dock.id);
        let settled = stage.is_settled();
        let expanded = blobs.len() == 2;
        let theme = stage.theme();
        let has_pixel = |bgra| -> Result<bool, Error> {
            Ok(s.capture()?.bgra.as_chunks::<4>().0.contains(&bgra))
        };
        self.step = match self.step {
            Start
                if settled
                    && !stage.arbiter().decision().dock.is_empty()
                    && let Some(t) = theme =>
            {
                println!("GPU: {}, scale={}", s.adapter()?, s.scale());
                assert!(!stage.theme_animated() && t.passes.is_empty() && !t.backdrop);
                assert!(stage.frame().hit(corner).is_some());
                assert_eq!(t.uniforms[0][0], 0.18);
                self.frames.push(("tide-18", s.capture()?));
                self.uniforms = Some((s.presents(), s.rasterizations(), t.clone()));
                self.transparency(0);
                Slider(0, Instant::now())
            }
            Slider(percent, start)
                if let Some(t) = theme
                    && t.uniforms[0][0] == f32::from(percent) / 100. =>
            {
                self.check_update(&s, u64::from(percent) + 1);
                let pixels = s.capture()?;
                let rgba = pixels.bgra.as_chunks::<4>().0;
                let alpha = (255. * (1. - t.uniforms[0][0])).round() as u8;
                // 检查每档底色和白色正文，只导出两端与默认值。
                assert!(rgba.iter().filter(|p| p[3].abs_diff(alpha) <= 1).count() > 200);
                assert!(rgba.iter().any(|p| p.iter().all(|v| *v > 245)));
                if percent == 32 {
                    self.frames.push(("tide-32", pixels));
                    println!(
                        "暮汐 33 次设置事件至逐档 GPU 读回：{:?}，33 Present，0 次 D2D 重绘",
                        start.elapsed()
                    );
                    self.transparency(18);
                    Restore
                } else {
                    if percent == 0 {
                        self.frames.push(("tide-00", pixels));
                    }
                    self.transparency(percent + 1);
                    Slider(percent + 1, start)
                }
            }
            Restore if theme.is_some_and(|t| t.uniforms[0][0] == 0.18) => {
                self.check_update(&s, 34);
                Idle(
                    s.now + Duration::from_millis(250),
                    s.stats.frame,
                    s.presents(),
                )
            }
            Idle(until, frame, presents) if s.now >= until => {
                assert_eq!((frame, presents), (s.stats.frame, s.presents()));
                println!("暮汐恢复默认值后静止 250 ms：新增帧 0，Present 0");
                assert!(s.capture()?.bgra == self.frames[0].1.bgra);
                s.reduced_motion(false)?;
                s.move_pointer(center, false)?;
                Hover
            }
            Hover if settled && motion.hovered => {
                self.frames.push(("tide-hover", s.capture()?));
                s.press(center)?;
                Press
            }
            Press if settled && motion.pressed => {
                self.frames.push(("tide-press", s.capture()?));
                s.release(center)?;
                Opening
            }
            // 在相近的主题时间取样，对照进度条入场和收起时的轮廓。
            Opening if expanded && (motion.expansion_time >= 0.295 || settled) => {
                self.frames.push(("tide-opening", s.capture()?));
                s.outside()?;
                Interrupted
            }
            Interrupted if !expanded && settled => {
                assert!(s.capture()?.bgra == self.frames[0].1.bgra);
                s.click(center)?;
                Expanded
            }
            Expanded if expanded && settled => {
                self.frames.push(("tide-expanded", s.capture()?));
                s.outside()?;
                Closing
            }
            Closing if motion.expansion_time <= 0.305 => {
                self.frames.push(("tide-closing", s.capture()?));
                Closed
            }
            Closed if !expanded && settled => {
                assert!(s.capture()?.bgra == self.frames[0].1.bgra);
                s.move_pointer(Point::default(), false)?;
                self.post("reset");
                Builtin
            }
            Builtin if settled && theme.is_none() => {
                assert!(stage.frame().hit(corner).is_none());
                self.frames.push(("before", s.capture()?));
                s.click(center)?;
                self.post("animate");
                Animate
            }
            Animate if expanded && settled && stage.theme_animated() => {
                Playing(s.now, s.stats.frame, s.presents(), s.rasterizations())
            }
            Playing(start, first, presents, rasters) if s.stats.frame >= first + 30 => {
                assert_eq!(s.presents() - presents, s.stats.frame - first);
                assert_eq!(s.rasterizations(), rasters);
                println!(
                    "动态合成: {:?}, {} 帧, {} Present, 0 次 D2D 重绘",
                    s.now - start,
                    s.stats.frame - first,
                    s.presents() - presents
                );
                assert!(has_pixel([0, 0, 255, 255])?);
                self.post("effects");
                Effects
            }
            Effects if settled && let Some(t) = theme.filter(|t| t.passes.len() == 2) => {
                // 0.5 落在 8 位 UNORM 的两个量化值之间。历史帧必须精确沿用实际写入值。
                let pixels = s.capture()?;
                let half = pixels
                    .bgra
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|p| p[3])
                    .max()
                    .unwrap();
                assert!(matches!(half, 127 | 128));
                assert!(pixels.bgra.as_chunks::<4>().0.contains(&[0, 0, half, half]));
                self.uniforms = Some((s.presents(), s.rasterizations(), t.clone()));
                self.post("parameter");
                Parameter(half)
            }
            Parameter(half) if theme.is_some_and(|t| t.uniforms[0][0] == 1.) => {
                self.check_update(&s, 1);
                assert!(has_pixel([0, half, 0, 255])?);
                self.post("reset");
                Reset(half)
            }
            Reset(half) if settled && theme.is_none() => {
                assert!(!stage.theme_animated());
                assert!(!has_pixel([0, half, 0, 255])?);
                Done
            }
            _ => return Ok(false),
        };
        Ok(matches!(self.step, Done))
    }
}

#[test]
fn lua_theme_compiles_draws_and_recovers() -> anyhow::Result<()> {
    // 子进程只加载夹具。独立 AppData 和进程级异常处理器避免干扰用户会话。
    let Some(dir) = env::var_os("ISLAND_THEME_FIXTURE") else {
        let root = env::temp_dir().join(format!("island-theme-{}", std::process::id()));
        fs::create_dir(&root)?;
        let result = Command::new(env::current_exe()?)
            .arg("--nocapture")
            .env("ISLAND_THEME_FIXTURE", root.join("plugins"))
            .env("APPDATA", root.join("config"))
            .env("LOCALAPPDATA", root.join("state"))
            .status()?;
        fs::remove_dir_all(root)?;
        assert!(result.success());
        return Ok(());
    };
    let dir = PathBuf::from(dir);
    fs::create_dir(&dir)?;
    fs::write(dir.join("image.png"), include_bytes!("../update.png"))?;
    // 仅在测试进程中为暮汐提供活动和 GPU 断言所需的事件，不改动发行插件。
    fs::write(
        dir.join("vesper-tide.lua"),
        concat!(
            include_str!("../../../examples/themes/vesper-tide.lua"),
            r##"
island.activity {view = function()
    local ui = island.ui
    return {
        compact = {leading = ui.text("暮汐"), trailing = ui.text("88%")},
        expanded = {
            center = ui.text("暮汐", {style="title"}), bottom = ui.progress(.88),
            background = ui.canvas(1, 1, function(g)
                g:rect(0, 0, 1, 1, {color="#00000002"})
            end)
        }
    }
end}
island.on("animate", function()
    assert(island.theme.apply {
        animated = true, ignore_reduced_motion = true,
        material = [[float4 material(IslandSurface s) { return float4(0, 0, .75, 1) * s.mask; }]],
        composite = [[
            float4 composite(float4 pos : SV_Position) : SV_Target {
                float4 c = pixel(pos);
                [loop] for (uint i = 0; i < count; ++i) {
                    if (!blobs[i].background) continue;
                    float4 bg = content.Load(int4(pos.xy, blobs[i].background, 0));
                    float4 ink = content.Load(int4(pos.xy, blobs[i].layer, 0));
                    if (theme_time > 0 && bg.a > 0 && ink.a == 0 && c.b > 0.5)
                        return float4(1,0,0,1);
                }
                return c;
            }
        ]]
    })
end)
island.on("effects", function()
    assert(island.theme.apply {
        history = true, overlays = true, uniforms = {{0.5, 0, 0, 0}},
        shape = {{0,0}, {1,0}, {1,1}, {.5,.85}, {0,1}},
        textures = {island.ui.image_source("image.png")},
        passes = {
            [[float4 post(float4 p : SV_Position) : SV_Target {
                float alpha = theme_previous.Load(int3(p.xy,0)).a;
                float icon = theme_texture0.SampleLevel(theme_sampler, float2(.5,.5), 0).a;
                return float4(icon, 0, 0, 1) * alpha;
            }]],
            [[float4 post(float4 p : SV_Position) : SV_Target {
                float4 src = theme_previous.Load(int3(p.xy, 0));
                if (theme_uniforms[0].x < 1) return src * theme_uniforms[0].x;
                return float4(0, theme_history.Load(int3(p.xy, 0)).r, 0, src.a);
            }]]
        }
    })
end)
island.on("parameter", function()
    assert(not island.theme.update({}))
    assert(not pcall(island.theme.update, {{1,2,3}}))
    assert(not pcall(island.theme.update, {{1,2,3,0/0}}))
    -- 编译失败后仍能更新原程序，并在下一帧读到此前的历史。
    local ok, err = pcall(island.theme.apply, {passes={"syntax error"}})
    assert(not ok and tostring(err):find("pass1.hlsl", 1, true))
    assert(island.theme.update({{1,0,0,0}}))
end)
island.on("reset", function()
    assert(island.theme.reset())
    assert(not island.theme.update({{1,0,0,0}}))
end)
"##
        ),
    )?;
    let mut probe = Probe::default();
    let routes = probe.routes.clone();
    let mut host = None;
    island_win::run(
        Options {
            probe: Some(&mut probe),
            skip_global_hotkey: true,
            ..Default::default()
        },
        |out| {
            host = Some(Supervisor::development(
                routes.clone(),
                dir,
                move |input| out.send(input).is_ok(),
            )?);
            Ok(move |event| {
                routes.route(event);
            })
        },
    )?;
    host.unwrap().shutdown()?;
    assert!(matches!(probe.step, Step::Done));
    if let Some(path) = env::var_os("ISLAND_EXPORT_THEME_FRAMES") {
        island_win::export_frames(path.into(), probe.frames)?;
    }
    Ok(())
}
