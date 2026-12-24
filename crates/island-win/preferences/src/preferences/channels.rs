use super::{Panel, ui::*};
use gpui::{Context, Div, ParentElement, Pixels, Styled, div};
use island_core::activity::ChannelPolicy;

impl Panel {
    pub(super) fn channels(&mut self, width: Pixels, cx: &mut Context<Self>) -> Div {
        let snapshot = self.snapshot.clone();
        let plugins: Vec<_> = snapshot
            .plugins
            .iter()
            .filter(|p| p.health.running())
            .collect();
        let mut page = column().gap(space::SECTION).child(title("通知与提醒"));
        if self.channel_target.is_none() {
            page = page.child(self.sound_settings(cx));
        }
        if plugins.is_empty() {
            return page.child(empty(self.colors, "\u{ea8f}", "暂无运行中的插件"));
        }
        let target = self.channel_target.as_ref();
        if target.is_some() {
            page = page.child(
                row().child(
                    button("all-channels", "显示全部渠道")
                        .on_click(cx.listener(|p, _, w, cx| p.back(w, cx))),
                ),
            );
        } else {
            let group = cx.weak_entity();
            let kinds = selector(
                key("channel-kind"),
                vec!["全部".into(), "活动".into(), "提醒".into()],
                self.channel_kind,
                move |index, _, cx| {
                    let _ = group.update(cx, |p, cx| {
                        p.channel_kind = index;
                        p.scroll.set_offset(Default::default());
                        cx.notify();
                    });
                },
            );
            let index = plugins
                .iter()
                .position(|p| Some(&p.id) == self.channel_plugin.as_ref())
                .map_or(0, |i| i + 1);
            if index == 0 {
                self.channel_plugin = None;
            }
            let ids: Vec<_> = plugins.iter().map(|p| p.id.clone()).collect();
            let group = cx.weak_entity();
            let filter = combo(
                key("channel-plugin"),
                "按插件筛选",
                std::iter::once("全部插件".into())
                    .chain(plugins.iter().map(|p| p.name.clone().into()))
                    .collect(),
                index,
                false,
                move |i, _, cx| {
                    let _ = group.update(cx, |p, cx| {
                        p.channel_plugin = i.checked_sub(1).map(|i| ids[i].clone());
                        p.scroll.set_offset(Default::default());
                        cx.notify();
                    });
                },
            );
            page = page.child(
                row()
                    .justify_between()
                    .child(div().w(layout::CHANNEL_FILTER).child(kinds))
                    .child(filter),
            );
        }
        let mut entries = Vec::new();
        for p in plugins {
            if self.channel_plugin.as_ref().is_some_and(|id| *id != p.id) {
                continue;
            }
            for channel in p.channels(target) {
                if target.is_some_and(|id| id.plugin != p.id || &*id.channel != channel.name) {
                    continue;
                }
                let kind = match channel.policy {
                    ChannelPolicy::Activity { .. } => 1,
                    ChannelPolicy::Alert { .. } => 2,
                };
                if self.channel_kind == 0 || self.channel_kind == kind {
                    entries.push((p, channel));
                }
            }
        }
        page.child(if entries.is_empty() {
            empty(self.colors, "\u{ea8f}", "没有符合条件的渠道")
        } else {
            self.channel_cards(width, entries, cx)
        })
    }
}
