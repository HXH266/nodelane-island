use super::*;
use gpui_base::actions::{Confirm, SelectDown, SelectUp};
use gpui_component::{ElementExt, scroll::ScrollableElement};
use std::{cell::Cell, rc::Rc};

// Tab 走 GPUI 焦点顺序，向上冒泡到最近的滚动容器；无需维护控件位置表。
#[derive(Default, PartialEq, Clone, gpui::Action)]
#[action(no_json, no_register)]
pub struct Reveal(pub Cell<Option<Bounds<Pixels>>>);

pub fn focus_target<T: ParentElement + InteractiveElement>(el: T) -> T {
    let hit = Rc::new(Cell::new((Bounds::default(), false)));
    let layout = hit.clone();
    let reveal = hit.clone();
    let guard = move |key: &str, w: &mut Window, cx: &mut App| {
        // 滚轮移走了原有焦点时，不能盲按空格、回车或方向键修改屏外值。
        if !hit.get().1 && matches!(key, "space" | "enter" | "left" | "right" | "up" | "down") {
            w.prevent_default();
            cx.stop_propagation();
        }
    };
    let down = guard.clone();
    let confirm = guard.clone();
    let up = guard.clone();
    let select = guard.clone();
    el.on_prepaint(move |rect, w, _| {
        layout.set((rect, w.content_mask().bounds.intersects(&rect)));
    })
    .on_action(move |action: &Reveal, _, cx| {
        if action.0.get().is_none() {
            action.0.set(Some(reveal.get().0));
        }
        cx.propagate();
    })
    // Select 的键绑定先于 KeyDown 派发，屏外焦点不能打开下拉菜单。
    .capture_action(move |_: &Confirm, w, cx| confirm("enter", w, cx))
    .capture_action(move |_: &SelectUp, w, cx| up("up", w, cx))
    .capture_action(move |_: &SelectDown, w, cx| select("down", w, cx))
    .capture_key_down(move |e, w, cx| down(&e.keystroke.key, w, cx))
    .capture_key_up(move |e, w, cx| guard(&e.keystroke.key, w, cx))
}

// 需要按序号滚到某项时，各行必须是滚动容器的直接子元素。
pub fn viewport(id: &'static str, scroll: &ScrollHandle, content: Div) -> Div {
    let handle = scroll.clone();
    div()
        .relative()
        .min_h_0()
        .min_w_0()
        .flex_1()
        .child(
            content
                .id(id)
                .size_full()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .on_action(move |action: &Reveal, w, _| {
                    let Some(rect) = action.0.get() else { return };
                    let area = handle.bounds();
                    let delta = (area.top() - rect.top()).max(Pixels::ZERO)
                        + (area.bottom() - rect.bottom()).min(Pixels::ZERO);
                    if delta != Pixels::ZERO {
                        handle.set_offset(handle.offset() + point(Pixels::ZERO, delta));
                        w.refresh();
                    }
                }),
        )
        .vertical_scrollbar(scroll)
}

/// 同一棵元素树内的侧栏，列表保持原滚动位置，焦点和指针限定在侧栏中。
pub struct Drawer {
    pub title: &'static str,
    pub body: Div,
    pub footer: Option<Div>,
}

pub struct DrawerState {
    pub focus: FocusHandle,
    pub scroll: ScrollHandle,
    trigger: Option<FocusHandle>,
}

impl DrawerState {
    pub fn open(w: &mut Window, cx: &mut App) -> Self {
        let trigger = w.focused(cx);
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        Self {
            focus,
            scroll: ScrollHandle::new(),
            trigger,
        }
    }

    pub fn restore(self, fallback: &FocusHandle, w: &mut Window, cx: &mut App) {
        // 「可更新」卡片在安装完成后可能已经消失。
        self.trigger
            .as_ref()
            .filter(|f| f.is_rendered(w))
            .unwrap_or(fallback)
            .focus(w, cx);
    }
}

impl Drawer {
    pub fn render(
        self,
        c: Colors,
        state: &DrawerState,
        width: Pixels,
        close: impl Fn(&ClickEvent, &mut Window, &mut App) + Clone + 'static,
        cx: &mut App,
    ) -> gpui_base::Sheet {
        let header = row()
            .px(drawer::INSET)
            .h(drawer::HEADER)
            .flex_shrink_0()
            .child(
                heading(self.title)
                    .text_size(typography::DRAWER_TITLE)
                    .flex_1(),
            )
            .child(icon_button("close-drawer", "\u{e711}", "关闭").on_click(close.clone()));
        let pane = column()
            .id("drawer")
            .role(Role::Dialog)
            .aria_label(self.title)
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(width)
            .gap_0()
            .bg(c.elevated)
            .text_color(c.text)
            .occlude()
            .border_l(stroke::LINE)
            .border_color(c.line)
            .shadow(vec![drawer_shadow()])
            .child(header)
            .child(divider(c))
            .child(viewport(
                "drawer-body",
                &state.scroll,
                div().child(self.body.p(drawer::INSET).gap(drawer::GAP)),
            ))
            .when_some(self.footer, |pane, footer| {
                pane.child(divider(c))
                    .child(footer.px(drawer::INSET).py(space::LG).flex_shrink_0())
            });
        gpui_base::Sheet::new(cx)
            .focus_handle(state.focus.clone())
            .on_close(close)
            .overlay(div().absolute().inset_0().bg(c.scrim()).occlude())
            .surface(pane)
    }
}
