use super::*;
use gpui_base::{
    Radio, RadioGroup, Switch, SwitchThumb, SwitchTrack,
    actions::{Cancel, Confirm, SelectDown, SelectUp},
    spring,
};
use gpui_component::{
    ActiveTheme, ThemeStyled, WindowExt,
    input::{Enter, Escape},
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
    tooltip::Tooltip,
};
use std::rc::Rc;

pub fn toggle(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
    disabled: bool,
    change: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> Div {
    let id = id.into();
    let switch = Switch::new(id.clone())
        .checked(checked)
        .disabled(disabled)
        .accessibility_label(label)
        .size_full()
        .rounded_full()
        .on_change(move |next, _, w, cx| {
            cx.stop_propagation();
            change(&next, w, cx);
        });

    let track_size = control::SWITCH;
    let frame = div().flex_none().w(track_size.width).h(track_size.height);
    frame.child(container_query(move |_, w, cx| {
        let focus = w.use_keyed_state(id.clone(), cx, |_, cx| cx.focus_handle());
        // 圆点和轨道使用相同的四边内缩，三个交互状态的行程都等于轨道宽高差。
        let travel = track_size.width - track_size.height;
        // 弹簧保留反向切换时的速度，减弱动态时直接落到端点。
        let x = spring(
            (id, "thumb"),
            if checked { travel } else { Pixels::ZERO },
            cx.theme().motion_tokens().spring_move,
            w,
            cx,
        );
        let t = cx.theme();
        let (hover, pressed) = if checked {
            (t.primary_hover, t.primary_active)
        } else {
            (t.list_hover, t.list_active)
        };
        let gray = if disabled {
            disabled_track(t)
        } else {
            t.muted_foreground
        };
        let track = SwitchTrack::new("track")
            .checked(checked)
            .disabled(disabled)
            .size_full()
            .flex()
            .rounded_full()
            .border(stroke::LINE)
            .border_color(if checked { t.transparent } else { gray })
            .when(checked, |el| el.bg(if disabled { gray } else { t.switch }))
            .p(control::THUMB_REST)
            .when(!disabled, |el| {
                el.hover(|s| s.p(control::THUMB_HOVER).bg(hover))
                    .active(|s| s.p(control::THUMB_PRESSED).bg(pressed))
            })
            .child(
                SwitchThumb::new(checked)
                    .disabled(disabled)
                    .flex_none()
                    .h_full()
                    .aspect_square()
                    .rounded_full()
                    .left(x)
                    .bg(if checked { t.switch_thumb } else { gray }),
            );
        let focus = focus.read(cx);
        let show_ring = !disabled && w.last_input_was_keyboard() && focus.is_focused(w);
        focus_target(switch)
            .track_focus(focus)
            .child(track)
            .when(show_ring, |el| el.focus_ring_style(w, cx))
    }))
}

// 显示名可能重复，勾选和回调都以当前列表的索引为准。
#[derive(Clone)]
struct OptionRow(usize, SharedString);

impl SelectItem for OptionRow {
    type Value = usize;

    fn value(&self) -> &usize {
        &self.0
    }

    fn title(&self) -> SharedString {
        self.1.clone()
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let text = self.title();
        div()
            .id(("option", self.0))
            .truncate()
            .child(text.clone())
            .tooltip(move |w, cx| Tooltip::new(text.clone()).build(w, cx))
    }
}

type Pick = Rc<dyn Fn(usize, &mut Window, &mut App)>;
type Rows = SearchableVec<OptionRow>;

pub fn choice_target(el: Div, searchable: bool) -> Div {
    let target = focus_target(el);
    if !searchable {
        return target;
    }
    // 输入框和列表分别绑定了回车和 Esc；需在输入框解除预编辑之前拦截。
    fn guard<A>(_: &A, w: &mut Window, cx: &mut App) {
        if w.focused_input(cx)
            .and_then(|s| s.as_input().cloned())
            .is_some_and(|input| input.read(cx).is_composing())
        {
            cx.stop_propagation();
        }
    }
    target
        .capture_action(guard::<Enter>)
        .capture_action(guard::<Escape>)
        .capture_action(guard::<Confirm>)
        .capture_action(guard::<Cancel>)
        .capture_action(guard::<SelectDown>)
        .capture_action(guard::<SelectUp>)
}

struct Combo {
    select: Entity<SelectState<Rows>>,
    items: Rc<[SharedString]>,
    change: Pick,
}

impl Combo {
    fn new(change: Pick, searchable: bool, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let select =
            cx.new(|cx| SelectState::new(Rows::new(vec![]), None, w, cx).searchable(searchable));
        cx.subscribe_in(&select, w, |this, _, event: &SelectEvent<Rows>, w, cx| {
            if let SelectEvent::Confirm(Some(index)) = event
                && *index < this.items.len()
            {
                (this.change)(*index, w, cx);
            }
        })
        .detach();
        Self {
            select,
            items: Rc::default(),
            change,
        }
    }
}

pub fn combo(
    id: u64,
    label: impl Into<SharedString>,
    items: Vec<SharedString>,
    selected: usize,
    disabled: bool,
    change: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Div {
    search_combo(id, label, items, Some(selected), disabled, false, change)
}

pub fn search_combo(
    id: u64,
    label: impl Into<SharedString>,
    items: impl Into<Rc<[SharedString]>>,
    selected: Option<usize>,
    disabled: bool,
    searchable: bool,
    change: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Div {
    let label = label.into();
    let items = items.into();
    let disabled = disabled || items.is_empty();
    let selected = selected.filter(|&i| i < items.len());
    let change: Pick = Rc::new(move |index, w, cx| {
        if !disabled && selected != Some(index) {
            change(index, w, cx);
        }
    });
    let trigger = div()
        .w(control::COMBO)
        .max_w_full()
        .min_w_0()
        .h(control::HEIGHT)
        .min_h(control::HEIGHT);
    choice_target(trigger, searchable).child(container_query(move |_, w, cx| {
        // 禁用时一并撤下已展开的菜单；正常刷新保留焦点，订阅只取最新回调。
        let state = w.use_keyed_state(("combo", key((id, disabled, searchable))), cx, |w, cx| {
            Combo::new(change.clone(), searchable, w, cx)
        });
        let select = state.update(cx, |this, cx| {
            this.change = change;
            this.select.update(cx, |list, cx| {
                if this.items != items {
                    let rows = items
                        .iter()
                        .cloned()
                        .enumerate()
                        .map(|(i, text)| OptionRow(i, text));
                    list.set_items(Rows::new(rows.collect::<Vec<_>>()), w, cx);
                    this.items = items;
                }
                // selected_index 是键盘游标；比较已提交值才不会打断方向键导航。
                if list.selected_value().copied() != selected {
                    // 筛选后行号不再等于选项下标，外部更新须按原值定位。
                    match selected {
                        Some(i) => list.set_selected_value(&i, w, cx),
                        None => list.set_selected_index(None, w, cx),
                    }
                }
                debug_assert_eq!(list.selected_value().copied(), selected);
            });
            this.select.clone()
        });
        Select::new(&select)
            .accessibility_label(label)
            .disabled(disabled)
            .placeholder("—")
            .search_placeholder("搜索选项")
            .w_full()
            .min_w_0()
            .h(control::HEIGHT)
            .px(control::COMBO_X)
            .py_0()
            .text_size(typography::BODY)
            .bg(cx.theme().button)
    }))
}

pub fn selector(
    id: u64,
    labels: Vec<SharedString>,
    selected: usize,
    change: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Div {
    keyed_selector(id, labels.into_iter().enumerate(), selected, change)
}

// 动态分段用值标识单选项，插入、重排或改名时焦点仍跟随原项。
pub fn keyed_selector<T: Hash + Clone + 'static>(
    id: u64,
    items: impl ExactSizeIterator<Item = (T, SharedString)> + 'static,
    selected: usize,
    change: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Div {
    let count = items.len();
    let change = Rc::new(change);
    let bar = div()
        .w_full()
        .min_w_0()
        .h(control::HEIGHT + control::TRACK_INSET * 2.)
        .flex_shrink_0();
    focus_target(bar).child(container_query(move |size, w, cx| {
        let scroll = w.use_keyed_state(("selector-scroll", id), cx, |_, _| {
            (ScrollHandle::new(), None)
        });
        let handle = scroll.update(cx, |(handle, previous), _| {
            // 仅在选项或可用宽度改变时跟随选中段，允许用户自行横向滚动。
            let layout = (selected, count, size.width);
            if previous.replace(layout) != Some(layout) && selected < count {
                handle.scroll_to_item(selected);
            }
            handle.clone()
        });
        let t = cx.theme();
        let segments = items.enumerate().map(|(i, (value, label))| {
            let change = change.clone();
            let chosen = i == selected;
            let (hover, pressed) = if chosen {
                (t.button_hover, t.button_active)
            } else {
                (t.list_hover, t.list_active)
            };
            Radio::new(key(&value))
                .checked(chosen)
                .set_position(i + 1, count)
                .accessibility_label(label.clone())
                .flex()
                .flex_1()
                .min_w(control::SEGMENT_MIN)
                .h_full()
                .items_center()
                .justify_center()
                .px(space::SM)
                .rounded(radius::ITEM)
                .border(stroke::LINE)
                .border_color(if chosen { t.border } else { t.transparent })
                .when(chosen, |el| {
                    el.bg(t.button).font_weight(typography::EMPHASIS)
                })
                .hover(|s| s.bg(hover))
                .active(|s| s.bg(pressed))
                .focus_visible(|s| s.border_color(t.ring))
                .child(div().min_w_0().truncate().child(label))
                .on_change(move |_, _, w, cx| change(value.clone(), w, cx))
        });
        // 单选组让方向键同步移动焦点和选择，整条分段控件只占一次 Tab。
        RadioGroup::new(("selector", id))
            .axis(Axis::Horizontal)
            .size_full()
            .flex()
            .p(control::TRACK_INSET)
            .gap(space::XXS)
            .rounded(radius::ITEM + control::TRACK_INSET)
            .bg(t.tab_bar_segmented)
            .overflow_x_scroll()
            .track_scroll(&handle)
            .children(segments)
    }))
}

#[cfg(test)]
mod tests {
    use super::search_combo;
    use gpui::{TestAppContext, Window, prelude::*};
    use gpui_component::Root;
    use std::{cell::Cell, rc::Rc};

    struct Probe(Rc<Cell<usize>>);

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let picked = self.0.clone();
            search_combo(
                1,
                "选项",
                vec!["Alpha".into(), "Beta".into()],
                Some(picked.get()),
                false,
                true,
                move |i, _, _| picked.set(i),
            )
        }
    }

    #[gpui::test]
    fn filtering_out_the_selection_keeps_it_until_confirm(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let picked = Rc::new(Cell::new(0));
        let (_, cx) =
            cx.add_window_view(|w, cx| Root::new(cx.new(|_| Probe(picked.clone())), w, cx));
        cx.update(|w, cx| {
            w.draw(cx).clear(cx);
            w.focus_next(cx);
        });
        cx.simulate_keystrokes("enter");
        cx.update(|w, cx| w.draw(cx).clear(cx));
        cx.simulate_keystrokes("b");
        // 强制在已选项被过滤掉时重新排版，命中同步已提交值的断言。
        cx.update(|w, cx| w.draw(cx).clear(cx));
        assert_eq!(picked.get(), 0);
        cx.simulate_keystrokes("enter");
        assert_eq!(picked.get(), 1);
    }
}
