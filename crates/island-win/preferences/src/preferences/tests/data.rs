use super::{Command, Snapshot};
use island_core::{
    activity::{
        ActivityId, ActivityViews, ChannelPolicy, DetachedGroup, ExpandedViews, Placement,
        Presentation,
    },
    arbiter::PluginPolicy,
    prefs::{
        ActionId, ChannelMeta, Number, NumericConstraints, PluginHealth, PluginIcon, PrefsInput,
        PrefsNode, PrefsPage, PrefsTextStyle, PrefsTone, PreviewResponse, SettingSpec, SettingType,
        SettingValue, SettingsSchema, Subpage, Subview, SummaryMetric,
        store::{Action, HistoryEntry, Item, Screenshot, Source, Status, StoreImage},
        window::{
            Activity, AppUpdate, ChannelEdit, Installer, MonitorInfo, Plugin, Session, Shortcut,
            ThemeChoice, ThemeStatus, UpdateStage,
        },
    },
    stage::WindowMode,
    view::{TextStyle, View},
};
use std::sync::Arc;

fn sample() -> PreviewResponse {
    PreviewResponse {
        views: ActivityViews {
            compact_leading: Some(View::text("专注", TextStyle::Title)),
            compact_trailing: Some(View::text("18:26", TextStyle::Metric)),
            minimal: Some(View::ring(0.64, None)),
            expanded: ExpandedViews {
                center: Some(View::text("18:26", TextStyle::Metric)),
                bottom: Some(View::text("专注中", TextStyle::Title)),
                ..Default::default()
            },
            ..Default::default()
        },
        accent: None,
    }
}

fn form_grid(values: &[u8], disabled: bool) -> PrefsNode {
    use island_core::prefs::{NumberBounds, PrefsGap};

    let children = values
        .iter()
        .map(|&value| PrefsNode::With {
            style: Default::default(),
            id: Some(value.to_string()),
            disabled: false,
            node: Box::new(PrefsNode::Input {
                label: Some("数量".into()),
                field: PrefsInput::Number {
                    value: value.into(),
                    bounds: NumberBounds {
                        min: None,
                        max: None,
                        step: None,
                        unit: None,
                    },
                },
                on_change: ActionId::Named("edit".into()),
            }),
        })
        .collect();
    let mut node = PrefsNode::Grid {
        columns: 2,
        gap: PrefsGap::Md,
        children,
    };
    // 在允许的最深布局上验证真实窗口栈；内层卡片不应反复扣减列宽。
    for _ in 0..14 {
        node = PrefsNode::Card {
            title: None,
            gap: PrefsGap::Sm,
            children: vec![node],
        };
    }
    PrefsNode::With {
        style: Default::default(),
        id: Some("group".into()),
        disabled,
        node: Box::new(node),
    }
}

pub fn apply(s: &mut Snapshot, command: &Command) {
    if matches!(command, Command::Store(a) if !a.quiet()) {
        Arc::make_mut(&mut s.store).error = None;
    }
    match command {
        Command::Inspect(id) => {
            if s.detail.as_ref() != Some(id) {
                s.detail = Some(id.clone());
                s.session = None;
                s.actions_pending = false;
            }
        }
        Command::Select(id) => {
            if s.detail == *id && s.session.is_some() {
                return;
            }
            s.actions_pending = false;
            s.detail.clone_from(id);
            s.session = id
                .as_ref()
                .filter(|id| id.as_ref() == "clock")
                .map(|id| Session {
                    id: 1,
                    plugin: id.clone(),
                    error: None,
                    page: Some(Arc::new(PrefsPage {
                        tabs: vec![Subpage {
                            id: "focus".into(),
                            title: "专注计划".into(),
                            actions: vec![],
                            children: vec![
                                PrefsNode::SummaryStrip(vec![SummaryMetric {
                                    style: Default::default(),
                                    label: "今日专注".into(),
                                    value: "75 分钟".into(),
                                    sub: Some("已完成 3 轮".into()),
                                    tone: PrefsTone::Positive,
                                    icon: None,
                                }]),
                                PrefsNode::IslandPreview(Arc::new(sample())),
                                PrefsNode::Input {
                                    label: Some("计划名称".into()),
                                    field: PrefsInput::Text {
                                        value: "专注".into(),
                                        placeholder: None,
                                        validation_error: None,
                                    },
                                    on_change: ActionId::Named("name".into()),
                                },
                                PrefsNode::ManagedSettingsSection {
                                    keys: None,
                                    title: Some("计时".into()),
                                },
                            ],
                        }],
                        subview: None,
                    })),
                });
        }
        // 会话序号可单独变化，原页面和忙碌标记仍保留。
        Command::Action { event, .. } if event.id == ActionId::Named("replace-session".into()) => {
            s.session.as_mut().unwrap().id += 1;
        }
        Command::Action { event, .. } => {
            let session = s.session.as_mut().unwrap();
            let page = Arc::make_mut(session.page.as_mut().unwrap());
            match &event.id {
                ActionId::Named(id) if id == "new" || id == "broken" => {
                    let cancel = if id == "broken" {
                        "cancel-broken"
                    } else {
                        "cancel"
                    };
                    page.subview = Some(Subview {
                        draft_id: 1,
                        title: "添加账号".into(),
                        on_close: ActionId::Named(cancel.into()),
                        children: vec![PrefsNode::SecretInput {
                            label: "密钥".into(),
                            has_value: false,
                            masked_hint: None,
                            placeholder: None,
                            on_change: ActionId::SecretNamed("change".into()),
                            on_clear: ActionId::ClearNamed("clear".into()),
                        }],
                        footer_actions: vec![],
                    })
                }
                ActionId::Named(id) if id == "cancel" => page.subview = None,
                ActionId::Named(id) if id == "cancel-broken" => {
                    session.error = Some("取消失败".into());
                }
                ActionId::Named(id) if id == "redraw" => session.error = None,
                ActionId::Named(id) if id == "markdown" => {
                    page.tabs[0].children.truncate(3);
                    page.tabs[0].children[1] = PrefsNode::Card {
                        title: None,
                        gap: island_core::prefs::PrefsGap::Md,
                        children: vec![
                            PrefsNode::With {
                                id: None, disabled: false,
                                style: PrefsTextStyle {
                                    font: Some("Microsoft YaHei UI".into()),
                                    font_size: Some(16.),
                                    selectable: None,
                                },
                                node: Box::new(PrefsNode::Markdown("### 开始专注\n\n每轮专注 **25 分钟**，结束后休息 *5 分钟*。\n\n- 按 `Ctrl + Alt + F` 开始计时\n- 点击计时器可以暂停或继续".into())),
                            },
                            PrefsNode::Markdown("> 修改计划名称后，新名称会在下一轮生效。".into()),
                        ],
                    };
                    page.tabs[0].children.push(PrefsNode::Input {
                        label: Some("提示音".into()),
                        field: PrefsInput::FilePicker {
                            value: r"C:\Users\Island\Music\Focus\Sounds\专注计划\轻柔钢琴\结束提示音.wav".into(),
                            placeholder: None,
                            directory: false,
                        },
                        on_change: ActionId::Named("sound".into()),
                    });
                }
                ActionId::Named(id) if id == "code" => {
                    page.tabs[0].children = vec![PrefsNode::With {
                        id: None, disabled: false,
                        style: PrefsTextStyle {selectable: Some(false), ..Default::default()},
                        node: Box::new(PrefsNode::Card {
                            title: Some("专注计划配置".into()),
                            gap: island_core::prefs::PrefsGap::Md,
                            children: vec![
                                PrefsNode::With {
                                    id: None, disabled: false,
                                    style: PrefsTextStyle {font: Some("monospace".into()), font_size: Some(16.), selectable: Some(true)},
                                    node: Box::new(PrefsNode::Table {
                                        columns: vec!["Key".into(), "Value".into()],
                                        rows: vec![vec!["focus_minutes".into(), "25".into()], vec!["break_minutes".into(), "05".into()]],
                                    }),
                                },
                                PrefsNode::Markdown("示例：修改 `focus_minutes` 后保存。\n\n```lua\nlocal plan = {\n    focus_minutes = 25,\n    break_minutes = 5,\n}\n```".into()),
                            ],
                        }),
                    }];
                }
                ActionId::Named(id) if id == "filter" => {
                    use island_core::prefs::{ActionStyle, PrefsAxis, PrefsGap, SymbolId};
                    let input = PrefsNode::Input {
                        label: Some("名称或代码".into()),
                        field: PrefsInput::Text {
                            value: String::new(),
                            placeholder: Some("输入中文名、英文名或代码".into()),
                            validation_error: None,
                        },
                        on_change: ActionId::Named("name".into()),
                    };
                    let search = PrefsNode::Action(island_core::prefs::Action {
                        id: None,
                        label: "搜索".into(),
                        icon: SymbolId::parse("Search"),
                        style: ActionStyle::Primary,
                        loading: false,
                        disabled: false,
                        on_click: ActionId::Named("search".into()),
                    });
                    page.tabs[0].children = vec![PrefsNode::Card {
                        title: Some("搜索添加自选".into()),
                        gap: PrefsGap::Md,
                        children: vec![PrefsNode::Stack {
                            axis: PrefsAxis::Horizontal,
                            gap: PrefsGap::Md,
                            children: vec![input, search],
                        }],
                    }];
                }
                ActionId::Named(id) if id == "grid" => {
                    page.tabs[0].children = vec![form_grid(&[1, 2], false)]
                }
                ActionId::Named(id) if id == "reorder" => {
                    page.tabs[0].children = vec![form_grid(&[2, 3, 1], false)]
                }
                ActionId::Named(id) if id == "disable" => {
                    page.tabs[0].children = vec![form_grid(&[1], true)]
                }
                ActionId::Named(id) if id == "choices" => {
                    use island_core::prefs::{SelectOption, SelectValue};
                    let input = PrefsNode::Input {
                        label: Some("提醒".into()),
                        field: PrefsInput::MultiSelect {
                            value: vec![],
                            options: ["A", "B"]
                                .into_iter()
                                .map(|s| SelectOption {
                                    value: SelectValue::String(s.into()),
                                    label: s.into(),
                                })
                                .collect(),
                            searchable: false,
                        },
                        on_change: ActionId::Named("pick".into()),
                    };
                    page.tabs = ["工作", "休息"]
                        .into_iter()
                        .map(|name| Subpage {
                            id: name.into(),
                            title: name.into(),
                            actions: vec![],
                            children: vec![input.clone()],
                        })
                        .collect();
                }
                ActionId::Named(id) if id == "stats" => page.tabs.push(Subpage {
                    id: "stats".into(),
                    title: "统计".into(),
                    ..page.tabs[0].clone()
                }),
                ActionId::Named(id) if id == "revoke-choices" => {
                    page.tabs[0].children.clear();
                    let input = page.tabs[1].children.pop().unwrap();
                    page.tabs[1].children.push(PrefsNode::With {
                        style: Default::default(),
                        id: None,
                        disabled: true,
                        node: Box::new(input),
                    });
                }
                ActionId::Named(id) if id == "notes" => {
                    page.subview = Some(Subview {
                        draft_id: 1,
                        title: "编辑".into(),
                        on_close: ActionId::Inline(1),
                        children: vec![PrefsNode::With {
                            style: Default::default(),
                            id: Some("notes".into()),
                            disabled: false,
                            node: Box::new(PrefsNode::Input {
                                label: Some("备注".into()),
                                field: PrefsInput::Textarea {
                                    value: String::new(),
                                    placeholder: None,
                                },
                                on_change: ActionId::Named("edit".into()),
                            }),
                        }],
                        footer_actions: vec![],
                    });
                }
                ActionId::Named(id) if id == "rename" => {
                    let draft = page.subview.as_mut().unwrap();
                    draft.title = "编辑（已修改）".into();
                    draft.on_close = ActionId::Inline(2);
                }
                ActionId::Named(id) if id == "switch-account" => {
                    let draft = page.subview.as_mut().unwrap();
                    draft.draft_id += 1;
                    draft.on_close = ActionId::Inline(3);
                }
                ActionId::Named(id) if matches!(id.as_str(), "pending" | "name" | "pick") => {
                    s.actions_pending = true;
                }
                ActionId::Named(id) if id == "done" => s.actions_pending = false,
                ActionId::Named(id) if id == "reject" => {
                    s.actions_pending = false;
                    session.error = Some("偏好页操作未完成，请重新确认后重试".into());
                }
                ActionId::Named(id) if id == "unpublish" => {
                    s.environment.shortcuts = s
                        .environment
                        .shortcuts
                        .iter()
                        .filter(|s| s.plugin.as_ref() != Some(&session.plugin))
                        .cloned()
                        .collect();
                }
                ActionId::Named(id) if id == "lock" => {
                    s.config_error = Some("配置文件第 2 行有语法错误".into());
                }
                ActionId::Named(id) if id == "delete" => s.undo = Some((7, "专注计划".into())),
                _ => {}
            }
        }
        Command::Undo(7) => s.undo = None,
        Command::Channel(id, edit) => {
            let p = Arc::make_mut(&mut s.plugins)
                .iter_mut()
                .find(|p| p.id == id.plugin)
                .unwrap();
            let policy = p.policy.overrides.entry(id.channel.clone()).or_default();
            match edit {
                ChannelEdit::Level(v) => policy.level = Some(*v),
                ChannelEdit::Enabled(v) => policy.enabled = Some(*v),
                ChannelEdit::Resident(v) => policy.resident = Some(*v),
                ChannelEdit::BreakFullscreen(v) => policy.break_fullscreen = Some(*v),
                ChannelEdit::Sound(v) => policy.sound = v.as_deref().map(Into::into),
                ChannelEdit::Reset => *policy = Default::default(),
            }
        }
        Command::Priorities(changes) => {
            for (id, priority) in changes {
                Arc::make_mut(&mut s.plugins)
                    .iter_mut()
                    .find(|p| p.id == *id)
                    .unwrap()
                    .policy
                    .priority = *priority;
            }
        }
        Command::Return(_) => s.placements = Arc::default(),
        Command::Setting { plugin, key, value } => {
            let p = Arc::make_mut(&mut s.plugins)
                .iter_mut()
                .find(|p| p.id == *plugin)
                .unwrap();
            p.settings.insert(
                key.clone(),
                value
                    .clone()
                    .unwrap_or_else(|| p.schema.get(key).unwrap().default.clone()),
            );
        }
        Command::Hotkey {
            target: (key, previous),
            next,
            replace,
        } => {
            if s.environment
                .shortcuts
                .iter()
                .any(|r| &r.key == key && &r.binding != previous)
            {
                s.error = Some("快捷键已变更，请重试".into());
                return;
            }
            s.error = None;
            for row in Arc::make_mut(&mut s.environment.shortcuts) {
                if &row.key == key {
                    row.binding = *next;
                    row.active = next.filter(|c| c.enabled).map(|c| c.binding);
                } else if replace.as_ref().is_some_and(|(id, _)| id == &row.key) {
                    row.active = None;
                    if row.binding.map(|c| c.binding) == next.map(|c| c.binding) {
                        row.binding = None;
                    }
                }
            }
        }
        Command::Autostart(value) => s.environment.autostart = *value,
        Command::Motion(value) => s.environment.reduced_motion = *value,
        Command::Monitor(value) => s.environment.monitor_policy = *value,
        Command::Theme(value) => {
            s.environment.theme = value.clone();
            for p in Arc::make_mut(&mut s.plugins) {
                if p.theme != ThemeStatus::Unavailable {
                    p.theme = match value {
                        ThemeChoice::Builtin => ThemeStatus::Candidate,
                        ThemeChoice::Plugin(id) if p.id != *id => ThemeStatus::Candidate,
                        _ => ThemeStatus::Active,
                    };
                }
            }
        }
        Command::DockPosition(value) => s.environment.dock_position = *value,
        Command::Scale(value) => s.environment.scale = *value,
        Command::MinimalThreshold(value) => s.environment.minimal_threshold = *value,
        Command::AutoHideDock(value) => s.environment.auto_hide_dock = *value,
        Command::KeepVisibleDuringActivity(value) => {
            s.environment.hide_policy.keep_visible_during_activity = *value
        }
        Command::AutoHideDelay(value) => s.environment.auto_hide_delay = *value,
        Command::WindowHide(WindowMode::Maximized, enabled) => {
            s.environment.hide_policy.maximized = *enabled
        }
        Command::WindowHide(WindowMode::Fullscreen, enabled) => {
            s.environment.hide_policy.fullscreen = *enabled
        }
        Command::ScreenshotHide(enabled) => s.environment.hide_policy.screenshot = *enabled,
        Command::AllowApp(mode, name, enabled) => {
            let apps = match mode {
                WindowMode::Fullscreen => &mut s.environment.hide_policy.fullscreen_allowlist,
                WindowMode::Maximized => &mut s.environment.hide_policy.maximized_allowlist,
            };
            let mut next = apps.to_vec();
            next.retain(|app| app != name);
            if *enabled {
                next.push(name.clone());
            }
            *apps = next.into();
        }
        Command::ExpandOnHover(value) => s.environment.expand_on_hover = *value,
        Command::PumpStats(value) => s.environment.pump_stats = *value,
        Command::SoundEnabled(value) => s.environment.alert_sound.enabled = *value,
        Command::SoundVolume(value) => s.environment.alert_sound.volume = *value,
        Command::DefaultSound(value) => s.environment.alert_sound.default = value.clone(),
        Command::RemoveSound(key) => {
            assert_eq!(&s.environment.alert_sound.default, key);
            s.environment.local_sounds = Arc::default();
            s.environment.alert_sound.default = island_core::prefs::AlertSound::default().default;
        }
        Command::Enable(id, enabled) => {
            let p = Arc::make_mut(&mut s.plugins)
                .iter_mut()
                .find(|p| p.id == *id)
                .unwrap();
            p.policy.enabled = *enabled;
            p.health = if *enabled {
                PluginHealth::Running
            } else {
                PluginHealth::Disabled
            };
        }
        Command::VisibleChannels(ids) => {
            s.previews = ids
                .iter()
                .cloned()
                .map(|id| (id, Ok(Arc::new(sample()))))
                .collect();
        }
        Command::Store(Action::Detail(id)) => {
            let store = Arc::make_mut(&mut s.store);
            store.imports.clear();
            store.detail = store.items.iter().find(|i| i.id == *id).cloned();
            // 列表只有首图，打开详情后再带上无法读取的第二张。
            if let Some(item) = &mut store.detail
                && item.id == "timer"
            {
                item.screenshots.push(Screenshot {
                    alt: "紧凑呈现".into(),
                    image: Arc::default(),
                });
            }
        }
        Command::Store(Action::History(ticket)) => {
            let item = Arc::make_mut(&mut s.store).detail.as_mut().unwrap();
            assert_eq!(&item.ticket, ticket);
            assert!(item.history.is_empty());
            item.history.push(HistoryEntry {
                version: "1.1.0".into(),
                published: None,
                notes: Ok(Some("支持暂停计时".into())),
            });
            item.more_history = false;
        }
        Command::Store(Action::Import(paths)) => {
            let store = Arc::make_mut(&mut s.store);
            store
                .install_results
                .retain(|ticket, _| !ticket.starts_with("local:"));
            let mut items = paths.iter().map(|path| {
                let source = path.file_name().unwrap().to_string_lossy().into_owned();
                let name = path.file_stem().unwrap().to_string_lossy();
                // 复用商店样例的版本和安装状态，本地票据与在线票据分开。
                match store.items.iter().find(|i| i.name == name) {
                    Some(item) => Item {
                        ticket: format!("local:{}", item.ticket),
                        source,
                        sources: vec![],
                        downloads: None,
                        published: None,
                        ..item.clone()
                    },
                    None => Item {
                        name: source.clone(),
                        source,
                        status: Status::Incompatible,
                        error: Some("无法验证插件包签名".into()),
                        ..Default::default()
                    },
                }
            });
            store.detail = if paths.len() == 1 { items.next() } else { None };
            store.imports = items.collect();
        }
        Command::Store(Action::AutoUpdate(on)) => Arc::make_mut(&mut s.store).auto_update = *on,
        Command::Store(Action::PluginAutoUpdate(id, enabled)) => {
            let excluded = &mut Arc::make_mut(&mut s.store).auto_update_excluded;
            if *enabled {
                excluded.remove(id);
            } else {
                excluded.insert(id.clone());
            }
        }
        Command::Store(Action::ShowScreenshots(on)) => {
            Arc::make_mut(&mut s.store).show_screenshots = *on;
        }
        Command::CheckUpdate => {
            s.environment.update = AppUpdate::Available(
                Installer {
                    version: "1.2.3".into(),
                    size: 14_000_000,
                    sha256: "ab".repeat(32),
                },
                "改善偏好窗口的键盘导航，修复插件更新时的显示问题。".into(),
                UpdateStage::Offered,
            )
        }
        Command::DownloadUpdate(_) | Command::CancelDownload(_) | Command::UpdateOnExit(..) => {
            let AppUpdate::Available(_, _, stage) = &mut s.environment.update else {
                panic!("未收到可用更新");
            };
            *stage = match command {
                Command::DownloadUpdate(_) => UpdateStage::Downloading {
                    id: 7,
                    received: 8_400_000,
                    bytes_per_second: 2_000_000,
                },
                Command::CancelDownload(_) => UpdateStage::Offered,
                Command::UpdateOnExit(_, true) => UpdateStage::OnExit,
                _ => UpdateStage::Ready,
            };
        }
        Command::InstallUpdate(_) => s.environment.update = AppUpdate::Installing,
        Command::Store(Action::CloseDetail) => {
            let store = Arc::make_mut(&mut s.store);
            store.detail = None;
            store.imports.clear();
        }
        Command::Store(Action::SaveSource { source, .. }) => {
            let store = Arc::make_mut(&mut s.store);
            if source.url == "https://offline.example.org" {
                store.error = Some("连接测试失败：插件源暂时离线".into());
            } else {
                store.sources.push(source.clone());
            }
        }
        Command::Store(Action::Discover(..))
            if s.plugins.is_empty() && s.store.items.is_empty() =>
        {
            let store = Arc::make_mut(&mut s.store);
            if store.search_errors.is_empty() {
                store
                    .search_errors
                    .push("搜索「主站」失败：无法连接插件源".into());
                return;
            }
            store.search_errors.clear();
            store.items = catalog().store.items.clone();
            for item in &mut store.items {
                item.installed = None;
                item.status = Status::Install;
            }
        }
        Command::Store(Action::Discover(query, ..)) if !query.is_empty() => {
            let store = Arc::make_mut(&mut s.store);
            store
                .items
                .retain(|i| i.name.contains(query) || i.tags.iter().any(|t| t.contains(query)));
            // 搜索快照与离开列表的下载失败同时送达。
            store.installing.retain(|id, ticket| {
                if store.items.iter().any(|i| i.id == *id) {
                    return true;
                }
                store
                    .install_results
                    .insert(ticket.clone(), Err(format!("{id}：下载失败")));
                false
            });
        }
        Command::Store(Action::More) => {
            let store = Arc::make_mut(&mut s.store);
            store.items = catalog().store.items.clone();
            store.more = false;
        }
        Command::Store(Action::InstallSelected(tickets) | Action::InstallLocal(tickets)) => {
            let store = Arc::make_mut(&mut s.store);
            let first = store.installing.is_empty() && store.install_results.is_empty();
            let mut finish = |item: &mut Item| {
                if item.error.is_none() {
                    item.installed = Some(item.version.clone());
                    item.status = Status::Installed;
                    store.managed.insert(item.id.clone());
                }
                store
                    .install_results
                    .insert(item.ticket.clone(), item.error.clone().map_or(Ok(()), Err));
            };
            // 本地整批回执，两项首次失败，重试成功。
            if matches!(command, Command::Store(Action::InstallLocal(_))) {
                for item in &mut store.imports {
                    if tickets.contains(&item.ticket) {
                        item.error = match (item.id.as_str(), &item.error) {
                            ("timer", None) => Some("写入安装记录失败，请重试".into()),
                            ("clock", None) => Some("无法读取插件包".into()),
                            _ => None,
                        };
                        finish(item);
                    }
                }
                return;
            }
            // 在线首批仅回执受理，下一次提交或搜索时再返回下载结果。
            if tickets
                .iter()
                .any(|t| !store.items.iter().any(|i| i.ticket == *t))
            {
                store.error = Some("部分插件已变化，请刷新后重试".into());
            }
            for item in &mut store.items {
                if !tickets.contains(&item.ticket) && store.installing.remove(&item.id).is_none() {
                    continue;
                }
                if first {
                    store
                        .installing
                        .insert(item.id.clone(), item.ticket.clone());
                    item.status = Status::Busy;
                    continue;
                }
                // 专注时钟首次下载失败，重试才能成功。
                if item.id == "clock" && item.error.is_none() {
                    item.status = Status::Install;
                    item.error = Some(format!("{}：下载失败，请稍后重试", item.name));
                } else {
                    item.error = None;
                }
                finish(item);
            }
            s.plugins = catalog()
                .plugins
                .iter()
                .filter_map(|p| {
                    let item = store.items.iter().find(|i| i.id == p.id.as_ref())?;
                    let version = item.installed.clone()?;
                    Some(Plugin {
                        version,
                        ..p.clone()
                    })
                })
                .collect();
        }
        Command::Store(Action::Install(ticket)) => {
            let store = Arc::make_mut(&mut s.store);
            if ticket == "clock:1.2.0"
                && let Some(item) = store
                    .updates
                    .iter_mut()
                    .find(|i| i.ticket == *ticket && i.error.is_none())
            {
                let error = format!("{}：下载失败，请稍后重试", item.name);
                store
                    .install_results
                    .insert(ticket.clone(), Err(error.clone()));
                item.error = Some(error);
                return;
            }
            for item in store
                .items
                .iter_mut()
                .chain(&mut store.detail)
                .filter(|i| i.ticket == *ticket)
            {
                item.installed = Some(item.version.clone());
                item.status = Status::Installed;
                store.managed.insert(item.id.clone());
            }
            store.install_results.insert(ticket.clone(), Ok(()));
            store.updates.retain(|i| i.ticket != *ticket);
            store.update_count = store.updates.len();
        }
        Command::Store(Action::Filter(url)) => Arc::make_mut(&mut s.store).filter.clone_from(url),
        Command::Store(Action::RefreshAll) => Arc::make_mut(&mut s.store).filter = None,
        Command::Store(Action::EnableSource(url, enabled)) => {
            Arc::make_mut(&mut s.store)
                .sources
                .iter_mut()
                .find(|s| s.url == *url)
                .unwrap()
                .enabled = *enabled;
        }
        Command::Store(Action::Uninstall { id, clear_storage }) => {
            let store = Arc::make_mut(&mut s.store);
            // 模拟插件和清理失败回执在同一快照到达。
            store.error =
                clear_storage.then(|| "插件已卸载，但未能清除插件数据：文件被占用".into());
            store.detail = None;
            store.managed.remove(id);
            s.plugins = s.plugins.iter().filter(|p| &*p.id != id).cloned().collect();
        }
        _ => {}
    }
}

pub fn catalog() -> Snapshot {
    let mut s = Snapshot::default();
    s.environment.autostart = true;
    s.environment.version = env!("CARGO_PKG_VERSION").into();
    s.environment.update = AppUpdate::Current;
    s.environment.luajit = "LuaJIT 2.1".into();
    s.environment.alert_sound.default = format!("local:{}:风铃", "a".repeat(64));
    s.environment.local_sounds =
        [(s.environment.alert_sound.default.clone(), "风铃".into())].into();
    let mut shortcuts = Shortcut::host();
    for (plugin, id, label, key) in [
        ("clock", "activity@test/live", "展开或收起专注时钟", None),
        (
            "music",
            "activity@test/live",
            "展开或收起正在播放",
            Some("Ctrl+Alt+M"),
        ),
        ("music", "play_pause@test", "播放 / 暂停", None),
        ("music", "next@test", "下一首", Some("Ctrl+Alt+Right")),
        ("timer", "activity@test/live", "展开或收起计时器", None),
        ("timer", "toggle@test", "开始 / 暂停", None),
    ] {
        let active = key.map(|s| s.parse().unwrap());
        shortcuts.push(Shortcut {
            key: format!("{plugin}.{id}").into(),
            plugin: Some(plugin.into()),
            label: label.into(),
            binding: active.map(|binding| island_core::HotkeyConfig {
                enabled: true,
                binding,
            }),
            active,
            description: None,
            removed: false,
            error: None,
        });
    }
    s.environment.shortcuts = shortcuts.into();
    s.environment.monitors = vec![
        MonitorInfo {
            id: 0x1111_1111,
            name: "DELL U2723QE".into(),
            primary: true,
        },
        MonitorInfo {
            id: 0x2222_2222,
            name: "LG HDR 4K".into(),
            primary: false,
        },
    ]
    .into();
    s.placements = vec![DetachedGroup {
        members: vec![ActivityId::new("music", "live")],
        placement: Placement::clamped(0.75, 0.25),
    }]
    .into();
    let store = Arc::make_mut(&mut s.store);
    store.sources = vec![Source {
        name: "主站".into(),
        url: "https://example.org/v3/index.json".into(),
        enabled: true,
    }];
    let plugins = [
        (
            "timer",
            "计时器",
            "Timer",
            "River Studio",
            "在停靠区查看倒计时，可随时暂停或追加时间。",
            4160,
            Status::Update,
        ),
        (
            "clock",
            "专注时钟",
            "Clock",
            "River Studio",
            "安排专注与休息，查看今日进度。",
            6240,
            Status::Update,
        ),
        (
            "music",
            "正在播放",
            "Music",
            "NodeLane",
            "查看曲目信息，暂停或切换歌曲。",
            3120,
            Status::Installed,
        ),
        (
            "task",
            "今日待办",
            "Check",
            "NodeLane",
            "记录任务并查看完成进度。",
            2496,
            Status::Installed,
        ),
        (
            "calendar",
            "日程",
            "Calendar",
            "North Lake",
            "显示接下来的日程和会议提醒。",
            1782,
            Status::Installed,
        ),
        (
            "notes",
            "随手记",
            "Edit",
            "Paper",
            "捕捉灵感，快速记录想法。",
            1560,
            Status::Install,
        ),
    ];
    let mut installed = Vec::new();
    for (i, (id, name, symbol, author, description, count, status)) in
        plugins.into_iter().enumerate()
    {
        let item = Item {
            id: id.into(),
            name: name.into(),
            author: Some(author.into()),
            description: Some(description.into()),
            tags: match id {
                "timer" => ["计时", "效率", "主题色", "提醒", "专注"]
                    .map(String::from)
                    .into(),
                "clock" => vec!["主题".into(), "系统".into()],
                _ => vec![],
            },
            icon: Some(symbol.into()),
            version: "1.2.0".into(),
            installed: match status {
                Status::Update => Some("0.1.0".into()),
                Status::Installed => Some("1.2.0".into()),
                _ => None,
            },
            source: "主站".into(),
            sources: store.sources.clone(),
            ticket: format!("{id}:1.2.0"),
            status,
            downloads: Some(count),
            published: Some(
                (jiff::Timestamp::now()
                    - jiff::SignedDuration::from_hours([0, 3, 23, 48, 72, 240][i]))
                .to_string(),
            ),
            size: 254_112 * (i as u64 + 1),
            license: Some("MIT".into()),
            repository: Some("https://example.org/".into()),
            ..Default::default()
        };
        if status == Status::Update {
            store.updates.push(item.clone());
            store.update_count += 1;
        }
        store.items.push(item);
        if status == Status::Install {
            continue;
        }
        store.managed.insert(id.into());
        let schema = SettingsSchema::new(vec![
            (
                "length".into(),
                SettingSpec {
                    label: "专注时长".into(),
                    default: SettingValue::Integer(25),
                    group: None,
                    description: None,
                    kind: SettingType::Slider(NumericConstraints {
                        min: Number::Integer(5),
                        max: Number::Integer(60),
                        step: Some(Number::Integer(5)),
                        unit: Some("分钟".into()),
                        lte: None,
                        gte: None,
                    }),
                },
            ),
            (
                "sound".into(),
                SettingSpec {
                    label: "结束时播放声音".into(),
                    default: SettingValue::Bool(true),
                    group: None,
                    description: None,
                    kind: SettingType::Toggle,
                },
            ),
        ])
        .unwrap();
        installed.push(Plugin {
            id: id.into(),
            origin: "test".into(),
            name: name.into(),
            version: store.items[i].installed.clone().unwrap(),
            author: Some(author.into()),
            description: Some(description.into()),
            source: Default::default(),
            directory_plugin: false,
            icon: PluginIcon::parse(symbol),
            image: None,
            policy: PluginPolicy {
                enabled: true,
                channels: [
                    ("live".into(), ChannelPolicy::DEFAULT_ACTIVITY),
                    ("end".into(), ChannelPolicy::DEFAULT_ALERT),
                ]
                .into(),
                channel_meta: [
                    (
                        "live".into(),
                        ChannelMeta {
                            label: Some("实时进度".into()),
                            ..Default::default()
                        },
                    ),
                    (
                        "end".into(),
                        ChannelMeta {
                            label: Some("结束提醒".into()),
                            ..Default::default()
                        },
                    ),
                ]
                .into(),
                ..Default::default()
            },
            settings: schema.defaults(),
            schema,
            secrets: Default::default(),
            notification_sources: if id == "timer" {
                [("*".into(), false), ("Example.Mail".into(), true)].into()
            } else {
                Default::default()
            },
            reported_priority: Some(90 - i as u8 * 10),
            activities: vec![Activity {
                id: "live".into(),
                channel: "live".into(),
                presentation: Some(Presentation::Compact),
                detached: id == "music",
            }],
            health: PluginHealth::Running,
            generation: Some(1),
            listens_to_settings: true,
            dynamic_preferences: id == "clock",
            preview: true,
            theme: if id == "clock" {
                ThemeStatus::Active
            } else {
                ThemeStatus::Unavailable
            },
            settings_revision: 0,
            log: "功能测试：示例日志".into(),
        });
    }
    installed.sort_by(|a, b| a.id.cmp(&b.id));
    s.plugins = installed.into();
    let timer = &mut store.items[0];
    timer.readme = Some("在停靠区查看剩余时间。展开后可以暂停、继续或追加时间。".into());
    timer.release_notes =
        Some("• 支持快速追加 5 分钟\n• 修复暂停后剩余时间显示不准确的问题".into());
    timer.more_history = true;
    let mut renderer = crate::native::PreviewRenderer::new().unwrap();
    for (i, mode, alt) in [
        (0, Presentation::Expanded, "展开查看剩余时间与计时进度"),
        (1, Presentation::Compact, "专注时钟的紧凑呈现"),
    ] {
        let mut pixels = renderer.pixels(&sample(), mode, None, 2., 172.).unwrap();
        crate::native::unpremultiply(&mut pixels.bgra);
        for pixel in pixels.bgra.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let mut png = Vec::new();
        image::ImageEncoder::write_image(
            image::codecs::png::PngEncoder::new(&mut png),
            &pixels.bgra,
            pixels.width,
            pixels.height,
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
        store.items[i].screenshots.push(Screenshot {
            alt: alt.into(),
            image: Arc::new(StoreImage {
                size: png.len() as u64,
                sha256: island_http::sha256(&png),
                local: Some(png.into_boxed_slice()),
                url: None,
            }),
        });
    }
    s
}
