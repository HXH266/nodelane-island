use super::{Command, Panel, ui::*};
use gpui::{Context, Div, SharedString, div, prelude::*};
use gpui_component::{Disableable, slider::Slider};
use island_core::{
    activity::ChannelId,
    arbiter::PluginPolicy,
    prefs::{BUILTIN_SOUNDS, local_sound, window::ChannelEdit},
};

// 同一文件换名后重新导入，旧渠道仍指向同一份副本。
fn same_sound(a: &str, b: &str) -> bool {
    a == b
        || matches!((local_sound(a), local_sound(b)), (Some((x, _)), Some((y, _))) if x.eq_ignore_ascii_case(y))
}

impl Panel {
    pub(super) fn sound_settings(&self, cx: &Context<Self>) -> Div {
        let c = self.colors;
        let locked = self.snapshot.config_error.is_some();
        let volume = self.volume.read(cx).value().start().round() as u8;
        let enabled = toggle(
            "alert-sound",
            "允许提醒响铃",
            self.snapshot.environment.alert_sound.enabled,
            locked,
            cx.listener(|p, on, _, cx| p.send(Command::SoundEnabled(*on), cx)),
        );
        let slider = row()
            .child(
                focus_target(row())
                    .w(control::COMBO)
                    .px(space::INSET)
                    .h(control::HEIGHT)
                    .child(
                        Slider::new(&self.volume)
                            .disabled(locked)
                            .accessibility_label(format!("提醒音量，{volume}%")),
                    ),
            )
            .child(
                caption(c, format!("{volume}%"))
                    .w(control::SWITCH.width)
                    .text_right(),
            );
        group(c)
            .child(setting(
                c,
                "允许提醒响铃",
                Some("关闭后仍显示提醒，可随时试听声音。"),
                enabled,
            ))
            .child(divider(c))
            .child(setting(
                c,
                "默认提醒音",
                Some("也可选择 5 秒、2 MiB 以内的 16 位 PCM WAV。"),
                self.sound_choice(None, "默认提醒音", cx),
            ))
            .child(divider(c))
            .child(setting(c, "提醒音量", None, slider))
            .when(
                !self.snapshot.environment.local_sounds.is_empty(),
                |group| group.child(divider(c)).child(self.local_sounds(cx)),
            )
    }

    fn local_sounds(&self, cx: &Context<Self>) -> Div {
        let c = self.colors;
        let env = &self.snapshot.environment;
        let sounds = env.local_sounds.iter().map(|(sound, name)| {
            let listen = icon_button(("play-local", key(sound)), "\u{e768}", format!("试听 {name}"))
                .disabled(env.alert_sound.volume == 0)
                .on_click(cx.listener({
                    let sound = sound.clone();
                    move |p, _, _, cx| p.send(Command::ListenLocal(sound.clone()), cx)
                }));
            let remove = icon_button(("remove-local", key(sound)), "\u{e711}", format!("移除 {name}"))
                .disabled(self.snapshot.config_error.is_some())
                .on_click(cx.listener({
                    let sound = sound.clone();
                    let title = format!("移除本地声音「{name}」？");
                    move |p, _, w, cx| p.confirm(
                        title.clone(),
                        "只删除 Island 保存的副本，保留原文件。若默认提醒音使用了它，将恢复为「清脆」；选用它的渠道将恢复为「插件默认」。".into(),
                        "移除",
                        Command::RemoveSound(sound.clone()),
                        w, cx,
                    )
                }));
            row()
                .max_w_full()
                .rounded(radius::CONTROL)
                .bg(c.pressed)
                .child(listen)
                .child(div().min_w_0().truncate().child(name.to_owned()))
                .child(remove)
        });
        setting(
            c,
            "本地声音",
            None,
            row().flex_wrap().flex_1().justify_end().children(sounds),
        )
    }

    pub(super) fn sound_choice(
        &self,
        channel: Option<(&ChannelId, &PluginPolicy)>,
        name: &str,
        cx: &Context<Self>,
    ) -> Div {
        let env = &self.snapshot.environment;
        let label = |key: &str| {
            BUILTIN_SOUNDS
                .iter()
                .find_map(|&(id, label)| (id == key).then_some(label))
                .or_else(|| {
                    env.local_sounds
                        .iter()
                        .find_map(|(id, label)| same_sound(id, key).then_some(label.as_str()))
                })
        };
        let default = &env.alert_sound.default;
        let default_label = label(default).unwrap_or("清脆");
        let mut options: Vec<(String, SharedString)> = Vec::new();
        let (selected, silent) = if let Some((id, policy)) = channel {
            let declared = policy.declared_sound(&id.channel);
            let declared_label = match declared {
                "none" => "无声音",
                "default" => default_label,
                key => key
                    .strip_prefix("plugin:")
                    .and_then(|k| policy.sounds.get(k))
                    .map(|s| s.label.as_str())
                    .or_else(|| label(key))
                    .unwrap_or(default_label),
            };
            options.push((String::new(), format!("插件默认 · {declared_label}").into()));
            options.push(("none".into(), "无声音".into()));
            let selected = policy
                .overrides
                .get(&id.channel)
                .and_then(|v| v.sound.as_deref())
                .unwrap_or("");
            (selected, policy.alert_sound(&id.channel) == "none")
        } else {
            (default.as_str(), false)
        };
        options.extend(BUILTIN_SOUNDS.map(|(key, name)| (key.into(), name.into())));
        if let Some((_, policy)) = channel {
            options.extend(policy.sounds.iter().map(|(key, sound)| {
                (
                    format!("plugin:{key}"),
                    format!("插件 · {}", sound.label).into(),
                )
            }));
        }
        options.extend(
            env.local_sounds
                .iter()
                .map(|(key, name)| (key.clone(), format!("本地 · {name}").into())),
        );
        let index = options
            .iter()
            .position(|(key, _)| same_sound(key, selected))
            .unwrap_or_else(|| {
                options.push((selected.into(), format!("已失效 · {default_label}").into()));
                options.len() - 1
            });
        let (keys, mut labels): (Vec<_>, Vec<_>) = options.into_iter().unzip();
        labels.push("选择本地声音…".into());
        let target = channel.map(|(id, _)| id.clone());
        let tag = key(("sound", &target));
        let listen = icon_button(("listen", tag), "\u{e768}", format!("{name}：试听"))
            .disabled(silent || self.snapshot.environment.alert_sound.volume == 0)
            .on_click(cx.listener({
                let target = target.clone();
                move |p, _, _, cx| p.send(Command::Listen(target.clone()), cx)
            }));
        let select = combo(
            tag,
            format!("{name}：提醒声音"),
            labels,
            index,
            self.snapshot.config_error.is_some(),
            cx.processor(move |p, i: usize, w, cx| match (keys.get(i), &target) {
                (None, _) => p.pick(Pick::Sound(target.clone()), w, cx),
                (Some(key), Some(id)) => p.send(
                    Command::Channel(
                        id.clone(),
                        ChannelEdit::Sound((!key.is_empty()).then(|| key.clone())),
                    ),
                    cx,
                ),
                (Some(key), None) => p.send(Command::DefaultSound(key.clone()), cx),
            }),
        );
        row().child(select).child(listen)
    }
}
