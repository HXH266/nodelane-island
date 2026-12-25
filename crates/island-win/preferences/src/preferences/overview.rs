use super::{Command, Panel, Snapshot, ui::*};
use gpui::{prelude::*, *};
use gpui_component::{Disableable, button::Button};
use island_core::{
    activity::{ActivityId, ChannelId, ChannelPolicy, Residency},
    prefs::{PluginHealth, PriorityItem, reorder_priorities, window::Plugin},
};
use std::{cell::Cell, cmp::Reverse, collections::BTreeMap, sync::Arc};

pub(super) fn dock(s: &Snapshot) -> Vec<(&Plugin, PriorityItem)> {
    // 和写入端一样按渠道类型判断；活动暂未发布或渠道关闭，仍保留顺位。
    let mut items = Vec::new();
    for p in s.plugins.iter().filter(|p| p.health.running()) {
        if p.channels(None)
            .any(|ch| matches!(ch.policy, ChannelPolicy::Activity { .. }))
        {
            let item = PriorityItem {
                id: p.id.clone(),
                default: p.reported_priority.unwrap_or(50),
                override_priority: p.policy.priority,
            };
            items.push((p, item));
        }
    }
    items.sort_by_key(|(_, item)| Reverse(item.effective()));
    items
}

struct Parked<'a> {
    plugin: &'a Plugin,
    id: ActivityId,
    active: bool,
}

#[derive(Default)]
struct Parking<'a> {
    groups: Vec<Vec<Parked<'a>>>,
    expired: Vec<ActivityId>,
}

fn parking(s: &Snapshot) -> Parking<'_> {
    let plugins: BTreeMap<_, _> = s.plugins.iter().map(|p| (&*p.id, p)).collect();
    let mut active = BTreeMap::new();
    for p in s.plugins.iter().filter(|p| p.health.running()) {
        for a in &p.activities {
            if a.detached && p.policy.activity_channel(&a.channel).1 != Residency::Off {
                active.insert(
                    ActivityId {
                        plugin: p.id.clone(),
                        id: a.id.clone(),
                    },
                    p,
                );
            }
        }
    }
    // 安装与加载可能分批到达。只有两份清单完整且都找不到插件，才能认定位置过期。
    let complete = !s.scanning
        && s.rejected.is_empty()
        && !s.store.busy
        && !s.store.checking
        && s.store.error.is_none()
        && !s
            .plugins
            .iter()
            .any(|p| matches!(p.health, PluginHealth::Unloaded { .. }))
        && s.store
            .managed
            .iter()
            .all(|id| plugins.contains_key(id.as_str()));
    let mut result = Parking::default();
    for saved in s.placements.iter() {
        let mut group = Vec::new();
        for id in &saved.members {
            match plugins.get(&*id.plugin) {
                Some(p) if p.health.running() => group.push(Parked {
                    plugin: p,
                    id: id.clone(),
                    active: active.remove(id).is_some(),
                }),
                None if complete && !s.store.installing.contains_key(id.plugin.as_ref()) => {
                    result.expired.push(id.clone())
                }
                // 混合组只归位可见成员；离线成员的位置留给下次启动。
                _ => {}
            }
        }
        if !group.is_empty() {
            result.groups.push(group);
        }
    }
    // 刚拖出的活动可能比保存位置先到。
    for (id, plugin) in active {
        result.groups.push(vec![Parked {
            plugin,
            id,
            active: true,
        }]);
    }
    result
}

#[derive(Clone)]
struct Grip {
    id: Arc<str>,
    name: String,
    colors: Colors,
}

impl Render for Grip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.colors
            .floating(group(self.colors))
            .w_auto()
            .max_w(layout::DRAG_LABEL_MAX)
            .p(space::INSET)
            .text_color(self.colors.text)
            .child(div().truncate().child(self.name.clone()))
    }
}

impl Panel {
    pub(super) fn overview(&self, width: gpui::Pixels, cx: &Context<Self>) -> Div {
        column()
            .gap(space::SECTION)
            .child(title("停靠管理"))
            .child(self.dock_order(width, cx))
            .child(self.parking_section(cx))
            .child(self.fullscreen_channels(cx))
    }

    fn move_plugin(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        if from == to || self.snapshot.config_error.is_some() {
            return;
        }
        // 拖动期间可能有插件启停，按两端 ID 在最新顺位中重新定位。
        let items: Vec<_> = dock(&self.snapshot)
            .into_iter()
            .map(|(_, item)| item)
            .collect();
        let index = |id: &str| items.iter().position(|item| &*item.id == id);
        let (Some(from), Some(to)) = (index(from), index(to)) else {
            return;
        };
        match reorder_priorities(&items, from, to) {
            // 50 只是未自报时的参考值，是否等于真实默认值由写入端判断。
            Ok(changes) => self.send(
                Command::Priorities(changes.into_iter().map(|(id, v)| (id, Some(v))).collect()),
                cx,
            ),
            Err(_) => {
                self.error = Some("当前顺位无法调整，请先复原部分插件的优先级。".into());
                cx.notify();
            }
        }
    }

    fn overview_label(&self, p: &Plugin, name: String, detail: String) -> Div {
        let c = self.colors;
        let image = p.image.as_deref().and_then(|i| self.images.get(i));
        let text = column()
            .flex_1()
            .gap_0()
            .child(div().truncate().child(name))
            .child(caption(c, detail).truncate());
        row()
            .flex_1()
            .gap(space::MD)
            .child(tile_icon(
                c,
                &p.id,
                p.icon.as_ref(),
                image,
                tile::ICON_COMPACT,
            ))
            .child(text)
    }

    fn dock_order(&self, width: Pixels, cx: &Context<Self>) -> Div {
        let c = self.colors;
        let items = dock(&self.snapshot);
        if items.is_empty() {
            return section(
                "停靠顺位",
                card(c).child(caption(c, "暂无参与停靠的插件。")),
            );
        }
        let locked = self.snapshot.config_error.is_some();
        let movable = !locked && items.len() > 1;
        let reset: Vec<_> = items
            .iter()
            .filter(|(_, i)| i.override_priority.is_some())
            .map(|(_, i)| (i.id.clone(), None))
            .collect();
        let all = button("reset-order", "全部复原")
            .disabled(locked || reset.is_empty())
            .on_click(cx.listener(move |p, _, w, cx| {
                p.confirm(
                    "复原全部停靠顺位？".into(),
                    format!(
                        "将移除 {} 个插件的自定义优先级，改用插件默认值。",
                        reset.len()
                    ),
                    "全部复原",
                    Command::Priorities(reset.clone()),
                    w,
                    cx,
                );
            }));
        let order = key(items.iter().map(|(_, i)| &i.id).collect::<Vec<_>>());
        let mut list = group(c).on_children_prepainted(move |_, w, cx| {
            // 后台回执重新排版后，再把键盘焦点所在的插件滚入视口。
            let previous = w.use_state(cx, |_, _| Cell::new(order));
            if previous.read(cx).replace(order) != order && w.last_input_was_keyboard() {
                w.on_next_frame(|w, cx| w.dispatch_action(Box::<Reveal>::default(), cx));
            }
        });
        for (i, (p, item)) in items.iter().enumerate() {
            let id = &p.id;
            let count = p
                .activities
                .iter()
                .filter(|a| p.policy.activity_channel(&a.channel).1 != Residency::Off)
                .count();
            let source = if item.override_priority.is_some() {
                "自定义"
            } else if p.reported_priority.is_some() {
                "默认"
            } else {
                "参考"
            };
            let status = format!("{count} 项活动  ·  {source}优先级 {}", item.effective());
            let grip = row()
                .id(key(("grip", id)))
                .role(Role::Image)
                .aria_label(format!("{}的顺位拖动手柄", p.name))
                .size(control::HEIGHT)
                .justify_center()
                .text_color(if movable { c.secondary } else { c.disabled })
                .child(icon("\u{e76f}"))
                .when(movable, |el| {
                    el.cursor_grab().on_drag(
                        Grip {
                            id: id.clone(),
                            name: p.name.clone(),
                            colors: c,
                        },
                        |grip, _, _, cx| cx.new(|_| grip.clone()),
                    )
                });
            let from = id.clone();
            let up = i.checked_sub(1).map(|n| items[n].1.id.clone());
            let down = items.get(i + 1).map(|(_, item)| item.id.clone());
            let change = |label, glyph, to: Option<Arc<str>>| {
                let from = id.clone();
                icon_button(key((label, id)), glyph, format!("{label}{}", p.name))
                    .disabled(locked || to.is_none())
                    .on_click(cx.listener(move |p, _, _, cx| {
                        if let Some(to) = &to {
                            p.move_plugin(&from, to, cx);
                        }
                    }))
            };
            let arrows = row()
                .gap_0()
                .child(change("上移", "\u{e70e}", up.clone()))
                .child(change("下移", "\u{e70d}", down.clone()));
            let link = self
                .plugin_link(
                    id,
                    format!("第 {} 位，{}，{status}，查看插件", i + 1, p.name),
                    cx,
                )
                .flex_1()
                .min_w_0()
                .flex_row()
                .items_center()
                .p(space::XS)
                .child(self.overview_label(p, p.name.clone(), status))
                .when(movable, |el| {
                    el.aria_description("按上、下方向键调整顺位")
                        .on_key_down(cx.listener(move |p, e: &KeyDownEvent, w, cx| {
                            if e.keystroke.modifiers.modified() || e.is_held {
                                return;
                            }
                            let to = match e.keystroke.key.as_str() {
                                "up" => &up,
                                "down" => &down,
                                _ => return,
                            };
                            w.prevent_default();
                            cx.stop_propagation();
                            if let Some(to) = to {
                                p.move_plugin(&from, to, cx);
                            }
                        }))
                });
            let reset = self
                .action(
                    key(("reset", id)),
                    "复原",
                    Command::Priorities(vec![(id.clone(), None)]),
                    cx,
                )
                .accessibility_label(format!("复原{}的优先级", p.name))
                .disabled(locked || item.override_priority.is_none());
            let to = id.clone();
            let entry = row()
                .pl(space::SM)
                .pr(space::CARD_X)
                .py(space::COMPACT)
                .when(width < layout::DOCK_COMPACT_AT, |r| r.gap(space::XS))
                .child(grip)
                .child(link)
                .child(arrows)
                .child(reset)
                .when(movable, |r| {
                    r.drag_over::<Grip>(move |style, _, _, _| style.bg(tint(c.accent)))
                        .on_drop(cx.listener(move |p, grip: &Grip, _, cx| {
                            p.move_plugin(&grip.id, &to, cx)
                        }))
                });
            list = list.when(i != 0, |l| l.child(divider(c))).child(entry);
        }
        let header = row()
            .justify_between()
            .child(heading("停靠顺位"))
            .child(all);
        column()
            .flex_shrink_0()
            .child(header)
            .when(movable, |el| {
                el.child(caption(
                    c,
                    "拖动手柄，或选中插件后按 ↑ ↓ 调整顺位。空间不足时，靠前的活动优先完整显示。",
                ))
            })
            .child(list)
    }

    fn position_button(
        &self,
        label: &'static str,
        ids: Vec<ActivityId>,
        prune: bool,
        cx: &Context<Self>,
    ) -> Button {
        let locked = self.snapshot.config_error.is_some() || (prune && self.store_busy());
        button(key((label, &ids)), label)
            .disabled(ids.is_empty() || locked)
            .on_click(cx.listener(move |p, _, w, cx| {
                let Some(first) = ids.first() else { return };
                let panel = cx.weak_entity();
                let count = ids.len();
                let (title, message) = if prune {
                    (
                        "清理过期位置？".into(),
                        format!(
                            "将删除已移除插件的 {count} 条停放记录。重新安装后无法恢复这些位置。"
                        ),
                    )
                } else {
                    let name = p
                        .snapshot
                        .plugins
                        .iter()
                        .find(|p| p.id == first.plugin)
                        .map_or(&*first.plugin, |p| p.name.as_str());
                    let title = if count == 1 {
                        format!("将「{name} · {}」归位？", first.id)
                    } else {
                        format!("将 {count} 项活动归位？")
                    };
                    (
                        title,
                        "将清除停放位置。暂未显示的活动下次会回到停靠区。".into(),
                    )
                };
                let ids = ids.clone();
                let submit = move |_: &mut Window, cx: &mut App| {
                    let _ = panel.update(cx, |p, cx| {
                        if p.snapshot.config_error.is_some() {
                            return;
                        }
                        // 确认期间可能重装、停用或重新扫描，不能对失效的成员清单执行删除。
                        let current = parking(&p.snapshot);
                        let parked =
                            |id: &ActivityId| current.groups.iter().flatten().any(|a| a.id == *id);
                        if prune && !p.store_busy() && current.expired == ids {
                            p.send(Command::Prune(ids.clone()), cx);
                        } else if !prune && ids.iter().all(parked) {
                            p.send(Command::Return(ids.clone()), cx);
                        } else {
                            p.error = Some("停放列表已变化，请重新确认。".into());
                            cx.notify();
                        }
                    });
                };
                confirm(title, message, label, submit, w, cx);
            }))
    }

    fn parking_section(&self, cx: &Context<Self>) -> Div {
        let c = self.colors;
        let Parking { groups, expired } = parking(&self.snapshot);
        let all = groups.iter().flatten().map(|a| a.id.clone()).collect();
        let mut content = column().flex_shrink_0().child(
            row()
                .justify_between()
                .child(heading("停放位置"))
                .child(self.position_button("全部归位", all, false, cx)),
        );
        if groups.is_empty() && expired.is_empty() {
            return content.child(card(c).child(caption(c, "暂无停放的活动。")));
        }
        for members in groups {
            let mut block = group(c);
            let combined = members.len() > 1;
            if combined {
                let ids = members.iter().map(|a| a.id.clone()).collect();
                block = block.child(setting(
                    c,
                    format!("停放组 · {} 项活动", members.len()),
                    None,
                    self.position_button("整组归位", ids, false, cx),
                ));
            }
            for a in members {
                let status = if a.active {
                    "停放中"
                } else {
                    "已记住位置"
                };
                let detail = format!("{status} · {}", a.id.id);
                let back = self
                    .position_button("归位", vec![a.id], false, cx)
                    .accessibility_label(format!("将{}归位，{detail}", a.plugin.name));
                block = block.when(combined, |b| b.child(divider(c))).child(
                    row()
                        .px(space::CARD_X)
                        .py(space::INSET)
                        .child(self.overview_label(a.plugin, a.plugin.name.clone(), detail))
                        .child(back),
                );
            }
            content = content.child(block);
        }
        if !expired.is_empty() {
            content = content.child(group(c).child(setting(
                c,
                format!("{} 条过期位置", expired.len()),
                Some("这些活动所属的插件已移除。"),
                self.position_button("清理", expired, true, cx),
            )));
        }
        content
    }

    fn fullscreen_channels(&self, cx: &Context<Self>) -> Div {
        let c = self.colors;
        let mut list = group(c);
        let mut first = true;
        for p in self.snapshot.plugins.iter().filter(|p| p.health.running()) {
            // 关闭提醒仍保留穿透偏好，但不具备实际穿透资格。
            for ch in p.channels(None).filter(|ch| {
                ch.fullscreen && matches!(ch.policy, ChannelPolicy::Alert { enabled: true, .. })
            }) {
                let id = ChannelId::new(&p.id, ch.name);
                let label = p
                    .policy
                    .channel_meta
                    .get(ch.name)
                    .and_then(|m| m.label.as_deref())
                    .unwrap_or(ch.name);
                let link = tile_link(
                    c,
                    key(("fullscreen", &id)),
                    format!("查看{}的{label}渠道", p.name),
                )
                .flex_row()
                .items_center()
                .py(space::INSET)
                .child(self.overview_label(p, label.to_owned(), p.name.clone()))
                .child(icon("\u{e76c}").text_color(c.secondary))
                .on_click(cx.listener(move |p, _, w, cx| p.go_channel(id.clone(), w, cx)));
                list = list.when(!first, |l| l.child(divider(c))).child(link);
                first = false;
            }
        }
        section(
            "全屏穿透名单",
            list.when(first, |l| {
                l.p(space::LG)
                    .child(caption(c, "暂无允许在全屏时显示的强提醒。"))
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Snapshot, parking};
    use island_core::activity::{ActivityId, DetachedGroup, Placement};
    use std::sync::Arc;

    #[test]
    fn incomplete_inventory_never_expires_saved_positions() {
        let id = ActivityId::new("timer", "focus");
        let mut s = Snapshot {
            placements: vec![DetachedGroup {
                members: vec![id.clone()],
                placement: Placement::clamped(0.2, 0.5),
            }]
            .into(),
            scanning: true,
            ..Snapshot::default()
        };
        assert!(parking(&s).expired.is_empty());
        s.scanning = false;
        Arc::make_mut(&mut s.store).error = Some("无法读取安装记录".into());
        assert!(parking(&s).expired.is_empty());
        Arc::make_mut(&mut s.store).error = None;
        assert_eq!(parking(&s).expired, [id]);
        Arc::make_mut(&mut s.store).managed.insert("timer".into());
        assert!(parking(&s).expired.is_empty());
    }
}
