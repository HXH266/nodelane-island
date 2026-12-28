use super::{Command, panel::Panel, ui::*};
use gpui::{prelude::*, *};
use gpui_base::{Radio, RadioGroup};
use gpui_component::{
    Disableable, Icon, IconName, Sizable,
    button::{Button, ButtonVariants},
    progress::Progress,
    tooltip::Tooltip,
};
use island_core::{
    AutoHideDelay, DockPosition, IslandScale, MinimalThreshold, MonitorPolicy, ReducedMotionPolicy,
    prefs::{
        PluginHealth,
        window::{AppUpdate, Open, Snapshot, ThemeChoice, ThemeStatus, UpdateStage},
    },
    stage::WindowMode,
};
use std::sync::{Arc, LazyLock};

mod home_icon {
    macro_rules! outline {
        ($path:literal) => {
            concat!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d=""#, $path, r#""/></svg>"#).as_bytes()
        };
    }
    pub const MONITOR: &[u8] =
        outline!("M5 4h14q3 0 3 3v8q0 2-3 2H5q-3 0-3-2V7q0-3 3-3ZM12 17v4m-4 0h8");
    pub const SCALE: &[u8] = outline!("M4 20 20 4M14 4h6v6M4 14v6h6");
    pub const COMPACT: &[u8] = outline!("M2 12h7m-4-4 4 4-4 4m17-4h-7m4-4-4 4 4 4");
    pub const HOVER: &[u8] = outline!("M8 8l13 6-6 1-2 6ZM3 3l2 2m4-3v2M2 9h2m9-4 2-2");
    pub const THEME: &[u8] = outline!(
        "M12 3a9 9 0 1 0 0 18h1a2 2 0 0 0 0-4c-2 0-2-3 0-3h4q4 0 4-4c0-4-4-7-9-7ZM7 12h.1M10 8h.1M15 8h.1"
    );
    pub const MOTION: &[u8] = outline!("M8 6h13M4 12h14M2 18h12");
    pub const HIDE: &[u8] = outline!("M6 17a5 5 0 0 1 1-10h10a5 5 0 0 1 1 10M9 17h1m4 0h1");
    pub const ACTIVITY: &[u8] = outline!("M2 12h5l3-8 4 16 3-8h5");
    pub const FULL: &[u8] = outline!("M3 9V4h5m8 0h5v5m0 6v5h-5m-8 0H3v-5");
    pub const MAX: &[u8] = outline!(
        "M8 9V5q0-2 2-2h10q2 0 2 2v8q0 2-2 2h-4M4 9h10q2 0 2 2v8q0 2-2 2H4q-2 0-2-2v-8q0-2 2-2Z"
    );
    pub const CAPTURE: &[u8] =
        outline!("M2 22 22 2M3 17q-1 0-1-2V8q0-2 2-2h10M8 18h6q2 0 2-2v-5l6-4v10l-6-4");
    pub const POWER: &[u8] = outline!("M12 2v10M6.5 5.5a9 9 0 1 0 11 0");
}

fn home_setting(
    c: Colors,
    image: &'static [u8],
    label: &'static str,
    description: Option<&str>,
    control: impl IntoElement,
) -> Div {
    let size = typography::BODY_LINE;
    let title = row()
        .gap(space::MD)
        .child(
            svg()
                .data(image)
                .size(size)
                .flex_shrink_0()
                .text_color(c.accent),
        )
        .child(div().min_w_0().child(label));
    setting_row(
        title,
        description.map(|d| caption(c, d.to_owned()).pl(size + space::MD)),
        control,
    )
}

pub(super) const AUTO_HIDE_HINT: &str =
    "适用于停靠区和贴边胶囊。在黑条上停稳 0.2 秒即可恢复。提醒时不隐藏。";

// 选中项和写回共用同一张表，不依赖策略枚举的声明顺序。
fn selected_index<T: Eq, L>(options: &[(T, L)], value: T) -> usize {
    options
        .iter()
        .position(|(item, _)| *item == value)
        .expect("选项须包含当前策略")
}

pub(super) fn monitor_options(
    env: &island_core::prefs::window::Environment,
) -> Vec<(MonitorPolicy, SharedString)> {
    let mut options = vec![
        (MonitorPolicy::Cursor, "跟随光标".into()),
        (MonitorPolicy::Foreground, "跟随前台窗口".into()),
        (MonitorPolicy::Primary, "主显示器".into()),
    ];
    for (i, info) in env.monitors.iter().enumerate() {
        let choice = MonitorPolicy::Monitor(info.id);
        if options.iter().all(|(existing, _)| *existing != choice) {
            options.push((choice, info.label(i + 1).into()));
        }
    }
    if let policy @ MonitorPolicy::Monitor(_) = env.monitor_policy
        && options.iter().all(|(existing, _)| *existing != policy)
    {
        options.push((policy, "已断开的显示器".into()));
    }
    options
}

fn theme_options(snapshot: &Snapshot) -> Vec<(ThemeChoice, SharedString)> {
    let mut options = vec![
        (ThemeChoice::Auto, "自动（最后成功提交）".into()),
        (ThemeChoice::Builtin, "内置主题".into()),
    ];
    for p in snapshot
        .plugins
        .iter()
        .filter(|p| p.theme != ThemeStatus::Unavailable)
    {
        options.push((
            ThemeChoice::Plugin(p.id.clone()),
            format!("{} · {}", p.name, p.id).into(),
        ));
    }
    // 停用或卸载后仍要显示保存的选择，避免把临时回退误认为用户改选了内置。
    let choice = &snapshot.environment.theme;
    if let ThemeChoice::Plugin(id) = choice
        && options.iter().all(|(option, _)| option != choice)
    {
        options.push((choice.clone(), format!("{id}（暂不可用）").into()));
    }
    options
}

fn policy<T: Clone + Eq + 'static, S: Into<SharedString>>(
    label: &'static str,
    value: T,
    options: impl IntoIterator<Item = (T, S)>,
    command: fn(T) -> Command,
    locked: bool,
    cx: &Context<Panel>,
) -> Div {
    let (values, names): (Vec<T>, Vec<SharedString>) = options
        .into_iter()
        .map(|(v, name)| (v, name.into()))
        .unzip();
    let selected = values
        .iter()
        .position(|item| *item == value)
        .expect("选项须包含当前策略");
    combo(
        key(label),
        label,
        names,
        selected,
        locked,
        cx.processor(move |p, i: usize, _, cx| p.send(command(values[i].clone()), cx)),
    )
}

fn dock_position(
    c: Colors,
    position: DockPosition,
    locked: bool,
    w: &mut Window,
    cx: &mut Context<Panel>,
) -> Div {
    use DockPosition::*;
    let options = [
        (TopLeft, "上左"),
        (TopCenter, "顶部居中"),
        (TopRight, "上右"),
        (LeftCenter, "左侧居中"),
        (RightCenter, "右侧居中"),
        (BottomLeft, "下左"),
        (BottomCenter, "底部居中"),
        (BottomRight, "下右"),
    ];
    let focus = w
        .use_keyed_state("dock-focus", cx, |_, cx| options.map(|_| cx.focus_handle()))
        .read(cx)
        .clone();
    let (label, marker, taskbar) = match position {
        TaskbarLeft => ("任务栏左侧".to_owned(), None, Some(false)),
        TaskbarRight => ("任务栏右侧".to_owned(), None, Some(true)),
        Custom { edge, offset } => {
            use island_core::DockEdge::*;
            let side = match edge {
                Top => "顶部",
                Bottom => "底部",
                Left => "左侧",
                Right => "右侧",
            };
            (
                format!("{side} · {}%", (offset + 50) / 100),
                Some(f32::from(offset) / 10000.),
                None,
            )
        }
        _ => (
            options[selected_index(&options, position)].1.to_owned(),
            None,
            None,
        ),
    };
    let pill = |side: bool, selected: bool| {
        let ink = if selected { c.accent } else { c.secondary };
        let size = control::DOCK_PILL;
        div()
            .w(if side { size.height } else { size.width })
            .h(if side { size.width } else { size.height })
            .rounded_full()
            .border(stroke::LINE)
            .border_color(ink)
            .when(selected, |d| d.bg(ink))
    };
    let mut pills: Vec<_> = options
        .into_iter()
        .enumerate()
        .map(|(i, (value, label))| {
            let selected = value == position;
            let side = value.edge().vertical();
            let choose = cx
                .listener(move |p, _: &ClickEvent, _, cx| p.send(Command::DockPosition(value), cx));
            Radio::new(i)
                .track_focus(&focus[i])
                .set_position(i + 1, options.len())
                .accessibility_label(label)
                .checked(selected)
                .disabled(locked)
                .flex()
                .items_center()
                .justify_center()
                .h(if side { control::HEIGHT } else { px(24.) })
                .rounded(radius::ITEM)
                .border(stroke::LINE)
                .border_color(transparent_black())
                .focus_visible(|s| s.border_color(c.accent))
                .when(!locked, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.bg(tint(c.accent)))
                        .active(|s| s.bg(c.pressed))
                        .tooltip(move |w, cx| Tooltip::new(label).build(w, cx))
                })
                .child(pill(side, selected))
                .on_change(move |_, e, w, cx| choose(e, w, cx))
                .into_any_element()
        })
        .collect();
    // 中央留空，不占单选组序号。自定义位置单独标记，八个预设都能直接选回。
    pills.insert(4, div().into_any_element());
    let screen = RadioGroup::new("dock-position")
        .aria_label(format!("停靠区位置，{label}"))
        .grid()
        .grid_cols(3)
        .w_full()
        .p(space::XXS)
        .children(pills);
    // 单选组默认按一维顺序切换；方向键在示意图中按行列移动，边缘不跨行。
    let screen = screen.capture_key_down(cx.listener(move |p, e: &KeyDownEvent, w, cx| {
        if locked || e.keystroke.modifiers.modified() {
            return;
        }
        let Some(i) = focus.iter().position(|f| f.is_focused(w)) else {
            return;
        };
        let next = match e.keystroke.key.as_str() {
            "up" => [0, 1, 2, 0, 2, 3, 1, 4][i],
            "down" => [3, 6, 4, 5, 7, 5, 6, 7][i],
            "left" => [0, 0, 1, 3, 3, 5, 5, 6][i],
            "right" => [1, 2, 2, 4, 4, 6, 7, 7][i],
            _ => return,
        };
        w.prevent_default();
        cx.stop_propagation();
        if next != i {
            w.focus(&focus[next], cx);
            p.send(Command::DockPosition(options[next].0), cx);
        }
    }));
    let stand = |width, height| div().w(width).h(height).rounded_full().bg(c.secondary);
    // 屏幕底部的任务栏条：停靠任务栏时标记落在条内，否则用中性圆点示意。
    let mark = |size: Pixels| {
        div()
            .size(size)
            .rounded_full()
            .bg(c.secondary.opacity(0.45))
    };
    let tray = row()
        .gap(space::XXS)
        .child(mark(px(3.)))
        .child(mark(px(3.)));
    let taskbar = div()
        .relative()
        .w_full()
        .h(control::DOCK_TASKBAR)
        .flex()
        .items_center()
        .justify_between()
        .px(space::XS)
        .border_t(stroke::LINE)
        .border_color(c.line)
        .bg(c.section)
        .when(taskbar.is_none(), |bar| bar.child(mark(px(5.))).child(tray))
        .when_some(taskbar, |bar, right| {
            let marker = pill(false, true)
                .absolute()
                .top((control::DOCK_TASKBAR - control::DOCK_PILL.height) / 2.);
            if right {
                bar.child(marker.right(space::XS))
            } else {
                bar.child(marker.left(space::XS))
            }
        });
    let frame = div()
        .relative()
        .w(control::DOCK_SCREEN)
        .rounded(radius::CARD)
        .bg(c.stage)
        .border(stroke::LINE)
        .border_color(c.secondary)
        .overflow_hidden()
        .child(screen)
        .child(taskbar)
        .when_some(marker, |frame, t| {
            use island_core::DockEdge::*;
            let edge = position.edge();
            let along = |span: Pixels| {
                (span * t - control::DOCK_PILL.width / 2.)
                    .clamp(space::XXS, span - control::DOCK_PILL.width - space::XXS)
            };
            let marker = pill(edge.vertical(), true).absolute();
            let marker = if edge.vertical() {
                marker.top(along(px(80.) + space::XXS * 2.))
            } else {
                marker.left(along(control::DOCK_SCREEN))
            };
            frame.child(match edge {
                Top => marker.top(space::XS),
                Bottom => marker.bottom(control::DOCK_TASKBAR + space::XS),
                Left => marker.left(space::XS),
                Right => marker.right(space::XS),
            })
        });
    focus_target(column())
        .items_center()
        .gap(space::SM)
        .when(locked, |r| r.opacity(0.5))
        .child(
            column()
                .gap_0()
                .items_center()
                .child(frame)
                .child(stand(space::XS, space::XS))
                .child(stand(control::HEIGHT, stroke::STRONG)),
        )
        .child(label)
}

const QQ_GROUP: &str = "1137977195";
static QQ: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Png,
        include_bytes!("../../qq.png").to_vec(),
    ))
});

fn copy_qq(
    notify: impl Fn(&str, &mut Window, &mut App) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) {
    move |_, w, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(QQ_GROUP.into()));
        notify("已复制 QQ 群号", w, cx);
    }
}

pub(super) fn qq_button(
    compact: bool,
    notify: impl Fn(&str, &mut Window, &mut App) + 'static,
) -> Button {
    let hint = format!("复制 QQ 群号 {QQ_GROUP}");
    let content = row()
        .w_full()
        .map(typography::body)
        .when(compact, |d| d.justify_center())
        .child(
            img(QQ.clone())
                .size(typography::BODY_LINE)
                .rounded(radius::CONTROL)
                .flex_none(),
        )
        .when(!compact, |d| d.child(format!("QQ 群 {QQ_GROUP}")));
    Button::new("nav-qq")
        .accessibility_label(hint.clone())
        .tooltip(hint)
        .child(content)
        .on_click(copy_qq(notify))
}

fn project_links(c: Colors, notify: impl Fn(&str, &mut Window, &mut App) + 'static) -> Div {
    let card = |mark: AnyElement,
                background: Hsla,
                label: &'static str,
                address: &'static str,
                hint: String,
                action| {
        let badge = row()
            .size(tile::ICON_COMPACT)
            .rounded(radius::CARD)
            .bg(background)
            .justify_center()
            .child(mark);
        let top = row().w_full().justify_between().child(badge).child(
            Icon::new(action)
                .with_size(space::LG)
                .text_color(c.secondary),
        );
        let text = column()
            .gap(space::XS)
            .child(heading(label))
            .child(caption(c, address));
        tile_link(c, label, hint).child(top).child(text)
    };
    let link = |mark, ink, label, address, url: &'static str| {
        let mark = Icon::new(mark).with_size(space::XL).text_color(ink);
        group(c)
            .id(url)
            .tooltip(move |w, cx| Tooltip::new(url).build(w, cx))
            .child(
                card(
                    mark.into_any_element(),
                    tint(ink),
                    label,
                    address,
                    format!("{label}：{url}"),
                    IconName::ExternalLink,
                )
                .on_click(move |_, _, cx| cx.open_url(url)),
            )
    };
    let copy = card(
        img(QQ.clone()).size(space::XL).into_any_element(),
        white(),
        "QQ 交流群",
        QQ_GROUP,
        format!("复制 QQ 群号 {QQ_GROUP}"),
        IconName::Copy,
    )
    .on_click(copy_qq(notify));
    div()
        .grid()
        .grid_cols(3)
        .gap(space::MD)
        .w_full()
        .child(link(
            IconName::Github,
            c.text,
            "GitHub 开源仓库",
            "Wy2926/nodelane-island",
            "https://github.com/Wy2926/nodelane-island",
        ))
        .child(link(
            IconName::Globe,
            c.accent,
            "官方网站",
            "island.nodelane.net",
            "https://island.nodelane.net/",
        ))
        .child(
            group(c)
                .id("qq")
                .tooltip(|w, cx| Tooltip::new("复制群号").build(w, cx))
                .child(copy),
        )
}

pub(super) fn app_logo() -> Arc<Image> {
    static LOGO: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Ico,
            include_bytes!(concat!(env!("OUT_DIR"), "/island.ico")).to_vec(),
        ))
    });
    LOGO.clone()
}

impl Panel {
    fn app_update(&self, compact: bool, cx: &Context<Self>) -> Div {
        let c = self.colors;
        let env = &self.snapshot.environment;
        let action = |id, label, command: Command| {
            button(id, label)
                .disabled(self.update_pending())
                .on_click(cx.listener(move |panel, e: &ClickEvent, _, cx| {
                    // 快照可能在两次点击之间换掉原位按钮，连击不得取消下载或误重启。
                    if e.click_count() <= 1 {
                        panel.send(command.clone(), cx);
                    }
                }))
        };
        let mut actions = row().flex_wrap();
        if matches!(
            env.update,
            AppUpdate::Idle | AppUpdate::Unpublished | AppUpdate::Current | AppUpdate::Failed(_)
        ) {
            actions =
                actions.child(action("check-update", "检查更新", Command::CheckUpdate).primary());
        }
        let mut progress = None;
        let mut hint = None;
        let status = match &env.update {
            AppUpdate::Disabled => String::new(),
            AppUpdate::Idle => "尚未检查更新".into(),
            AppUpdate::Checking => "正在检查更新…".into(),
            AppUpdate::Unpublished => "尚未发布稳定版".into(),
            AppUpdate::Current => "已是最新版本".into(),
            AppUpdate::Failed(_) => "更新失败，请重新检查".into(),
            AppUpdate::Installing => "正在更新，请按 Windows 提示操作…".into(),
            AppUpdate::Available(installer, _, stage) => {
                let version = &installer.version;
                let total = byte_size(installer.size);
                match *stage {
                    UpdateStage::Offered => {
                        actions = actions.child(
                            action(
                                "download-update",
                                "下载更新",
                                Command::DownloadUpdate(installer.clone()),
                            )
                            .primary(),
                        );
                        hint = Some("下载期间可继续使用，完成后再选择安装时间。");
                        format!("可更新至 v{version} · {total}")
                    }
                    UpdateStage::Downloading {
                        id,
                        received,
                        bytes_per_second,
                    } => {
                        actions = actions.child(action(
                            "cancel-download",
                            "取消下载",
                            Command::CancelDownload(id),
                        ));
                        let percent = received * 100 / installer.size;
                        let size = format!("{percent}% · {} / {total}", byte_size(received));
                        let speed = format!("{}/s", byte_size(bytes_per_second));
                        let bar = Progress::new("download-progress")
                            .with_size(field::METER_HEIGHT)
                            .color(c.accent)
                            .accessibility_label(format!("更新下载进度 {size}，{speed}"))
                            .value(percent as f32);
                        progress = Some(
                            column().child(bar).child(
                                row()
                                    .justify_between()
                                    .child(caption(c, size))
                                    .child(caption(c, speed)),
                            ),
                        );
                        format!("正在下载 v{version}")
                    }
                    UpdateStage::Verifying => format!("正在验证 v{version} 安装包…"),
                    UpdateStage::Ready | UpdateStage::OnExit => {
                        let scheduled = *stage == UpdateStage::OnExit;
                        let label = if scheduled {
                            "取消安排"
                        } else {
                            "退出时更新"
                        };
                        actions = actions
                            .child(action(
                                "update-on-exit",
                                label,
                                Command::UpdateOnExit(installer.clone(), !scheduled),
                            ))
                            .child(
                                action(
                                    "install-update",
                                    "立即重启更新",
                                    Command::InstallUpdate(installer.clone()),
                                )
                                .primary(),
                            );
                        hint = Some(if scheduled {
                            "从托盘退出应用后将自动安装。关闭偏好窗口不会触发更新。"
                        } else {
                            "选择「退出时更新」后，从托盘退出即可安装，应用不会自动重启。"
                        });
                        if scheduled {
                            format!("已安排退出时更新至 v{version}")
                        } else {
                            format!("v{version} 已下载并验证")
                        }
                    }
                }
            }
        };
        let name = row().flex_wrap().child(title("NodeLane Island")).child(
            div()
                .font_weight(typography::EMPHASIS)
                .child(format!("v{}", env.version))
                .bg(c.pressed)
                .rounded_full()
                .px(space::INSET)
                .py(space::XXS),
        );
        let state = row()
            .text_color(c.secondary)
            .when(
                matches!(
                    env.update,
                    AppUpdate::Current
                        | AppUpdate::Available(_, _, UpdateStage::Ready | UpdateStage::OnExit)
                ),
                |r| {
                    r.child(
                        Icon::new(IconName::CircleCheck)
                            .with_size(space::LG)
                            .text_color(c.positive),
                    )
                },
            )
            .child(status);
        let brand = row()
            .gap(space::LG)
            .child(img(app_logo()).flex_shrink_0().size(if compact {
                tile::ICON_DETAIL
            } else {
                layout::ABOUT_LOGO
            }))
            .child(
                column()
                    .gap(space::XS)
                    .child(name)
                    .when(!matches!(env.update, AppUpdate::Disabled), |d| {
                        d.child(state)
                    }),
            );
        let mut header = group(c)
            .bg(linear_gradient(
                110.,
                linear_color_stop(c.elevated, 0.2),
                linear_color_stop(c.elevated.blend(tint(c.accent)), 1.),
            ))
            .p(if compact { space::LG } else { space::XL })
            .gap(space::LG)
            .child(
                row()
                    .flex_wrap()
                    .justify_between()
                    .gap(space::LG)
                    .py(if compact { space::XS } else { space::MD })
                    .child(brand)
                    .child(actions),
            )
            .children(progress);
        if let AppUpdate::Available(_, notes, _) = &env.update {
            header = header
                .when(!notes.trim().is_empty(), |el| {
                    el.child(setting_divider(c)).child(notes.trim().to_owned())
                })
                .when_some(hint, |el, text| el.child(caption(c, text)));
        }
        if let AppUpdate::Failed(error) = &env.update {
            header = header.child(info_bar(c, Severity::Warning, error.clone()));
        }
        header
    }

    fn window_hide(&self, mode: WindowMode, cx: &Context<Self>) -> Div {
        let c = self.colors;
        let policy = &self.snapshot.environment.hide_policy;
        let locked = self.snapshot.config_error.is_some();
        let (image, label, hint, enabled, apps) = match mode {
            WindowMode::Fullscreen => (
                home_icon::FULL,
                "全屏时隐藏",
                "白名单应用全屏时，岛照常显示。",
                policy.fullscreen,
                &policy.fullscreen_allowlist,
            ),
            WindowMode::Maximized => (
                home_icon::MAX,
                "最大化时隐藏",
                "非白名单应用最大化时，工作区内的停靠区缩成小黑条，悬停即可恢复。任务栏内照常显示。",
                policy.maximized,
                &policy.maximized_allowlist,
            ),
        };
        let add = button(key(("allow", mode)), "添加应用…")
            .accessibility_label(format!("{label}，添加白名单应用"))
            .tooltip("选择 .exe 文件，同名应用均生效")
            .disabled(locked || self.picking)
            .on_click(cx.listener(move |p, _, w, cx| p.pick(Pick::Application(mode), w, cx)));
        let switch = toggle(
            label,
            label,
            enabled,
            locked,
            cx.listener(move |p, &value, _, cx| p.send(Command::WindowHide(mode, value), cx)),
        );
        let controls = row().gap(space::LG).child(add).child(switch);
        column()
            .gap_0()
            .child(home_setting(c, image, label, Some(hint), controls))
            .when(!apps.is_empty(), |d| {
                let tags = apps.iter().map(|name| {
                    let name = name.clone();
                    let remove = icon_button(
                        key((mode, &name)),
                        "\u{e711}",
                        format!("从「{label}」白名单移除 {name}"),
                    )
                    .disabled(locked);
                    row()
                        .max_w_full()
                        .rounded(radius::CONTROL)
                        .bg(c.pressed)
                        .pl(space::INSET)
                        .child(div().min_w_0().truncate().child(name.clone()))
                        .child(remove.on_click(cx.listener(move |p, _, _, cx| {
                            p.send(Command::AllowApp(mode, name.clone(), false), cx)
                        })))
                });
                d.child(
                    row()
                        .flex_wrap()
                        .px(space::CARD_X)
                        .pb(space::CARD_Y)
                        .children(tags),
                )
            })
    }

    // 快照只含活动标识和呈现状态，不能用插件预览推断桌面上的正文。
    fn home_banner(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        use island_core::activity::{ChannelId, Residency};
        let c = self.colors;
        let snapshot = self.snapshot.clone();
        let mut active = Vec::new();
        for (plugin, _) in super::overview::dock(&snapshot) {
            for a in &plugin.activities {
                if !a.detached
                    && a.presentation.is_some()
                    && plugin.policy.activity_channel(&a.channel).1 != Residency::Off
                {
                    let id = ChannelId::new(&plugin.id, &a.channel);
                    if !active.iter().any(|(existing, _)| existing == &id) {
                        active.push((id, plugin));
                    }
                }
            }
        }
        let (sky, horizon) = if c.dark {
            (0x172842, 0x42435e)
        } else {
            (0xb4d5fa, 0xffe6d7)
        };
        let background = linear_gradient(
            180.,
            linear_color_stop(rgb(sky), 0.),
            linear_color_stop(rgb(horizon), 1.),
        );
        let banner = column()
            .relative()
            .flex_shrink_0()
            .h(layout::SAMPLE_HEIGHT)
            .rounded(radius::CARD)
            .items_center()
            .justify_center()
            .bg(background);
        if snapshot.hidden || active.is_empty() {
            self.home_preview = None;
            let label = if snapshot.hidden {
                "灵动岛已隐藏"
            } else if snapshot.scanning {
                "正在加载插件…"
            } else {
                "暂无停靠活动"
            };
            return banner.child(div().child(label));
        }
        let choices: Vec<_> = active.iter().filter(|(_, p)| p.preview).collect();
        if let Some(index) = choices
            .iter()
            .position(|(id, _)| Some(id) == self.home_preview.as_ref())
        {
            let (id, plugin) = choices[index];
            let name = &plugin.name;
            let stage = match snapshot.previews.get(id) {
                Some(Ok(response)) => {
                    self.stage(key(("home", id)), response.clone(), None, name, cx)
                }
                result => super::preview::stage_frame(c).child(caption(
                    c,
                    if result.is_none() {
                        "正在加载插件预览…"
                    } else {
                        "插件预览暂不可用"
                    },
                )),
            };
            let mut controls = row().px(space::MD).py(space::SM).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("插件预览 · {name}")),
            );
            if choices.len() > 1 {
                let next = choices[(index + 1) % choices.len()].0.clone();
                controls = controls.child(button("home-next", "下一个插件").on_click(cx.listener(
                    move |p, _, _, cx| {
                        p.home_preview = Some(next.clone());
                        cx.notify();
                    },
                )));
            }
            controls = controls.child(button("home-close", "收起").on_click(cx.listener(
                |p, _, _, cx| {
                    p.home_preview = None;
                    cx.notify();
                },
            )));
            let visible = self.channel_grid(
                column().child(stage.bg(background)),
                vec![Some(id.clone())],
                cx,
            );
            return group(c).child(visible).child(controls);
        }
        self.home_preview = None;
        let k = snapshot
            .environment
            .scale
            .percent()
            .map_or(1., |p| f32::from(p) / 100. / w.scale_factor())
            .clamp(0.75, 1.65);
        let mut pill = row()
            .bg(black())
            .text_color(white())
            .rounded_full()
            .px(px(17.) * k)
            .py(px(9.) * k)
            .gap(space::MD)
            .text_size(typography::BODY * k)
            .line_height(typography::BODY_LINE * k);
        for (_, plugin) in active.iter().take(3) {
            pill = pill.child(
                row()
                    .max_w(px(124.))
                    .child(tile_icon(
                        c,
                        &plugin.id,
                        plugin.icon.as_ref(),
                        plugin.image.as_deref().and_then(|i| self.images.get(i)),
                        space::SECTION * k,
                    ))
                    .child(div().min_w_0().truncate().child(plugin.name.clone())),
            );
        }
        if active.len() > 3 {
            pill = pill.child(format!("+{}", active.len() - 3));
        }
        let mut banner = banner.child(pill).child(
            div()
                .absolute()
                .top(space::MD)
                .left(space::LG)
                .map(typography::caption)
                .child("停靠活动"),
        );
        if let Some((id, _)) = choices.first().copied() {
            let id = id.clone();
            banner = banner.child(div().absolute().bottom(space::MD).right(space::MD).child(
                button("appearance-preview", "预览展开").on_click(cx.listener(
                    move |p, _, _, cx| {
                        p.home_preview = Some(id.clone());
                        cx.notify();
                    },
                )),
            ));
        }
        banner
    }

    pub(super) fn environment(
        &mut self,
        width: Pixels,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let c = self.colors;
        let banner = self.home_banner(w, cx);
        let env = &self.snapshot.environment;
        let locked = self.snapshot.config_error.is_some();
        let position = dock_position(c, env.dock_position, locked, w, cx);
        let control = |label: &'static str, checked, command: fn(bool) -> Command| {
            toggle(
                label,
                label,
                checked,
                locked,
                cx.listener(move |p, &value, _, cx| p.send(command(value), cx)),
            )
        };
        let switch = |image, label, description, checked, command| {
            home_setting(
                c,
                image,
                label,
                description,
                control(label, checked, command),
            )
        };
        let monitor = policy(
            "显示器",
            env.monitor_policy,
            monitor_options(env),
            Command::Monitor,
            locked,
            cx,
        )
        .w(control::MONITOR_COMBO);
        let scale = policy(
            "灵动岛大小",
            env.scale,
            IslandScale::options().map(|s| match s.percent() {
                Some(p) => (s, format!("{p}%")),
                None => (s, "跟随系统".into()),
            }),
            Command::Scale,
            locked,
            cx,
        )
        .w(control::MONITOR_COMBO);
        let threshold = policy(
            "自动精简",
            env.minimal_threshold,
            MinimalThreshold::options().map(|t| match t.percent() {
                Some(p) => (t, format!("工作区的 {p}%")),
                None => (t, "占满工作区时".into()),
            }),
            Command::MinimalThreshold,
            locked,
            cx,
        )
        .w(control::MONITOR_COMBO);
        let theme = policy(
            "主题",
            env.theme.clone(),
            theme_options(&self.snapshot),
            Command::Theme,
            locked,
            cx,
        )
        .w(control::MONITOR_COMBO);
        let theme_hint = match self
            .snapshot
            .plugins
            .iter()
            .find(|p| p.theme == ThemeStatus::Active)
        {
            Some(p) => format!("当前使用：{}", p.name),
            None if matches!(env.theme, ThemeChoice::Plugin(_)) => {
                "暂用内置主题。所选插件再次提交后自动恢复。".into()
            }
            None => "当前使用内置主题。插件提交主题后可在此选择。".into(),
        };
        let motion = policy(
            "减少动画",
            env.reduced_motion,
            [
                (ReducedMotionPolicy::System, "跟随系统"),
                (ReducedMotionPolicy::Reduced, "始终减少"),
                (ReducedMotionPolicy::Full, "完整动画"),
            ],
            Command::Motion,
            locked,
            cx,
        );
        let system = if self.system_reduced { "关" } else { "开" };
        let effective = if self.reduced {
            "降低动态"
        } else {
            "完整动效"
        };
        let split = width >= layout::APPEARANCE_SPLIT;
        let placement = group(c)
            .p(space::MD)
            .gap(space::SM)
            .justify_center()
            .when(split, |d| d.w(layout::POSITION_CARD))
            .child(div().child("停靠位置"))
            .child(position)
            .child(caption(c, "也可右键拖动灵动岛调整位置。").text_center());
        let display = group(c)
            .justify_center()
            .when(split, |d| d.flex_1())
            .child(home_setting(c, home_icon::MONITOR, "显示器", None, monitor))
            .child(setting_divider(c))
            .child(home_setting(c, home_icon::SCALE, "灵动岛大小", None, scale))
            .child(setting_divider(c))
            .child(home_setting(
                c,
                home_icon::COMPACT,
                "自动精简",
                Some("空间不足时简化次要内容。"),
                threshold,
            ));
        let dock = div()
            .flex()
            .gap(space::MD)
            .when(!split, |d| d.flex_col())
            .child(placement)
            .child(display);

        let behavior = group(c)
            .child(home_setting(
                c,
                home_icon::THEME,
                "主题",
                Some(&theme_hint),
                theme,
            ))
            .child(setting_divider(c))
            .child(switch(
                home_icon::HOVER,
                "悬停展开",
                Some("停留 0.3 秒后展开，单击可立即展开。"),
                env.expand_on_hover,
                Command::ExpandOnHover,
            ))
            .child(setting_divider(c))
            .child(home_setting(
                c,
                home_icon::MOTION,
                "减少动画",
                Some(&format!("系统动画：{system} · 当前：{effective}")),
                row()
                    .flex_wrap()
                    .child(self.action("accessibility", "系统设置", Command::Accessibility, cx))
                    .child(motion),
            ));

        let delay = policy(
            "自动隐藏延迟",
            env.auto_hide_delay,
            AutoHideDelay::options().map(|delay| match delay.seconds() {
                0 => (delay, "移出即隐藏".into()),
                seconds => (delay, format!("移出 {seconds} 秒后隐藏")),
            }),
            Command::AutoHideDelay,
            locked || !env.auto_hide_dock,
            cx,
        );
        let auto_hide = "自动隐藏停靠区";
        let hiding = group(c)
            .child(home_setting(
                c,
                home_icon::HIDE,
                auto_hide,
                Some(AUTO_HIDE_HINT),
                row().gap(space::LG).child(delay).child(control(
                    auto_hide,
                    env.auto_hide_dock,
                    Command::AutoHideDock,
                )),
            ))
            .child(setting_divider(c))
            .when(env.auto_hide_dock, |group| {
                group.child(switch(
                    home_icon::ACTIVITY,
                    "活动进行时保持显示",
                    Some("允许插件在播放等活动进行期间让所在胶囊保持可见。仍遵循全屏和最大化隐藏设置。"),
                    env.hide_policy.keep_visible_during_activity,
                    Command::KeepVisibleDuringActivity,
                )).child(setting_divider(c))
            })
            .child(self.window_hide(WindowMode::Fullscreen, cx))
            .child(setting_divider(c))
            .child(self.window_hide(WindowMode::Maximized, cx))
            .child(setting_divider(c))
            .child(switch(
                home_icon::CAPTURE,
                "截图和录屏时隐藏",
                None,
                env.hide_policy.screenshot,
                Command::ScreenshotHide,
            ));

        let startup = group(c).child(switch(
            home_icon::POWER,
            "登录时启动",
            None,
            env.autostart,
            Command::Autostart,
        ));

        let category = |label: &'static str, content: Div| {
            column()
                .flex_shrink_0()
                .gap(space::INSET)
                .child(section_header(c, heading(label)))
                .child(content)
        };
        column()
            .gap(space::SECTION)
            .max_w(layout::APPEARANCE_MAX)
            .w_full()
            .mx_auto()
            .child(title("首页"))
            .child(banner)
            .child(category("显示与位置", dock))
            .child(category("交互与动效", behavior))
            .child(category("隐藏与隐私", hiding))
            .child(category("启动", startup))
    }

    pub(super) fn about(&self, width: Pixels, cx: &Context<Self>) -> Div {
        let c = self.colors;
        let env = &self.snapshot.environment;
        let compact = width < layout::DOCK_COMPACT_AT;
        let files = row()
            .flex_wrap()
            .child(self.action("config", "打开配置文件", Command::Open(Open::Config), cx))
            .child(self.action("logs", "打开日志目录", Command::Open(Open::Logs), cx))
            .child(self.action("state", "打开状态目录", Command::Open(Open::State), cx));
        let tools = setting(
            c,
            "运行环境",
            Some(&format!(
                "LuaJIT {}",
                env.luajit.trim_start_matches("LuaJIT ")
            )),
            files,
        );
        let label = "统计插件消息泵唤醒次数";
        let stats = setting(
            c,
            label,
            Some("在插件的「渠道与诊断」中查看。关闭后暂停统计，重启应用后恢复关闭。"),
            toggle(
                "pump-stats",
                label,
                env.pump_stats,
                false,
                cx.listener(|p, &on, _, cx| p.send(Command::PumpStats(on), cx)),
            ),
        );
        let mut diagnostics = section(
            "诊断与文件",
            group(c).child(tools).child(setting_divider(c)).child(stats),
        );
        if let Some(error) = &env.notification_error {
            diagnostics = diagnostics.child(info_bar(c, Severity::Warning, error.clone()));
        }
        if env.log_failed {
            diagnostics = diagnostics.child(info_bar(
                c,
                Severity::Warning,
                "无法写入日志文件，仍可在插件详情中查看诊断。",
            ));
        }
        for (i, plugin) in self.snapshot.rejected.iter().enumerate() {
            if let PluginHealth::Unloaded { path, reason } = plugin {
                diagnostics = diagnostics.child(div().id(("rejected", i)).child(info_bar(
                    c,
                    Severity::Warning,
                    format!("无法加载插件：{}\n{reason}", path.display()),
                )));
            }
        }

        column()
            .gap(if compact { space::MD } else { space::XL })
            .child(title("关于"))
            .child(self.app_update(compact, cx))
            .child(section(
                "项目与交流",
                project_links(
                    c,
                    cx.listener(|p, message: &str, _, cx| p.completed(message.into(), cx)),
                ),
            ))
            .child(diagnostics)
    }
}

#[cfg(test)]
mod tests {
    use super::{Colors, MonitorPolicy, column, monitor_options, project_links, qq_button};
    use island_core::prefs::window::{Environment, MonitorInfo};

    #[test]
    fn monitor_options_format_connected_labels_and_retain_disconnected_selection() {
        let mut env = Environment {
            monitors: vec![
                MonitorInfo {
                    id: 0x1111_1111,
                    name: "DELL U2723QE".into(),
                    primary: true,
                },
                MonitorInfo {
                    id: 0x2222_2222,
                    name: String::new(),
                    primary: false,
                },
            ]
            .into(),
            ..Default::default()
        };
        let connected: Vec<_> = monitor_options(&env)
            .into_iter()
            .map(|(p, l)| (p, l.to_string()))
            .collect();
        assert_eq!(
            connected,
            vec![
                (MonitorPolicy::Cursor, "跟随光标".into()),
                (MonitorPolicy::Foreground, "跟随前台窗口".into()),
                (MonitorPolicy::Primary, "主显示器".into()),
                (
                    MonitorPolicy::Monitor(0x1111_1111),
                    "1 · DELL U2723QE（主显示器）".into()
                ),
                (MonitorPolicy::Monitor(0x2222_2222), "显示器 2".into()),
            ]
        );

        env.monitor_policy = MonitorPolicy::Monitor(0xdead_beef);
        let offline = monitor_options(&env);
        assert_eq!(
            offline.last().map(|(p, l)| (*p, l.as_ref())),
            Some((MonitorPolicy::Monitor(0xdead_beef), "已断开的显示器"))
        );
    }
    use gpui::{KeyUpEvent, Keystroke, TestAppContext, VisualTestContext, Window, prelude::*};

    #[derive(Default)]
    struct Links(String);

    impl Render for Links {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let notify = || cx.listener(|view, message: &str, _, _| view.0 = message.into());
            column()
                .child(project_links(Colors::new(false, None), notify()))
                .child(qq_button(true, notify()))
        }
    }

    #[gpui::test]
    fn keyboard_opens_project_links_and_copies_only_the_group_number(cx: &mut TestAppContext) {
        // 仅用 GPUI 测试平台记录外链和剪贴板；私有桌面仍与用户共享系统剪贴板。
        cx.update(gpui_component::init);
        let links = cx.new(|_| Links::default());
        let (_, cx) = cx.add_window_view(|w, cx| gpui_component::Root::new(links.clone(), w, cx));
        cx.simulate_accessibility_activation();
        cx.update(|w, cx| {
            w.draw(cx).clear(cx);
            let tree = w.debug_a11y_tree_json().unwrap();
            let label = r#""label": "复制 QQ 群号 1137977195""#;
            assert_eq!(tree.matches(label).count(), 2);
            w.focus_next(cx);
        });
        let press = |cx: &mut VisualTestContext, key: &'static str| {
            cx.simulate_keystrokes(key);
            cx.simulate_event(KeyUpEvent {
                keystroke: Keystroke::parse(key).unwrap(),
            });
        };
        press(cx, "enter");
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://github.com/Wy2926/nodelane-island")
        );
        press(cx, "tab");
        press(cx, "space");
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://island.nodelane.net/")
        );
        assert!(cx.read_from_clipboard().is_none());
        // 依次从关于卡片和窄窗侧栏复制。
        for key in ["enter", "space"] {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
            press(cx, "tab");
            press(cx, key);
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some("1137977195")
            );
            cx.update(|_, cx| {
                let message = links.update(cx, |view, _| std::mem::take(&mut view.0));
                assert_eq!(message, "已复制 QQ 群号");
            });
        }
    }
}
