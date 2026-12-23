use super::*;
use gpui_component::{
    IconName, IndexPath,
    list::{List as VirtualList, ListDelegate, ListItem, ListState},
};
use std::{collections::BTreeSet, rc::Rc};

// 下标只在同一组选项内有效。值、顺序或标签变化时撤下旧列表和它的筛选结果。
fn list_id(b: &Binding, searchable: bool, options: &[SelectOption]) -> u64 {
    options
        .iter()
        .fold(key((b, searchable)), |id, o| match &o.value {
            SelectValue::Integer(n) => key((id, "int", n, &o.label)),
            SelectValue::String(s) => key((id, "str", s, &o.label)),
        })
}

fn selected_value(value: Value) -> Option<SelectValue> {
    match value {
        Value::String(s) => Some(SelectValue::String(s)),
        Value::Integer(i) => Some(SelectValue::Integer(i)),
        _ => None,
    }
}

impl Form<'_, '_> {
    pub(super) fn search_select(
        &mut self,
        b: &Binding,
        label: &str,
        options: &Arc<[SelectOption]>,
        value: Option<&SelectValue>,
        pending: Option<Value>,
        searchable: bool,
    ) -> Control {
        let pending = pending.and_then(selected_value);
        let value = pending.as_ref().or(value);
        let selected = value.and_then(|v| options.iter().position(|o| &o.value == v));
        if value.is_some() && selected.is_none() {
            return Control::inline(
                caption(self.panel.colors, "当前选项已移除").text_color(self.panel.colors.warning),
            );
        }
        // 同一页重复排版时复用标签，不为每个选项再复制一次文本。
        let page = key((b, self.panel.fields.page.as_ptr()));
        let data = self
            .window
            .use_keyed_state(("search-options", page), self.cx, |_, _| {
                let labels: Rc<[SharedString]> =
                    options.iter().map(|o| o.label.clone().into()).collect();
                (list_id(b, searchable, options), labels)
            });
        let (id, labels) = data.read(self.cx).clone();
        self.panel.fields.visible.insert(id);
        let b = b.clone();
        let options = options.clone();
        let change = self.cx.listener(move |p, &i: &usize, w, cx| {
            if let Some(option) = options.get(i)
                && p.fields.visible.contains(&id)
                && p.prepare(&b, w, cx)
            {
                p.submit(&b, Some(choice(&option.value)), cx);
            }
        });
        Control::inline(search_combo(
            id,
            label.to_owned(),
            labels,
            selected,
            self.locked(),
            searchable,
            move |i, w, cx| change(&i, w, cx),
        ))
    }

    pub(super) fn multiselect(
        &mut self,
        b: &Binding,
        label: &str,
        options: &Arc<[SelectOption]>,
        value: &[SelectValue],
        pending: Option<Value>,
        searchable: bool,
    ) -> Control {
        let pending = match pending {
            Some(Value::Array(items)) => Some(items),
            _ => None,
        };
        let c = self.panel.colors;
        let count = pending.as_ref().map_or(value.len(), Vec::len);
        let preview = self
            .display
            .caption(c, ("selected", b.id), format!("已选 {count} 项"));
        if options.is_empty() || self.locked() {
            return Control::inline(div().child(preview));
        }
        self.expander(b, label, preview, |form| {
            // 只有页面或在途值变化才重建勾选表；搜索和方向键导航沿用原始下标。
            let fields = &form.panel.fields;
            let serial = fields.inputs.get(&b.id).map(|p| p.serial);
            let revision = key((b, fields.page.as_ptr(), serial));
            let data = form
                .window
                .use_keyed_state(("multi-values", revision), form.cx, |_, _| {
                    let pending = pending.map(|items| {
                        items
                            .into_iter()
                            .filter_map(selected_value)
                            .collect::<Vec<_>>()
                    });
                    let selected: BTreeSet<_> =
                        pending.as_deref().unwrap_or(value).iter().collect();
                    let checked: Rc<[bool]> = options
                        .iter()
                        .map(|o| selected.contains(&o.value))
                        .collect();
                    let valid = checked.iter().filter(|&&v| v).count() == count;
                    (list_id(b, searchable, options), valid.then_some(checked))
                });
            let (id, Some(checked)) = data.read(form.cx).clone() else {
                return caption(c, "当前选项已移除").text_color(c.warning);
            };
            let panel = form.cx.weak_entity();
            let list = form
                .window
                .use_keyed_state(("multiselect", id), form.cx, |w, cx| {
                    let rows = Choices {
                        panel,
                        binding: b.clone(),
                        options: options.clone(),
                        matches: (0..options.len()).collect(),
                        checked: checked.clone(),
                        cursor: None,
                    };
                    let mut list = ListState::new(rows, w, cx).searchable(searchable);
                    // 关闭搜索时，列表本身也必须能通过 Tab 获得键盘焦点。
                    list.focus_handle(cx).tab_stop(true);
                    list.set_selected_index(Some(IndexPath::default()), w, cx);
                    list
                });
            form.panel.fields.visible.insert(key(list.entity_id()));
            list.update(form.cx, |list, cx| {
                if list.delegate().checked != checked {
                    list.delegate_mut().checked = checked;
                    cx.notify();
                }
            });
            let rows = list.read(form.cx).delegate();
            let batch = |title: &'static str, select: bool| {
                let list = list.clone();
                button(key((id, select)), title)
                    .accessibility_label(format!("{label}，{title}"))
                    .disabled(!rows.can_batch(select))
                    .on_click(move |_, w, cx| {
                        list.update(cx, |s, cx| {
                            s.delegate_mut().change(Some(select), w, cx);
                            cx.notify();
                        });
                    })
            };
            let buttons = row()
                .flex_wrap()
                .child(batch("全选结果", true))
                .child(batch("取消选择结果", false))
                .child(form.display.caption(
                    c,
                    ("matches", b.id),
                    format!("{} 项", rows.matches.len()),
                ));
            column().child(buttons).child(
                choice_target(div(), searchable)
                    .id(id)
                    .role(Role::Group)
                    .aria_label(label.to_owned())
                    .border(stroke::LINE)
                    .border_color(c.line)
                    .rounded(radius::CONTROL)
                    .when(
                        form.window.last_input_was_keyboard()
                            && list.focus_handle(form.cx).is_focused(form.window),
                        |el| el.border_color(c.accent),
                    )
                    .child(
                        VirtualList::new(&list)
                            .search_placeholder("搜索选项")
                            .max_h(control::HEIGHT * field::CHOICE_ROWS),
                    ),
            )
        })
    }
}

struct Choices {
    panel: WeakEntity<Panel>,
    binding: Binding,
    options: Arc<[SelectOption]>,
    matches: Vec<usize>,
    checked: Rc<[bool]>,
    cursor: Option<IndexPath>,
}

// 只改动命中的原始下标；按声明顺序回传全部已选值，包括搜索范围以外的项。
fn selection(
    options: &[SelectOption],
    checked: &[bool],
    indices: &[usize],
    select: bool,
) -> Option<(Vec<bool>, Value)> {
    if indices.iter().all(|&i| checked[i] == select) {
        return None;
    }
    let mut next = checked.to_vec();
    for &i in indices {
        next[i] = select;
    }
    let values = options
        .iter()
        .zip(&next)
        .filter(|(_, checked)| **checked)
        .map(|(o, _)| choice(&o.value))
        .collect();
    Some((next, Value::Array(values)))
}

impl Choices {
    fn can_batch(&self, select: bool) -> bool {
        self.matches.iter().any(|&i| self.checked[i] != select)
    }

    fn change(&mut self, all: Option<bool>, w: &mut Window, cx: &mut Context<ListState<Self>>) {
        let (indices, select) = if let Some(select) = all {
            (self.matches.as_slice(), select)
        } else if let Some(i) = self.cursor.and_then(|ix| self.matches.get(ix.row)) {
            (std::slice::from_ref(i), !self.checked[*i])
        } else {
            return;
        };
        let visible = key(cx.entity_id());
        let _ = self.panel.update(cx, |p, cx| {
            if p.fields.visible.contains(&visible)
                && p.prepare(&self.binding, w, cx)
                && let Some((next, value)) =
                    selection(&self.options, &self.checked, indices, select)
                && p.submit(&self.binding, Some(value), cx)
            {
                // 连续按键可先于下一次排版；后一次切换须基于刚提交的值。
                self.checked = next.into();
            }
        });
    }
}

impl ListDelegate for Choices {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.matches.len()
    }

    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        let query = query.to_lowercase();
        self.matches.clear();
        self.matches
            .extend(self.options.iter().enumerate().filter_map(|(i, o)| {
                (query.is_empty() || o.label.to_lowercase().contains(&query)).then_some(i)
            }));
        // use_keyed_state 会通知持有列表的表单，同步刷新列表外的结果数和两个批量按钮。
        cx.notify();
        Task::ready(())
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Option<Self::Item> {
        let i = *self.matches.get(ix.row)?;
        let title = &self.options[i].label;
        let status = if self.checked[i] { "已选" } else { "未选" };
        Some(
            ListItem::new(i)
                .accessibility_label(format!("{title}，{status}"))
                .confirmed(self.checked[i])
                .check_icon(IconName::Check)
                .h(control::HEIGHT)
                .rounded(radius::ITEM)
                .child(div().truncate().child(title.clone())),
        )
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        div().py(space::SM).text_center().child("没有匹配的选项")
    }

    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.cursor = ix;
    }

    fn confirm(&mut self, _: bool, w: &mut Window, cx: &mut Context<ListState<Self>>) {
        self.change(None, w, cx);
    }

    fn cancel(&mut self, w: &mut Window, cx: &mut Context<ListState<Self>>) {
        // List 默认向上冒泡 Esc。先清空搜索，再移回表单，不能直接退回上页。
        cx.stop_propagation();
        if let Some(input) = w.focused_input(cx).and_then(|s| s.as_input().cloned())
            && !input.read(cx).value().is_empty()
        {
            input.update(cx, |s, cx| s.clean(w, cx));
        } else if let Some(panel) = self.panel.upgrade() {
            panel.read(cx).focus.clone().focus(w, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ActionId, Binding, Choices, ListState, SelectOption, SelectValue, Source, Value, selection,
    };
    use gpui::{AppContext as _, TestAppContext, WeakEntity};
    use std::{cell::Cell, rc::Rc};

    #[gpui::test]
    fn search_notifies_the_form_of_result_count_and_batch_actions(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let cx = cx.add_empty_window();
        let toolbar = Rc::new(Cell::new(None));
        let list = cx.update(|w, cx| {
            let rows = Choices {
                panel: WeakEntity::new_invalid(),
                binding: Binding {
                    id: 1,
                    source: Source::Action(1, ActionId::Inline(1)),
                },
                options: (0..11)
                    .map(|i| SelectOption {
                        value: SelectValue::Integer(i),
                        label: if i == 0 {
                            "蓝".into()
                        } else {
                            format!("Red {i}")
                        },
                    })
                    .collect(),
                matches: (0..11).collect(),
                checked: (0..11).map(|i| i == 0).collect(),
                cursor: None,
            };
            let list = cx.new(|cx| ListState::new(rows, w, cx).searchable(true));
            let toolbar = toolbar.clone();
            cx.observe(&list, move |list, cx| {
                let rows = list.read(cx).delegate();
                toolbar.set(Some((
                    rows.matches.len(),
                    rows.can_batch(true),
                    rows.can_batch(false),
                )));
            })
            .detach();
            list
        });
        for (query, expected) in [
            ("red", (10, true, false)),
            ("蓝", (1, false, true)),
            ("无", (0, false, false)),
            ("", (11, true, true)),
        ] {
            cx.update(|w, cx| list.update(cx, |s, cx| s.set_query(query, w, cx)));
            assert_eq!(toolbar.take(), Some(expected), "{query}");
        }
    }

    #[test]
    fn batches_preserve_hidden_choices_and_return_typed_values_in_option_order() {
        let options = [
            SelectValue::String("1".into()),
            SelectValue::Integer(1),
            SelectValue::Integer(0),
        ]
        .map(|value| SelectOption {
            value,
            label: "重复".into(),
        });
        let matching = [0, 2];
        let (all, value) = selection(&options, &[false, true, true], &matching, true).unwrap();
        assert_eq!(
            value,
            Value::Array(vec![
                Value::String("1".into()),
                Value::Integer(1),
                Value::Integer(0)
            ])
        );
        assert!(selection(&options, &all, &matching, true).is_none());
        let (rest, value) = selection(&options, &all, &matching, false).unwrap();
        assert_eq!(value, Value::Array(vec![Value::Integer(1)]));
        assert!(selection(&options, &rest, &[], false).is_none());
        assert_eq!(
            selection(&options, &rest, &[1], false).unwrap().1,
            Value::Array(vec![])
        );
    }
}
