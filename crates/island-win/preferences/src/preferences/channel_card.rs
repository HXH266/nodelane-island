use super::{Command, Panel, preview::stage_frame, ui::*};
use gpui::{ClickEvent, Div, Pixels, Role, SharedString, prelude::*};
use gpui_component::{Disableable, tooltip::Tooltip};
use island_core::{
    activity::{ChannelId, ChannelPolicy, InterruptionLevel::*, Residency::*},
    prefs::{
        PREVIEW_TIMEOUT, PreviewUnavailable,
        window::{Channel, ChannelEdit, Plugin},
    },
};

fn preview_error(error: &PreviewUnavailable) -> SharedString {
    match error {
        PreviewUnavailable::NotRunning => "插件未运行，无法预览".into(),
        PreviewUnavailable::NotImplemented => "此渠道未提供预览".into(),
        PreviewUnavailable::TimedOut => {
            format!("预览超时（{} ms）", PREVIEW_TIMEOUT.as_millis()).into()
        }
        // 插件异常可能含有私人内容，卡片和读屏只使用宿主文案。
        PreviewUnavailable::Failed(_) => "无法获取插件预览，请查看诊断".into(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ChannelGroup {
    Activity,
    Status,
    Warning,
}

impl ChannelGroup {
    fn from_default(policy: ChannelPolicy) -> Self {
        match policy {
            ChannelPolicy::Activity { .. } => Self::Activity,
            ChannelPolicy::Alert { level: Peek, .. } => Self::Status,
            ChannelPolicy::Alert {
                level: Banner | Prominent,
                ..
            } => Self::Warning,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Activity => "常驻活动",
            Self::Status => "状态提醒",
            Self::Warning => "预警提醒",
        }
    }
}

impl Panel {
    pub(super) fn channel_cards(
        &mut self,
        width: Pixels,
        mut entries: Vec<(&Plugin, Channel<'_>)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let c = self.colors;
        let mut grid = grid(width, tile::CHANNEL_MIN);
        let mut ids = Vec::with_capacity(entries.len());
        // 按声明分组，修改打扰等级时卡片保持原位。隐式提醒默认使用横幅。
        let group = |(plugin, channel): &(&Plugin, Channel<'_>)| {
            let (default, _) = plugin
                .policy
                .channel_config(channel.name)
                .expect("偏好渠道均有声明或隐式默认值");
            ChannelGroup::from_default(default)
        };
        entries.sort_by_key(group);
        let mut previous = None;
        for entry in entries {
            let current = group(&entry);
            if self.channel_target.is_none() && previous != Some(current) {
                grid = grid.child(heading(current.title()).col_span_full());
                // 分组标题和卡片共用网格，保持可见项下标与渠道一一对应。
                ids.push(None);
                previous = Some(current);
            }
            let (plugin, channel) = entry;
            let id = ChannelId::new(&plugin.id, channel.name);
            let tag = key(("channel", &id));
            let meta = plugin.policy.channel_meta.get(channel.name);
            let label = meta
                .and_then(|m| m.label.as_deref())
                .unwrap_or(channel.name);
            let description = meta
                .and_then(|m| m.description.as_deref())
                .filter(|s| !s.trim().is_empty());
            let name = SharedString::from(format!("{} · {label}", plugin.name));
            let image = plugin.image.as_deref().and_then(|i| self.images.get(i));
            let tooltip = name.clone();
            let header = row()
                .gap(space::MD)
                .child(tile_icon(
                    c,
                    &plugin.id,
                    plugin.icon.as_ref(),
                    image,
                    tile::ICON,
                ))
                .child(
                    column()
                        .flex_1()
                        .gap(space::XXS)
                        .child(heading(SharedString::new(label)).truncate())
                        .child(caption(c, SharedString::new(&plugin.name)).truncate()),
                )
                .id(("channel-header", tag))
                .tooltip(move |w, cx| Tooltip::new(tooltip.clone()).build(w, cx));

            let placeholder = |message: SharedString| {
                stage_frame(c).child(
                    caption(c, message.clone())
                        .id("preview-status")
                        .role(Role::Status)
                        .aria_label(message),
                )
            };
            let running = plugin.health.running();
            let available = running && plugin.preview;
            let preview = match (running, plugin.preview, self.snapshot.previews.get(&id)) {
                (false, ..) => placeholder(preview_error(&PreviewUnavailable::NotRunning)),
                (_, false, _) => placeholder("插件未注册预览".into()),
                (_, _, None) => placeholder("正在加载预览…".into()),
                (_, _, Some(Err(e))) => placeholder(preview_error(e)),
                (_, _, Some(Ok(response))) => {
                    let level = match channel.policy {
                        ChannelPolicy::Activity { .. } => None,
                        ChannelPolicy::Alert { level, .. } => Some(level),
                    };
                    self.stage(tag, response.clone(), level, &name, cx)
                }
            };
            let controls = self.channel_controls(plugin, &id, &name, channel, available, cx);
            grid = grid.child(
                card(c)
                    .id(("channel-card", tag))
                    .role(Role::Group)
                    .aria_label(name)
                    .child(header)
                    .when_some(description, |d, text| {
                        let text = SharedString::new(text);
                        d.aria_description(text.clone())
                            .child(caption(c, text).line_clamp(typography::SUMMARY_LINES))
                    })
                    .child(preview)
                    .child(controls.flex_grow(1.)),
            );
            // 可见性按网格子项的下标回传。离线卡也占一项，关闭渠道仍可预览。
            ids.push(available.then_some(id));
        }
        self.channel_grid(grid, ids, cx)
    }

    fn channel_controls(
        &self,
        plugin: &Plugin,
        id: &ChannelId,
        name: &str,
        channel: Channel<'_>,
        available: bool,
        cx: &Context<Self>,
    ) -> Div {
        use ChannelEdit::*;
        let locked = self.snapshot.config_error.is_some();
        let switch = |label: &'static str, checked, edit: fn(bool) -> ChannelEdit| {
            let target = id.clone();
            row()
                .flex_none()
                .gap(space::COMPACT)
                .child(label)
                .child(toggle(
                    key((id, label)),
                    format!("{name}：{label}"),
                    checked,
                    locked,
                    cx.listener(move |p, next, _, cx| {
                        p.send(Command::Channel(target.clone(), edit(*next)), cx)
                    }),
                ))
        };
        let mut footer = row().flex_wrap().gap_x(space::MD);
        let reset = Command::Channel(id.clone(), Reset);
        let mut actions = row().ml_auto().flex_none().child(
            self.action("reset-channel", "复原", reset, cx)
                .accessibility_label(format!("{name}：复原"))
                .disabled(locked || !channel.changed),
        );
        let (field, choices) = match channel.policy {
            ChannelPolicy::Activity { resident } => (
                "常驻策略",
                [("始终", Always), ("按需", OnDemand), ("关闭", Off)]
                    .map(|(s, v)| (s, v == resident, Resident(v))),
            ),
            ChannelPolicy::Alert { level, enabled } => {
                footer = footer.child(switch("允许提醒", enabled, Enabled));
                if level == Prominent {
                    footer = footer.child(switch("全屏穿透", channel.fullscreen, BreakFullscreen));
                }
                // 仅显式试发重新请求 Alert；同一次连击不替换在途请求。
                let target = id.clone();
                actions = actions.child(
                    button("test-alert", "试发")
                        .accessibility_label(format!("{name}：试发"))
                        .disabled(!available || !enabled)
                        .on_click(cx.listener(move |p, e: &ClickEvent, _, cx| {
                            if e.click_count() <= 1 {
                                p.send(Command::TestAlert(target.clone()), cx);
                            }
                        })),
                );
                (
                    "打扰等级",
                    [("轻提醒", Peek), ("横幅", Banner), ("强提醒", Prominent)]
                        .map(|(s, v)| (s, v == level, Level(v))),
                )
            }
        };
        let target = id.clone();
        let policy = combo(
            key((id, field)),
            format!("{name}：{field}"),
            choices
                .iter()
                .map(|(s, ..)| SharedString::new_static(s))
                .collect(),
            choices
                .iter()
                .position(|(_, selected, _)| *selected)
                .expect("当前策略有对应选项"),
            locked,
            cx.processor(move |p, i: usize, _, cx| {
                p.send(Command::Channel(target.clone(), choices[i].2.clone()), cx)
            }),
        );
        let mut controls = column()
            .child(
                row()
                    .flex_wrap()
                    .justify_between()
                    .child(field)
                    .child(policy),
            )
            .when(
                matches!(channel.policy, ChannelPolicy::Alert { .. }),
                |controls| {
                    controls.child(
                        row()
                            .flex_wrap()
                            .justify_between()
                            .child("提醒声音")
                            .child(self.sound_choice(Some((id, &plugin.policy)), name, cx)),
                    )
                },
            )
            .child(footer.mt_auto().child(actions));
        if let Some((failed, error)) = &self.snapshot.trial_error
            && failed == id
        {
            controls = controls.child(info_bar(
                self.colors,
                Severity::Error,
                format!("上次试发失败：{}", preview_error(error)),
            ));
        }
        controls
    }
}
