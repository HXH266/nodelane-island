use super::{
    Command, Panel,
    navigation::{Leave, PluginTab},
    ui::*,
};
use gpui::{AssetSource, ClipboardItem, Div, Pixels, SharedString, Window, div, prelude::*};
use gpui_component::{
    Disableable, Icon, IconName,
    button::ButtonVariants,
    menu::{PopupMenu, PopupMenuItem},
    tooltip::Tooltip,
};
use island_core::activity::{ActivityId, Residency};
use island_core::prefs::{
    PluginHealth, Subpage,
    store::Action,
    window::{Open, Plugin},
};
use std::{collections::BTreeSet, sync::Arc};

// GPUI 默认图标集不含键盘和回收站，只补齐菜单需要的两枚图标。
gpui_kit_assets::icon_assets!(MenuIcons, [Keyboard, Trash]);

fn menu_icon(name: gpui_kit_assets::IconName) -> Icon {
    let svg = MenuIcons
        .load(&name.path())
        .expect("内嵌资源")
        .expect("已打包的菜单图标");
    Icon::default().data(&svg)
}

fn reloadable(plugin: &Plugin) -> bool {
    plugin.policy.enabled
        && !matches!(
            plugin.health,
            PluginHealth::Disabled | PluginHealth::SafeMode { .. }
        )
}

fn activity_targets(plugin: &Plugin, hidden: bool) -> Vec<(SharedString, Command)> {
    if hidden || !plugin.health.running() {
        return Vec::new();
    }
    plugin
        .activities
        .iter()
        // 按需、折叠的活动可能没有当前呈现，仍可展开；已关闭的渠道不能从这里绕过。
        .filter(|a| plugin.policy.activity_channel(&a.channel).1 != Residency::Off)
        .map(|a| {
            // 同一渠道可能发布多个活动，保留 ID 供用户区分。
            let id = a.id.escape_debug();
            let meta = plugin.policy.channel_meta.get(&a.channel);
            let label = match meta.and_then(|m| m.label.as_deref()) {
                Some(name) => format!("{name}（{id}）"),
                None => id.to_string(),
            };
            let target = ActivityId::new(&plugin.id, &a.id);
            (label.into(), Command::OpenActivity(target))
        })
        .collect()
}

fn plugin_tabs(
    tabs: &[Subpage],
    saved: &mut PluginTab,
    shortcuts: bool,
) -> (Vec<(PluginTab, SharedString)>, usize) {
    let mut items = Vec::with_capacity(tabs.len().max(1) + 2);
    for tab in tabs {
        let id = PluginTab::Settings(Some(tab.id.clone()));
        items.push((id, tab.title.clone().into()));
    }
    if items.is_empty() {
        items.push((PluginTab::Settings(None), "设置".into()));
    }
    if shortcuts {
        items.push((PluginTab::Shortcuts, "快捷键".into()));
    } else if *saved == PluginTab::Shortcuts {
        // 最后一项快捷命令消失时留在宿主分段，不为回退挂载业务页。
        *saved = PluginTab::Diagnostics;
    }
    items.push((PluginTab::Diagnostics, "渠道与诊断".into()));
    if let Some(i) = items.iter().position(|(tab, _)| tab == saved) {
        return (items, i);
    }
    // 等动态页到达再决定是否回到首段，加载期间仍记住原子页 ID。
    if !tabs.is_empty() {
        *saved = items[0].0.clone();
    }
    (items, 0)
}

impl Panel {
    pub(super) fn plugin_menu(
        id: Arc<str>,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + Clone + use<> {
        let panel = cx.weak_entity();
        move |mut menu, w, cx| {
            let Some(entity) = panel.upgrade() else {
                return menu;
            };
            let p = entity.read(cx);
            let snapshot = p.snapshot.clone();
            let Some(plugin) = snapshot.plugins.iter().find(|s| s.id == id) else {
                return menu;
            };
            let disabled = p.store_busy() || !p.can_uninstall(plugin);
            let weak = panel.clone();
            let send = move |label: SharedString, command: Command| {
                let weak = weak.clone();
                PopupMenuItem::new(label).on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |p, cx| p.send(command.clone(), cx));
                })
            };
            let tab = |label, tab: PluginTab| {
                let panel = panel.clone();
                let id = id.clone();
                PopupMenuItem::new(label).on_click(move |_, w, cx| {
                    let _ = panel.update(cx, |p, cx| {
                        p.open_plugin(id.clone(), tab.clone(), None, w, cx)
                    });
                })
            };
            menu = menu
                .min_w(control::COMBO)
                .accessibility_label(format!("{} 的操作", plugin.name));
            let targets = activity_targets(plugin, snapshot.hidden);
            let expand = "在岛上展开";
            let icon = IconName::Maximize;
            menu = match targets.as_slice() {
                [] => menu,
                [(_, command)] => menu.item(send(expand.into(), command.clone()).icon(icon)),
                _ => {
                    let send = send.clone();
                    menu.submenu_with_icon(Some(icon.into()), expand, w, cx, move |sub, _, _| {
                        let mut sub = sub.scrollable(true);
                        for (label, command) in &targets {
                            sub = sub.item(send(label.clone(), command.clone()));
                        }
                        sub
                    })
                }
            };
            menu = menu.item(tab("插件设置", PluginTab::Settings(None)).icon(IconName::Settings));
            let shortcuts = &snapshot.environment.shortcuts;
            if shortcuts.iter().any(|s| s.plugin.as_ref() == Some(&id)) {
                let keyboard = menu_icon(gpui_kit_assets::IconName::Keyboard);
                menu = menu.item(tab("快捷键", PluginTab::Shortcuts).icon(keyboard));
            }
            menu = menu
                .item(tab("渠道与诊断", PluginTab::Diagnostics).icon(IconName::Info))
                .separator();
            if reloadable(plugin) {
                let reload = send("重载插件".into(), Command::Reload(id.clone()));
                menu = menu.item(reload.icon(IconName::RefreshCw));
            }
            let open = Command::Open(Open::PluginDirectory(id.clone()));
            menu = menu.item(send("打开插件目录".into(), open).icon(IconName::FolderOpen));
            if snapshot.store.managed.contains(id.as_ref()) {
                let id = id.clone();
                let panel = panel.clone();
                let uninstall = PopupMenuItem::new("卸载…")
                    .icon(menu_icon(gpui_kit_assets::IconName::Trash))
                    .danger()
                    .disabled(disabled)
                    .on_click(move |_, w, cx| {
                        let _ = panel.update(cx, |p, cx| {
                            // 两种菜单的收起时机不同。让确认框记住卡片，避免恢复到已销毁的菜单。
                            let focus = cx.focus_handle();
                            focus.focus(w, cx);
                            p.plugin_focus = Some((id.clone(), focus));
                            p.confirm_uninstall([id.to_string()].into(), w, cx);
                            cx.notify();
                        });
                    });
                menu = menu.separator().item(uninstall);
            }
            menu
        }
    }

    pub(super) fn installed_detail(
        &mut self,
        width: Pixels,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let c = self.colors;
        let snapshot = self.snapshot.clone();
        let back = icon_button("back-plugin", "\u{e72b}", "返回")
            .on_click(cx.listener(|p, _, w, cx| p.back(w, cx)));
        let Some(detail) = self.detail.as_mut() else {
            return column();
        };
        // 列表摘要没有完整设置和日志；切换插件时先等本次选择的详情快照。
        let Some(plugin) = snapshot
            .plugins
            .iter()
            .find(|p| p.id == detail.id)
            .filter(|p| snapshot.detail.as_ref() == Some(&p.id))
        else {
            return row().child(back).child(caption(c, "正在读取插件详情…"));
        };
        let session = snapshot
            .session
            .as_ref()
            .filter(|s| s.plugin == plugin.id && plugin.health.running());
        let error = session.and_then(|s| s.error.as_deref());
        let feedback = error.map(|e| info_bar(c, Severity::Error, e.to_owned()));
        let page = session.and_then(|s| s.page.as_ref());
        let body = column().gap(space::LG);
        if let Some(session) = session
            && page.is_some_and(|page| page.subview.is_some())
        {
            return body
                .children(feedback)
                .child(self.business(plugin, session, 0, width, w, cx));
        }

        let tabs = page.map_or(&[][..], |page| page.tabs.as_slice());
        let mut shortcuts = snapshot
            .environment
            .shortcuts
            .iter()
            .filter(|s| s.plugin.as_ref() == Some(&plugin.id))
            .peekable();
        let (items, selected) = plugin_tabs(tabs, &mut detail.tab, shortcuts.peek().is_some());
        let count = items.len();
        let host = !detail.tab.is_settings();
        let diagnostics = detail.tab == PluginTab::Diagnostics;
        let switch = keyed_selector(
            key(("plugin-tabs", &plugin.id)),
            items.into_iter(),
            selected,
            cx.processor(Self::set_plugin_tab),
        );
        let mut body = body
            .child(
                row()
                    .gap(space::MD)
                    .child(back)
                    .child(self.installed_identity(plugin, cx).flex_1()),
            )
            .children(self.health_bar(plugin, cx))
            .when_some(snapshot.store.error.clone(), |d, error| {
                d.child(info_bar(c, Severity::Error, error))
            })
            .child(
                div()
                    .w(layout::PLUGIN_TAB * count)
                    .max_w_full()
                    .child(switch),
            )
            .children(feedback);
        if host {
            // 宿主分段不绘制业务控件，也要接收当前会话的页面、拒绝和空闲回执。
            self.fields.begin(
                key(("host-tab", &plugin.id)),
                &snapshot,
                session,
                self.received,
            );
            return body.child(if diagnostics {
                self.channel_diagnostics(plugin, width, cx)
            } else {
                self.plugin_shortcuts(shortcuts, cx)
            });
        }
        if let Some(generation) = plugin.generation {
            for (source, &enabled) in &plugin.notification_sources {
                let (label, description) = if source == "*" {
                    (
                        "接收所有应用的系统通知".to_owned(),
                        "允许插件读取新通知的标题和内容。已由专属插件或指定订阅接收的通知会自动跳过。",
                    )
                } else {
                    (
                        format!("接收 {source} 的系统通知"),
                        "允许插件读取新通知的标题和内容。请在应用中开启 Windows 通知。",
                    )
                };
                let source = source.clone();
                let switch = toggle(
                    key(("notification", generation, &source)),
                    label.clone(),
                    enabled,
                    snapshot.config_error.is_some(),
                    cx.listener(move |p, &on, _, cx| {
                        p.send(
                            Command::NotificationSource(generation, source.clone(), on),
                            cx,
                        )
                    }),
                );
                body = body.child(group(c).child(setting(c, label, Some(description), switch)));
            }
        }
        if let Some(session) = session.filter(|_| !tabs.is_empty()) {
            return body.child(self.business(plugin, session, selected, width, w, cx));
        }
        // 首次挂载失败仍可改 Header 声明的设置；停用和隔离时不等待动态页。
        if plugin.health.running()
            && plugin.dynamic_preferences
            && page.is_none()
            && error.is_none()
        {
            body.child(caption(c, "正在加载插件设置…"))
        } else if plugin.schema.is_empty() {
            body.when(plugin.notification_sources.is_empty(), |d| {
                d.child(empty(c, "\u{e713}", "此插件没有可调整的设置"))
            })
        } else {
            body.child(self.settings(plugin, w, cx))
        }
    }

    fn installed_identity(&self, plugin: &Plugin, cx: &Context<Self>) -> Div {
        let c = self.colors;
        let image = plugin.image.as_deref().and_then(|i| self.images.get(i));
        let pending = self.pending_actions();
        let meta = [
            plugin.author.as_deref().unwrap_or_default(),
            &plugin.version,
            &plugin.id,
        ]
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
        let tip = format!("{}\n{meta}", plugin.name);
        let mut header = row()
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
                    .gap_0()
                    .child(title(plugin.name.clone()).truncate())
                    .child(caption(c, meta).truncate())
                    .id("installed-identity")
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx)),
            );
        let store = &self.snapshot.store;
        let managed = store.managed.contains(plugin.id.as_ref());
        if managed {
            let id = plugin.id.clone();
            // 总开关只影响执行，开关状态取自本插件的偏好。
            let update = toggle(
                key(("auto-update", &id)),
                format!("自动更新「{}」", plugin.name),
                !store.auto_update_excluded.contains(id.as_ref()),
                self.store_toggle_locked(),
                cx.listener(move |p, &on, _, cx| {
                    p.send(
                        Command::Store(Action::PluginAutoUpdate(id.to_string(), on)),
                        cx,
                    );
                }),
            );
            let label = column()
                .gap_0()
                .child("自动更新")
                .when(!store.auto_update, |d| {
                    d.child(caption(c, "总开关已关，暂不生效"))
                });
            header = header.child(row().flex_none().child(label).child(update));
        }
        if !matches!(plugin.health, PluginHealth::SafeMode { .. }) {
            let id = plugin.id.clone();
            header = header.child(row().flex_none().child("启用").child(toggle(
                key(("enable", &id)),
                format!("启用「{}」", plugin.name),
                plugin.policy.enabled,
                self.snapshot.config_error.is_some() || pending,
                cx.listener(move |p, &enabled, w, cx| {
                    if p.commit_fields(w, cx) {
                        if enabled {
                            p.send(Command::Enable(id.clone(), true), cx);
                        } else {
                            p.leave_when_ready(Leave::Disable, w, cx);
                        }
                    }
                }),
            )));
        }
        if managed {
            let installing = store.installing.contains_key(plugin.id.as_ref());
            let uninstall = cx.listener(move |p, _, w, cx| {
                if p.commit_fields(w, cx) {
                    p.leave_when_ready(Leave::Uninstall, w, cx);
                }
            });
            header = header.child(
                button("uninstall-plugin", "卸载")
                    .danger()
                    .outline()
                    .disabled(self.store_busy() || pending || installing)
                    .on_click(uninstall),
            );
        }
        header
    }

    pub fn change_installation(&mut self, change: Leave, w: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail else { return };
        let id = &detail.id;
        if !self.snapshot.plugins.iter().any(|p| p.id == *id) {
            return;
        }
        if matches!(change, Leave::Disable) {
            self.send(Command::Enable(id.clone(), false), cx);
        } else if self.snapshot.store.managed.contains(id.as_ref()) {
            self.confirm_uninstall([id.to_string()].into(), w, cx);
        }
    }

    pub(super) fn confirm_uninstall(
        &self,
        ids: BTreeSet<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let single = ids.first().filter(|_| ids.len() == 1).cloned();
        let (title, target) = if let Some(id) = &single {
            let Some(p) = self.snapshot.plugins.iter().find(|p| &*p.id == id) else {
                return;
            };
            (format!("卸载「{}」？", p.name), format!("插件 {id}"))
        } else {
            (
                format!("卸载所选的 {} 个插件？", ids.len()),
                "所选插件".into(),
            )
        };
        let panel = cx.weak_entity();
        confirm_with_option(
            title,
            format!(
                "将停止并移除{target}。设置、渠道策略、停放位置和本机凭据会保留。重装同一签名的插件后会沿用已选的系统通知来源。"
            ),
            "卸载",
            Some("同时清除插件数据（无法撤销）"),
            move |clear_storage, w, cx| {
                let _ = panel.update(cx, |p, cx| {
                    let action = match &single {
                        Some(id) => Action::Uninstall {
                            id: id.clone(),
                            clear_storage,
                        },
                        None => Action::UninstallSelected(ids.clone(), clear_storage),
                    };
                    if p.post(Command::Store(action), cx).is_some() {
                        p.cancel_uninstall(w, cx);
                    }
                });
            },
            w,
            cx,
        );
    }

    fn health_bar(&self, plugin: &Plugin, cx: &Context<Self>) -> Option<Div> {
        use PluginHealth::*;
        let c = self.colors;
        Some(match &plugin.health {
            Running => return None,
            Disabled => info_bar(
                c,
                Severity::Info,
                if plugin.policy.enabled {
                    "插件尚未运行，设置和渠道策略将在运行后生效。"
                } else {
                    "插件已在配置中停用，设置和渠道策略将在启用后生效。"
                },
            ),
            Warning {
                recent_errors,
                watchdog_hits,
                abandoned_generations,
            } => info_bar(
                c,
                Severity::Warning,
                format!(
                    "运行警告：近期错误 {recent_errors} 次，响应超时 {watchdog_hits} 次，已放弃 {abandoned_generations} 个代次。"
                ),
            ),
            Fatal { error } => info_bar(c, Severity::Error, format!("插件因错误停止运行：{error}"))
                .line_clamp(typography::ERROR_LINES),
            Unloaded { reason, .. } => {
                info_bar(c, Severity::Error, format!("插件未加载：{reason}"))
                    .line_clamp(typography::ERROR_LINES)
            }
            SafeMode { reason, .. } => {
                let id = plugin.id.clone();
                let name = plugin.name.clone();
                let retry = self.action(
                    "retry-plugin",
                    "解除隔离并重试",
                    Command::Retry(id.clone()),
                    cx,
                );
                let disable = button("disable-plugin", "永久停用")
                    .disabled(self.snapshot.config_error.is_some())
                    .on_click(cx.listener(move |p, _, w, cx| {
                        p.confirm(
                            format!("永久停用「{name}」？"),
                            "重启后仍将停用此插件。你可以随时手动启用。".into(),
                            "永久停用",
                            Command::Enable(id.clone(), false),
                            w,
                            cx,
                        );
                    }));
                info_bar(
                    c,
                    Severity::Warning,
                    format!("安全模式已隔离此插件：{reason}"),
                )
                .child(retry.primary())
                .child(disable)
            }
        })
    }

    fn channel_diagnostics(
        &mut self,
        plugin: &Plugin,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> Div {
        let target = self
            .channel_target
            .as_ref()
            .filter(|id| id.plugin == plugin.id);
        let entries: Vec<_> = plugin
            .channels(target)
            .filter(|ch| target.is_none_or(|id| &*id.channel == ch.name))
            .map(|ch| (plugin, ch))
            .collect();
        let filtered = target.is_some();
        let heading = row().child(heading("渠道").flex_1()).when(filtered, |d| {
            d.child(
                button("show-all-channels", "显示全部渠道").on_click(cx.listener(|p, _, w, cx| {
                    p.channel_target = None;
                    p.scroll.set_offset(Default::default());
                    p.focus.focus(w, cx);
                    cx.notify();
                })),
            )
        });
        let channels = column().child(heading).child(if entries.is_empty() {
            caption(self.colors, "没有符合条件的渠道")
        } else {
            self.channel_cards(width, entries, cx)
        });
        let diagnostics = self.plugin_diagnostics(plugin, cx);
        let body = column().gap(space::LG);
        // 离线渠道直达时优先目标卡；诊断直达时不能让长渠道列表挡住日志和重载。
        if filtered {
            body.child(channels).child(diagnostics)
        } else {
            body.child(diagnostics).child(channels)
        }
    }

    fn plugin_diagnostics(&self, plugin: &Plugin, cx: &Context<Self>) -> Div {
        let c = self.colors;
        let id = plugin.id.clone();
        let copy = button("copy-plugin-log", "复制日志")
            .tooltip("复制完整日志")
            .disabled(plugin.log.is_empty())
            .on_click(cx.listener(move |p, _, _, cx| {
                if p.snapshot.detail.as_ref() == Some(&id)
                    && let Some(source) = p.snapshot.plugins.iter().find(|s| s.id == id)
                    && !source.log.is_empty()
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(source.log.clone()));
                    p.completed("已复制日志".into(), cx);
                }
            }));
        let mut actions = row()
            .flex_wrap()
            .child(heading("诊断").flex_1())
            .child(copy);
        let source = &plugin.source;
        if !self.snapshot.store.managed.contains(plugin.id.as_ref())
            && self
                .snapshot
                .dev_root
                .as_ref()
                .is_some_and(|root| source.starts_with(root))
            && source
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lua"))
        {
            actions = actions
                .child(self.action(
                    "open-source",
                    "打开源码",
                    Command::Open(Open::Source(source.clone())),
                    cx,
                ))
                .child(self.action("open-logs", "日志目录", Command::Open(Open::Logs), cx));
        }
        if !matches!(plugin.health, PluginHealth::SafeMode { .. }) {
            actions = actions.child(
                self.action(
                    "reload-plugin",
                    "重载插件",
                    Command::Reload(plugin.id.clone()),
                    cx,
                )
                .disabled(!reloadable(plugin) || self.pending_actions()),
            );
        }
        // 快照日志按时间倒序；只排版最近几行，复制时再取全文。
        let logs = if plugin.log.is_empty() {
            caption(c, "暂无日志")
        } else {
            column()
                .gap_0()
                .children(plugin.log.lines().take(4).map(|line| {
                    caption(c, line.to_owned())
                        .font_family(typography::FONTS.mono)
                        .truncate()
                }))
        };
        card(c).child(actions).child(logs)
    }
}

#[test]
fn detail_selection_survives_loading_and_reordering() {
    let selected_tab =
        |tabs: &[Subpage], saved: &mut PluginTab, shortcuts| plugin_tabs(tabs, saved, shortcuts).1;
    let tab = |id: &str| Subpage {
        id: id.into(),
        title: "同名".into(),
        actions: vec![],
        children: vec![],
    };
    let mut saved = PluginTab::Shortcuts;
    assert_eq!(selected_tab(&[], &mut saved, true), 1);
    let mut tabs = [tab("a"), tab("b")];
    assert_eq!(selected_tab(&tabs, &mut saved, true), 2);
    assert_eq!(selected_tab(&tabs, &mut saved, false), 2);
    assert_eq!(saved, PluginTab::Diagnostics);
    assert_eq!(selected_tab(&tabs, &mut saved, true), 3);
    assert_eq!(selected_tab(&[], &mut saved, false), 1);
    saved = PluginTab::Settings(None);
    assert_eq!(selected_tab(&tabs, &mut saved, false), 0);
    assert_eq!(selected_tab(&[], &mut saved, true), 0);
    tabs.swap(0, 1);
    assert_eq!(selected_tab(&tabs, &mut saved, true), 1);
    assert_eq!(selected_tab(&tabs[..1], &mut saved, false), 0);
    assert_eq!(saved, PluginTab::Settings(Some("b".into())));
}
