use super::*;
use gpui_base::actions::Confirm;
use gpui_component::{
    ActiveTheme as _, WindowExt as _, button::ButtonVariants as _, checkbox::Checkbox,
    dialog::DialogEntrance, live_region::LiveRegion,
};
use std::{cell::Cell, rc::Rc};

pub enum Severity {
    Info,
    Warning,
    Error,
    Success,
}

fn bar(c: &Colors, glyph: &'static str, color: Hsla) -> Div {
    row()
        .items_center()
        .flex_shrink_0()
        .min_w_0()
        .min_h(control::BAR_MIN_HEIGHT)
        .gap(space::MD)
        .px(space::CARD_X)
        .py(space::SM)
        .rounded(radius::FEEDBACK)
        .border(stroke::LINE)
        .border_color(c.line)
        .text_color(c.text)
        .map(typography::body)
        .whitespace_normal()
        .child(icon(glyph).flex_none().text_color(color))
}

#[track_caller]
pub fn info_bar(c: Colors, severity: Severity, message: impl Into<SharedString>) -> Div {
    info_bar_content(c, severity, message, None)
}

#[track_caller]
pub fn info_bar_content(
    c: Colors,
    severity: Severity,
    message: impl Into<SharedString>,
    content: Option<Div>,
) -> Div {
    let (glyph, color) = match severity {
        Severity::Info => ("\u{e946}", c.accent),
        Severity::Warning => ("\u{e7ba}", c.warning),
        Severity::Error => ("\u{e783}", c.danger),
        Severity::Success => ("\u{e930}", c.positive),
    };
    // 按调用点保持播报节点身份，只有阻止继续操作的错误才打断朗读。
    let message = LiveRegion::new(std::panic::Location::caller(), message)
        .flex_1()
        .min_w_0();
    // 自绘选区时保留唯一的播报节点，只隐藏它的重复正文。
    let message = message.when(content.is_some(), |el| {
        el.absolute().size_0().overflow_hidden()
    });
    bar(&c, glyph, color)
        .w_full()
        .bg(c.elevated.blend(tint(color)))
        .child(if matches!(severity, Severity::Error) {
            message.assertive()
        } else {
            message
        })
        .children(content)
}

pub fn notice(c: Colors, message: impl Into<SharedString>) -> Div {
    c.floating(bar(&c, "\u{e930}", c.positive))
        .self_center()
        .w_auto()
        .max_w_full()
        // 可见正文就是播报节点；固定身份，按钮变化或重绘时不重复播报。
        .child(LiveRegion::new("preferences-notice", message).min_w_0())
}

pub fn confirm(
    title: String,
    message: String,
    accept: &'static str,
    on_accept: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    confirm_with_option(
        title,
        message,
        accept,
        None,
        move |_, w, cx| on_accept(w, cx),
        window,
        cx,
    );
}

pub fn confirm_with_option(
    title: String,
    message: String,
    accept: &'static str,
    option: Option<&'static str>,
    on_accept: impl Fn(bool, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let title = SharedString::from(title);
    let message = SharedString::from(message);
    let accept_focus = cx.focus_handle();
    let checked = Rc::new(Cell::new(false));
    // 对话框会重建。所有输入共用一次决定，先关框恢复焦点，回调才能安全打开下一层。
    let pending = Rc::new(Cell::new(Some(on_accept)));
    window.open_alert_dialog(cx, move |dialog, _, cx| {
        let escape = pending.clone();
        let pending = pending.clone();
        let choice = checked.clone();
        let finish = move |accepted: bool, window: &mut Window, cx: &mut App| {
            if let Some(on_accept) = pending.take() {
                window.close_dialog(cx);
                if accepted {
                    on_accept(choice.get(), window, cx);
                }
            }
        };
        let cancel = finish.clone();
        let click = finish.clone();
        let focus = accept_focus.clone();
        let inset = space::XL;
        dialog
            .centered()
            .entrance(DialogEntrance::Fade)
            .rounded(radius::CARD)
            .bg(cx.theme().popover)
            .p(inset)
            .pb_0()
            // 组件库只从纯文本提取对话框的可访问名称、说明。
            .title(title.clone())
            .description(message.clone())
            .when_some(option, |d, label| {
                let set = {
                    let checked = checked.clone();
                    move |value, w: &mut Window| {
                        checked.set(value);
                        w.refresh();
                    }
                };
                let toggle = set.clone();
                let value = checked.get();
                d.child(
                    focus_target(Checkbox::new("confirm-option"))
                        // 排在两个按钮之后，让「取消」保留初始焦点。
                        .tab_index(1)
                        .label(label)
                        .checked(value)
                        // 对话框先处理 Enter；焦点在复选框时只切换选项。
                        .on_action(move |_: &Confirm, w, _| toggle(!value, w))
                        .on_change(move |&value, w, _| set(value, w)),
                )
            })
            .on_cancel(move |_, _, _| escape.take().is_some())
            // Enter 优先触发对话框的 Confirm，只有明确移焦到确认按钮才提交。
            .on_ok(move |_, window, cx| {
                finish(focus.is_focused(window), window, cx);
                false
            })
            .footer(
                row()
                    // 视觉上「取消」在右侧，Tab 从「取消」移到确认按钮。
                    .flex_row_reverse()
                    .w_auto()
                    .mx(-inset)
                    .px(inset)
                    .py(space::SECTION)
                    .rounded_b(radius::CARD)
                    .border_t(stroke::LINE)
                    .border_color(cx.theme().border)
                    .bg(cx.theme().muted)
                    .child(
                        button("cancel", "取消")
                            .primary()
                            .flex_1()
                            .on_click(move |_, window, cx| cancel(false, window, cx)),
                    )
                    .child(
                        button("accept", accept)
                            .track_focus(&accept_focus)
                            .flex_1()
                            .on_click(move |_, window, cx| click(true, window, cx)),
                    ),
            )
    });
}

#[cfg(test)]
mod tests {
    use super::{Cell, Rc, confirm, confirm_with_option};
    use gpui::{AppContext as _, Empty, KeyUpEvent, Keystroke, TestAppContext};
    use gpui_component::{Root, WindowExt as _};

    #[gpui::test]
    fn confirmation_requires_explicit_acceptance(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let (_, cx) = cx.add_window_view(|window, cx| Root::new(cx.new(|_| Empty), window, cx));
        cx.simulate_accessibility_activation();
        let accepted = Rc::new(Cell::new(0));
        for (keys, expected) in [("enter", 0), ("tab escape", 0), ("tab enter enter", 1)] {
            let count = accepted.clone();
            cx.update(|window, cx| {
                confirm(
                    "移除插件源？".into(),
                    "将停止检查此源的更新。".into(),
                    "移除",
                    move |_, _| count.set(count.get() + 1),
                    window,
                    cx,
                )
            });
            cx.run_until_parked();
            let tree = cx.update(|w, _| w.debug_a11y_tree_json()).unwrap();
            assert!(tree.contains("移除插件源？") && tree.contains("将停止检查此源的更新。"));
            cx.simulate_keystrokes(keys);
            assert!(!cx.update(|window, cx| window.has_active_dialog(cx)));
            assert_eq!(accepted.get(), expected, "{keys}");
        }
        for (keys, expected) in [
            ("space", None),
            ("tab enter", Some(false)),
            ("tab tab space shift-tab enter", Some(true)),
            ("tab tab enter shift-tab enter", Some(true)),
        ] {
            let result = Rc::new(Cell::new(None));
            let choice = result.clone();
            cx.update(|window, cx| {
                confirm_with_option(
                    "卸载插件？".into(),
                    "将停止并移除插件。".into(),
                    "卸载",
                    Some("同时清除插件数据"),
                    move |clear, _, _| choice.set(Some(clear)),
                    window,
                    cx,
                )
            });
            cx.run_until_parked();
            let tree = cx.update(|w, _| w.debug_a11y_tree_json()).unwrap();
            assert!(tree.contains("同时清除插件数据"));
            // GPUI 控件在抬键时触发点击，simulate_keystrokes 只派发按下事件。
            for key in keys.split_whitespace() {
                cx.simulate_keystrokes(key);
                cx.simulate_event(KeyUpEvent {
                    keystroke: Keystroke::parse(key).unwrap(),
                });
            }
            assert!(
                !cx.update(|window, cx| window.has_active_dialog(cx)),
                "{keys}: {tree}"
            );
            assert_eq!(result.get(), expected, "{keys}");
        }
    }
}
