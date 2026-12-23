use super::Runtime;
use crate::{config_writer::local_sound_refs, tray};
use anyhow::{Context, Result, bail};
use island_core::{
    activity::{AlertId, ChannelId, ChannelPolicy, InterruptionLevel},
    prefs::{BUILTIN_SOUNDS, local_sound},
};
use island_script::PluginSpec;
use island_win::sound::{MAX_BYTES, Wave};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::Path,
    sync::Arc,
};
use toml::Value;

fn read(path: &Path) -> Result<Wave> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(Wave::parse(bytes)?)
}

fn load(key: &str, spec: Option<&PluginSpec>) -> Result<Wave> {
    if let Some(id) = key.strip_prefix("plugin:") {
        let plugin = spec.context("缺少声音所属插件")?;
        let sound = plugin.policy.sounds.get(id).context("插件已移除此声音")?;
        return read(&plugin.source.with_file_name(&sound.file));
    }
    if let Some((hash, _)) = local_sound(key) {
        let mut wave = read(&tray::app_dir()?.join("sounds").join(format!("{hash}.wav")))?;
        wave.local_hash = Some(hash.to_ascii_lowercase());
        return Ok(wave);
    }
    let bytes: &[u8] = match key {
        "builtin:clear" => include_bytes!("../../sounds/clear.wav"),
        "builtin:soft" => include_bytes!("../../sounds/soft.wav"),
        "builtin:drop" => include_bytes!("../../sounds/drop.wav"),
        "builtin:bell" => include_bytes!("../../sounds/bell.wav"),
        "builtin:radar" => include_bytes!("../../sounds/radar.wav"),
        _ => bail!("未找到提醒音"),
    };
    Ok(Wave::parse(bytes.to_vec())?)
}

impl Runtime {
    pub(super) fn local_sounds(&self) -> Result<Arc<[(String, String)]>> {
        let file = self.writers.config.overrides()?;
        let mut sounds = BTreeMap::new();
        // 旧版只把名称写在选项里。副本已丢失时也允许移除失效引用。
        local_sound_refs(&file, |_, hash, name| {
            sounds.insert(hash.to_ascii_lowercase(), name.to_owned());
        });
        let labels = file.get("alert_sound").and_then(|v| v.get("local"));
        let folder = tray::app_dir()?.join("sounds");
        if folder.try_exists()? {
            for entry in fs::read_dir(folder)? {
                let path = entry?.path();
                let Some(hash) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                if path.extension().is_some_and(|e| e == "wav")
                    && hash.len() == 64
                    && hash.bytes().all(|c| c.is_ascii_hexdigit())
                {
                    sounds
                        .entry(hash.to_ascii_lowercase())
                        .or_insert_with(|| format!("声音 {}", &hash[..8]));
                }
            }
        }
        let mut list: Vec<_> = sounds
            .into_iter()
            .map(|(hash, fallback)| {
                let name = labels
                    .and_then(|v| v.get(&hash))
                    .and_then(Value::as_str)
                    .unwrap_or(&fallback);
                (format!("local:{hash}:{name}"), name.to_owned())
            })
            .collect();
        list.sort_by(|a, b| a.1.cmp(&b.1));
        // 不同目录可能有同名 WAV。列表、选择框和移除确认共用可区分的显示名。
        for group in list.chunk_by_mut(|a, b| a.1 == b.1) {
            if group.len() > 1 {
                for (key, label) in group {
                    let (hash, _) = local_sound(key).expect("本地声音键");
                    label.push_str(&format!(" · {}", &hash[..8]));
                }
            }
        }
        Ok(list.into())
    }

    pub(super) fn import_sound(&self, channel: Option<&ChannelId>, path: &Path) -> Result<()> {
        self.writable()?;
        let wave = read(path)?;
        let hash = island_script::package::sha256(wave.bytes());
        let name = path
            .file_stem()
            .context("缺少声音文件名")?
            .to_string_lossy();
        let dir = tray::app_dir()?.join("sounds");
        fs::create_dir_all(&dir)?;
        let file = dir.join(format!("{hash}.wav"));
        // 内容相同的导入共用副本，原文件移动或删除不影响其他渠道。
        if !file.exists() {
            let staged = file.with_extension("tmp");
            fs::write(&staged, wave.bytes())?;
            fs::rename(staged, file)?;
        }
        self.select_sound(channel, format!("local:{hash}:{name}"))
    }

    pub(super) fn remove_sound(&self, key: &str) -> Result<()> {
        self.writable()?;
        let (hash, _) = local_sound(key).context("本地声音标识无效")?;
        let hash = hash.to_ascii_lowercase();
        self.writers.config.reset_sound(&hash)?;
        self.supervisor.refresh_preferences();
        // 引用已复原，即使文件被占用也应先结束当前播放。
        self.player.lock().expect("提醒音播放器").stop_local(&hash);
        let copy = tray::app_dir()?.join("sounds").join(format!("{hash}.wav"));
        if let Err(error) = fs::remove_file(copy)
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(error).context("声音设置已复原，无法删除本地副本，请重试");
        }
        Ok(())
    }

    pub(super) fn listen_local(&self, key: &str) -> Result<()> {
        local_sound(key).context("本地声音标识无效")?;
        let settings =
            island_script::alert_sound_from_overrides(&self.writers.config.overrides()?)?;
        let wave = load(key, None).context("无法读取本地声音")?;
        Ok(self
            .player
            .lock()
            .expect("提醒音播放器")
            .play(wave, settings.volume, None, None)?)
    }

    pub(super) fn play_sound(
        &self,
        channel: Option<&ChannelId>,
        level: Option<InterruptionLevel>,
        loop_owner: Option<AlertId>,
    ) -> Result<()> {
        let mut player = self.player.lock().expect("提醒音播放器");
        // 复用试发的配置事务视图，刚提交静音或选音时不必等下一次插件重扫。
        let file = self.writers.config.overrides()?;
        let settings = island_script::alert_sound_from_overrides(&file)?;
        // 仅用户主动试听可越过全局开关和渠道显示策略，试发仍经桌面仲裁。
        if level.is_some() && (!settings.enabled || settings.volume == 0) {
            return Ok(());
        }
        let spec = channel
            .map(|id| self.routes.plugin_spec(&id.plugin).context("插件已移除"))
            .transpose()?;
        let key = if let (Some(id), Some(plugin)) = (channel, &spec) {
            if let Some(level) = level
                && !plugin.allows_trial(
                    &id.channel,
                    ChannelPolicy::Alert {
                        level,
                        enabled: true,
                    },
                    &file,
                )
            {
                return Ok(());
            }
            file.get("plugins")
                .and_then(|v| {
                    v.get(&plugin.id)?
                        .get("channels")?
                        .get(&*id.channel)?
                        .get("sound")?
                        .as_str()
                })
                .filter(|key| *key != "default")
                .unwrap_or_else(|| plugin.policy.declared_sound(&id.channel))
        } else {
            "default"
        };
        if key == "none" {
            return Ok(());
        }
        let default = || load(&settings.default, None).or_else(|_| load(BUILTIN_SOUNDS[0].0, None));
        let wave = if key == "default" {
            default()?
        } else {
            load(key, spec.as_deref()).or_else(|error| {
                tracing::warn!(%error, "渠道声音不可用，使用默认提醒音");
                default()
            })?
        };
        Ok(player.play(wave, settings.volume, level, loop_owner)?)
    }
}

#[test]
fn removing_a_shared_sound_restores_selections_and_keeps_the_original() -> Result<()> {
    use super::tests::{isolated_installation, start_runtime};
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let plugin = dir.join("plugins/clock");
    fs::create_dir_all(plugin.join("sounds"))?;
    fs::write(
        plugin.join("init.lua"),
        r#"--[[
==IslandPlugin==
@id clock
@name 时钟
@api 1
@version 1
@min_host 0.4.12
==/IslandPlugin==
==Sounds==
bell = { label = "报时", file = "sounds/hour.wav" }
==/Sounds==
==Channels==
hour = { kind = "alert", sound = "plugin:bell", loop = true }
==/Channels==
]]"#,
    )?;
    let path = plugin.join("sounds/hour.wav");
    let bell = include_bytes!("../../sounds/bell.wav");
    fs::write(&path, bell)?;
    let hash = island_script::package::sha256(bell);
    fs::write(
        dir.join("config.toml"),
        format!(
            r#"
[plugins.clock.channels.hour]
level = "prominent"
sound = "local:{hash}:旧名"
[plugins.offline.channels.notice]
sound = "local:{hash}:旧名"
"#
        ),
    )?;
    let runtime = start_runtime(|_| true)?;
    runtime.import_sound(None, &path)?;
    let key = format!("local:{hash}:hour");
    assert_eq!(&*runtime.local_sounds()?, &[(key.clone(), "hour".into())]);
    assert_eq!(load(&key, None)?.bytes(), bell);
    runtime.remove_sound(&key)?;
    assert!(runtime.local_sounds()?.is_empty());
    runtime.supervisor.shutdown()?;
    let saved = island_script::discover(&dir)?;
    assert_eq!(saved.alert_sound.default, BUILTIN_SOUNDS[0].0);
    let spec = &saved.plugins[0];
    assert_eq!(
        spec.policy.overrides["hour"].level,
        Some(InterruptionLevel::Prominent)
    );
    assert!(spec.policy.channel_meta["hour"].loop_sound);
    assert_eq!(
        load(spec.policy.alert_sound("hour"), Some(spec))?.bytes(),
        bell
    );
    assert!(!fs::read_to_string(dir.join("config.toml"))?.contains(&hash));
    Ok(())
}
