mod choices;

use super::*;
use gpui_base::ColorSwatch;
use gpui_component::{
    Colorize,
    button::Button,
    color_picker::{ColorPicker, ColorPickerState},
};
use island_core::prefs::{
    PrefsInput, PrefsTag, SelectOption, SelectStyle, SelectValue, window::Open,
};

/// 一行只摆常用控件，复杂编辑器占下方整行；独立字段和插件提供的行共用这两部分。
pub(super) struct Control {
    pub(super) trailing: Div,
    pub(super) detail: Option<Div>,
}

impl Control {
    pub(super) fn inline(trailing: Div) -> Self {
        Self {
            trailing,
            detail: None,
        }
    }

    pub(super) fn row(
        self,
        form: &Form,
        id: u64,
        label: &str,
        description: Option<&str>,
        reset: Option<Button>,
        in_card: bool,
    ) -> Div {
        // 复原按钮向左展开，避免首次改值时滑轨和步进按钮在指针下横移。
        let end = row()
            .max_w_full()
            .flex_wrap()
            .justify_end()
            .children(reset)
            .child(self.trailing);
        column()
            .gap_0()
            .flex_shrink_0()
            .whitespace_normal()
            .child(
                setting_row(
                    form.display.body(("label", id), label.to_owned()),
                    description.filter(|d| !d.is_empty()).map(|d| {
                        form.display
                            .caption(form.panel.colors, ("description", id), d.to_owned())
                    }),
                    end,
                )
                .when(in_card, |row| row.p_0().min_h(control::HEIGHT)),
            )
            .when_some(self.detail, |el, detail| {
                el.child(
                    column()
                        .when(!in_card, |d| d.px(space::CARD_X).pb(space::CARD_Y))
                        .child(detail),
                )
            })
    }
}

impl Panel {
    pub(in super::super) fn settings(
        &mut self,
        plugin: &Plugin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let scope = key(("settings", &plugin.id));
        self.fields
            .begin(scope, &self.snapshot, None, self.received);
        let c = self.colors;
        let mut body = column().gap(space::XL);
        if plugin.health.running() && !plugin.listens_to_settings {
            body = body.child(caption(c, "修改设置后会自动重新加载此插件。"));
        }
        let mut form = Form {
            panel: self,
            plugin,
            window,
            cx,
            disabled: false,
            display: DisplayText::default(),
            in_card: false,
            width: Pixels::ZERO,
        };
        let mut specs = plugin.schema.iter().peekable();
        // Header 中仅连续同组的设置共享表面，不对插件声明重新排序。
        while let Some((name, spec)) = specs.next() {
            let mut block = group(c).child(form.managed(scope, name));
            while let Some((name, _)) = specs.next_if(|(_, s)| s.group == spec.group) {
                block = block
                    .child(setting_divider(c))
                    .child(form.managed(scope, name));
            }
            body = body.child(match &spec.group {
                Some(title) => column()
                    .flex_shrink_0()
                    .child(section_header(
                        c,
                        form.display
                            .heading(key((scope, name, "group")), title.clone()),
                    ))
                    .child(block),
                None => block,
            });
        }
        body
    }

    fn replace_edit(&mut self, b: &Binding, w: &mut Window, cx: &mut Context<Self>) -> bool {
        // 显式复原或改选预设可以替换无效草稿，但不能中断输入法正在合成的文本。
        let ids = [b.id, b.edit_id(true)];
        if !self.fields.current(&self.snapshot, b)
            || ids.iter().any(|id| {
                self.fields
                    .edits
                    .get(id)
                    .is_some_and(|e| e.state.read(cx).is_composing())
            })
        {
            return false;
        }
        for id in ids {
            self.discard(id, w, cx);
        }
        self.prepare(b, w, cx)
    }
}

fn choice(value: &SelectValue) -> Value {
    match value {
        SelectValue::String(s) => Value::String(s.clone()),
        SelectValue::Integer(i) => Value::Integer(*i),
    }
}

struct FileButton {
    focus: FocusHandle,
    open: bool,
    reply: Option<(FileTarget, Result<String, &'static str>)>,
}

#[derive(Clone)]
struct FileTarget {
    binding: Binding,
    original: SharedString,
    shown: SharedString,
    directory: bool,
}

impl FileTarget {
    fn accepts(&self, next: &Self) -> bool {
        if self.binding.id != next.binding.id
            || self.shown != next.shown
            || self.directory != next.directory
        {
            return false;
        }
        let (Source::Action(session, old), Source::Action(current, new)) =
            (&self.binding.source, &next.binding.source)
        else {
            return false;
        };
        if session != current {
            return false;
        }
        if self.original == next.original {
            return old == new;
        }
        // 只有此前显示的在途路径可以被确认一次。即使中间页被合并，A→B→A 也会跨过两个版本。
        next.original == self.shown
            && matches!((old, new),
            (ActionId::File { field: a, revision: x }, ActionId::File { field: b, revision: y })
                if a == b && x.checked_add(1) == Some(*y))
    }
}

impl FileButton {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            open: false,
            reply: None,
        }
    }

    fn pick(&mut self, target: FileTarget, w: &mut Window, cx: &mut Context<Self>) {
        // GPUI 按钮默认阻止鼠标移焦，先结束原输入，再让对话框归还焦点给按钮。
        self.focus.focus(w, cx);
        self.open = true;
        let selection = prompt_file(cx, target.directory);
        cx.spawn(async move |weak, cx| {
            let result = selection.await.transpose();
            let _ = weak.update(cx, |state, cx| {
                state.open = false;
                state.reply = result.map(|r| (target, r));
                cx.notify();
            });
        })
        .detach();
    }
}

fn summary(value: &Value) -> String {
    match value {
        Value::Array(a) => format!("数组，{} 项", a.len()),
        Value::Table(t) => format!("表，{} 个键", t.len()),
        Value::String(s) => format!("文本，{} 个字符", s.chars().count()),
        Value::Datetime(s) => s.clone(),
        Value::Bool(v) => v.to_string(),
        Value::Integer(i) => i.to_string(),
        Value::Float(n) => n.to_string(),
    }
}

impl Form<'_, '_> {
    pub(super) fn managed(&mut self, scope: u64, name: &str) -> Div {
        let c = self.panel.colors;
        let Some(spec) = self.plugin.schema.get(name) else {
            return caption(c, format!("未声明的设置：{name}")).text_color(c.warning);
        };
        let current = self.plugin.settings.get(name).unwrap_or(&spec.default);
        let slot = spec.secret_slot(name, current).map(|s| SecretSlot {
            origin: self.plugin.origin.clone(),
            name: s.into(),
        });
        let valid_slot = slot.is_some();
        // 动态页嵌入的托管凭据也不能跨页面复用编辑器。
        let page = valid_slot.then_some(self.panel.fields.page.as_ptr());
        let b = self.binding(
            key((scope, name, discriminant(&spec.kind), &slot, page)),
            Source::Managed(self.plugin.id.clone(), name.into(), slot),
        );
        let pending = self.panel.fields.pending(&b).cloned();
        let value = pending.as_ref().unwrap_or(current);
        let label = &spec.label;
        let control = match (&spec.kind, value) {
            (SettingType::Toggle, Value::Bool(on)) => Control::inline(self.toggle(&b, label, *on)),
            (SettingType::Slider(bounds), v) if let Some(n) = v.as_number() => self.numeric(
                &b,
                label,
                Scale::managed(n, bounds),
                bounds.unit.as_deref(),
                true,
            ),
            (SettingType::Number(bounds), v) if let Some(n) = v.as_number() => self.numeric(
                &b,
                label,
                Scale::managed(n, bounds),
                bounds.unit.as_deref(),
                false,
            ),
            (SettingType::Select { options, style }, v) => {
                self.select(&b, label, options, v, *style)
            }
            (SettingType::Text { placeholder, .. }, Value::String(s)) => {
                self.text(&b, label, s, placeholder.as_deref(), None)
            }
            (
                SettingType::Tags {
                    item_type, unit, ..
                },
                Value::Array(items),
            ) => self.tags(
                &b,
                label,
                items.as_slice().into(),
                Some(*item_type),
                unit.as_deref(),
            ),
            (SettingType::Color { presets }, Value::String(s)) => {
                self.palette(&b, label, s, presets.iter().filter_map(|s| parse_color(s)))
            }
            (SettingType::SecretRef { placeholder }, _) if valid_slot => self.secret(
                &b,
                label,
                self.plugin.secrets.contains(name),
                None,
                placeholder.as_deref(),
                b.source.clone(),
            ),
            (SettingType::Custom, v) => Control::inline(
                row()
                    .flex_wrap()
                    .child(self.display.caption(c, ("custom", b.id), summary(v)))
                    .child(
                        self.panel
                            .action(
                                b.id,
                                "打开 config.toml",
                                Command::Open(Open::Config),
                                self.cx,
                            )
                            .disabled(self.disabled),
                    ),
            ),
            _ => Control::inline(caption(c, "设置值与 Header 声明不符").text_color(c.warning)),
        };
        let modified = value != &spec.default && !matches!(spec.kind, SettingType::Custom);
        control.row(
            self,
            b.id,
            label,
            spec.description.as_deref(),
            modified.then(|| self.reset(b, label)),
            self.in_card,
        )
    }

    pub(super) fn dynamic_input(
        &mut self,
        b: &Binding,
        label: &str,
        field: &PrefsInput,
    ) -> Control {
        let pending = self.panel.fields.pending(b).cloned();
        let text = match &pending {
            Some(Value::String(s)) => Some(s),
            _ => None,
        };
        match field {
            PrefsInput::Toggle(on) => Control::inline(self.toggle(b, label, *on)),
            PrefsInput::Slider { value, bounds } | PrefsInput::Number { value, bounds } => self
                .numeric(
                    b,
                    label,
                    Scale::dynamic(*value, None, bounds),
                    bounds.unit.as_deref(),
                    matches!(field, PrefsInput::Slider { .. }),
                ),
            PrefsInput::Select { value, options } => {
                let style = if options.len() <= 4 {
                    SelectStyle::Segmented
                } else {
                    SelectStyle::Dropdown
                };
                self.select(
                    b,
                    label,
                    options,
                    &pending.unwrap_or_else(|| choice(value)),
                    style,
                )
            }
            PrefsInput::SearchSelect {
                value,
                options,
                searchable,
            } => self.search_select(b, label, options, value.as_ref(), pending, *searchable),
            PrefsInput::MultiSelect {
                value,
                options,
                searchable,
            } => self.multiselect(b, label, options, value, pending, *searchable),
            PrefsInput::Text {
                value,
                placeholder,
                validation_error,
            } => self.text(
                b,
                label,
                text.unwrap_or(value),
                placeholder.as_deref(),
                validation_error.as_deref(),
            ),
            PrefsInput::Textarea { value, placeholder } => Control {
                trailing: row(),
                detail: Some(self.edit(
                    b,
                    Entry::Textarea,
                    label,
                    text.unwrap_or(value).clone(),
                    placeholder.as_deref().unwrap_or_default(),
                )),
            },
            PrefsInput::TimePicker { value, placeholder } => {
                self.time_picker(b, label, text.unwrap_or(value), placeholder.as_deref())
            }
            PrefsInput::FilePicker {
                value,
                placeholder,
                directory,
            } => self.file_picker(
                b,
                label,
                value,
                text.map(String::as_str),
                placeholder.as_deref(),
                *directory,
            ),
            PrefsInput::Tags(items) => {
                let values = match pending {
                    Some(Value::Array(items)) => items.into(),
                    _ => items
                        .iter()
                        .map(|v| match v {
                            PrefsTag::String(s) => Value::String(s.clone()),
                            PrefsTag::Integer(n) => Value::Integer(*n),
                            PrefsTag::Float(f) => Value::Float(*f),
                        })
                        .collect(),
                };
                self.tags(b, label, values, None, None)
            }
            PrefsInput::Color { value, presets } => {
                let text = match pending {
                    Some(Value::String(s)) => s,
                    _ => color(*value).to_hex(),
                };
                self.palette(b, label, &text, presets.iter().copied())
            }
        }
    }

    fn time_picker(&self, b: &Binding, label: &str, value: &str, hint: Option<&str>) -> Control {
        // 两列选项固定，重绘时直接复用 GPUI 线程上的列表。
        thread_local! {
            static PARTS: [std::rc::Rc<[SharedString]>; 2] = [24, 60].map(|count| {
                (0..count).map(|n| SharedString::from(format!("{n:02}"))).collect()
            });
        }

        fn clock(value: &str) -> Option<[usize; 2]> {
            let (h, m) = value.split_once(':')?;
            let (h, m) = (h.parse().ok()?, m.parse().ok()?);
            (h < 24 && m < 60).then_some([h, m])
        }

        let current = clock(value);
        let part = |i: usize, name: &str| {
            let id = key((b.id, name));
            let labels = PARTS.with(|parts| parts[i].clone());
            let count = labels.len();
            let b = b.clone();
            let choose = self.cx.listener(move |p, &index: &usize, w, cx| {
                if index >= count || !p.prepare(&b, w, cx) {
                    return;
                }
                // 两次选择之间可能尚未重绘。另一段优先沿用在途值，首次选择时补零。
                let mut time = match p.fields.pending(&b) {
                    Some(Value::String(s)) => clock(s),
                    _ => current,
                }
                .unwrap_or_default();
                time[i] = index;
                let [h, m] = time;
                p.submit(&b, Some(Value::String(format!("{h:02}:{m:02}"))), cx);
            });
            div().w(field::TIME_PART).child(search_combo(
                id,
                format!("{label}，{name}"),
                labels,
                current.map(|time| time[i]),
                self.locked(),
                false,
                move |index, w, cx| choose(&index, w, cx),
            ))
        };
        let picker = row()
            .gap(space::XS)
            .child(part(0, "小时"))
            .child(":")
            .child(part(1, "分钟"));
        Control::inline(
            row()
                .flex_wrap()
                .justify_end()
                .max_w_full()
                .when_some(hint.filter(|_| value.is_empty()), |r, hint| {
                    r.child(
                        self.display
                            .caption(self.panel.colors, ("time-hint", b.id), hint.to_owned())
                            .max_w(field::TEXT_MAX),
                    )
                })
                .child(picker),
        )
    }

    fn file_picker(
        &mut self,
        b: &Binding,
        label: &str,
        value: &str,
        pending: Option<&str>,
        hint: Option<&str>,
        directory: bool,
    ) -> Control {
        let locked = self.locked();
        let id = key((b.id, "file", directory, locked));
        let trigger = self
            .window
            .use_keyed_state(id, self.cx, |_, cx| FileButton::new(cx));
        let original = SharedString::from(value);
        let shown = pending.map_or_else(|| original.clone(), SharedString::from);
        let target = FileTarget {
            binding: b.clone(),
            original,
            shown: shown.clone(),
            directory,
        };
        // 回执可能先于新快照的排版到达。由原按钮取走，排版完成后再核对焦点和当前绑定。
        if trigger.read(self.cx).reply.is_some()
            && let Some((old, result)) = trigger.update(self.cx, |s, _| s.reply.take())
            && old.accepts(&target)
        {
            let binding = b.clone();
            let focus = trigger.read(self.cx).focus.clone();
            self.cx.defer_in(self.window, move |p, w, cx| {
                if !focus.is_rendered(w)
                    || !focus.is_focused(w)
                    || w.has_active_dialog(cx)
                    || !p.fields.current(&p.snapshot, &binding)
                {
                    return;
                }
                match result {
                    Ok(path) => {
                        p.submit(&binding, Some(Value::String(path)), cx);
                    }
                    Err(message) => {
                        p.error = Some(message.into());
                        cx.notify();
                    }
                }
            });
        }
        let noun = if directory { "文件夹" } else { "文件" };
        let pick = button(b.id, format!("选择{noun}"))
            .accessibility_label(format!("为“{label}”选择{noun}"))
            .track_focus(&trigger.read(self.cx).focus)
            .disabled(locked)
            .when(!shown.is_empty(), |btn| btn.tooltip(shown.clone()))
            .on_click(self.cx.listener(move |p, _, w, cx| {
                let state = trigger.read(cx);
                if state.open
                    || state.reply.is_some()
                    || w.has_active_dialog(cx)
                    || !p.prepare(&target.binding, w, cx)
                {
                    return;
                }
                trigger.update(cx, |state, cx| state.pick(target.clone(), w, cx));
            }));
        let preview = if shown.is_empty() {
            hint.unwrap_or(if directory {
                "未选择文件夹"
            } else {
                "未选择文件"
            })
            .into()
        } else {
            shown
        };
        Control::inline(
            row()
                .max_w_full()
                .flex_wrap()
                .justify_end()
                .child(
                    self.display
                        .caption(self.panel.colors, ("path", b.id), preview)
                        .max_w(field::TEXT_MAX)
                        // 省略号会让布局与原文的字节位置不再对应，长路径改为换行以支持拖选。
                        .whitespace_normal(),
                )
                .child(pick),
        )
    }

    pub(super) fn reset(&self, b: Binding, label: &str) -> Button {
        icon_button(
            key((b.id, "reset")),
            "\u{e7a7}",
            format!("恢复“{label}”的默认值"),
        )
        .disabled(self.locked())
        .on_click(self.cx.listener(move |p, _, w, cx| {
            if p.replace_edit(&b, w, cx) {
                p.submit(&b, None, cx);
            }
        }))
    }

    pub(super) fn toggle(&self, b: &Binding, label: &str, on: bool) -> Div {
        let checked = match self.panel.fields.pending(b) {
            Some(Value::Bool(v)) => *v,
            _ => on,
        };
        let b = b.clone();
        toggle(
            b.id,
            label.to_owned(),
            checked,
            self.locked(),
            self.cx.listener(move |p, &on, w, cx| {
                if p.prepare(&b, w, cx) {
                    p.submit(&b, Some(Value::Bool(on)), cx);
                }
            }),
        )
    }

    fn select(
        &mut self,
        b: &Binding,
        label: &str,
        options: &[SelectOption],
        value: &Value,
        style: SelectStyle,
    ) -> Control {
        let values: Vec<_> = options.iter().map(|o| choice(&o.value)).collect();
        let Some(selected) = values.iter().position(|v| v == value) else {
            let c = self.panel.colors;
            return Control::inline(caption(c, "当前选项已移除").text_color(c.warning));
        };
        let id = options.iter().fold(b.id, |id, o| match &o.value {
            SelectValue::Integer(n) => key((id, "int", n, &o.label)),
            SelectValue::String(s) => key((id, "str", s, &o.label)),
        });
        self.panel.fields.visible.insert(id);
        let b = b.clone();
        let choose = self.cx.listener(move |p, &i: &usize, w, cx| {
            // 弹出列表能跨快照停留。选项替换或字段隐藏后，旧下标失效。
            if let Some(value) = values.get(i)
                && p.fields.visible.contains(&id)
                && p.prepare(&b, w, cx)
            {
                p.submit(&b, Some(value.clone()), cx);
            }
        });
        let change = move |i, w: &mut Window, cx: &mut App| choose(&i, w, cx);
        let labels = options.iter().map(|o| o.label.clone().into()).collect();
        Control::inline(if style == SelectStyle::Segmented && !self.locked() {
            div()
                .w((field::SEGMENT * options.len()).clamp(field::SELECT_MIN, field::SELECT_MAX))
                .max_w_full()
                .child(selector(id, labels, selected, change))
        } else {
            combo(
                id,
                label.to_owned(),
                labels,
                selected,
                self.locked(),
                change,
            )
        })
    }

    fn expander(
        &mut self,
        b: &Binding,
        label: &str,
        preview: impl IntoElement,
        editor: impl FnOnce(&mut Self) -> Div,
    ) -> Control {
        let (open, button) = self.disclosure(b.id, label, false);
        Control {
            trailing: row().max_w_full().child(preview).child(button),
            detail: open.then(|| editor(self)),
        }
    }

    pub(super) fn disclosure(&mut self, field: u64, label: &str, section: bool) -> (bool, Button) {
        let id = key((field, "expand", section));
        let fields = &mut self.panel.fields;
        if !self.disabled {
            fields.visible.insert(id);
        }
        // 分节默认展开，编辑器默认收起，只记录相对默认状态的切换。
        let open = section != (!self.disabled && fields.disclosures.contains(&id));
        let (glyph, verb) = if open {
            ("\u{e70e}", "收起")
        } else if section {
            ("\u{e70d}", "展开")
        } else {
            ("\u{e70d}", "编辑")
        };
        let button = icon_button(id, glyph, format!("{verb}{label}"))
            .aria_expanded(open)
            .disabled(self.disabled)
            .on_click(self.cx.listener(move |p, _, w, cx| {
                if !p.fields.visible.contains(&id) || !p.blur_field(w, cx) {
                    return;
                }
                if open
                    && p.fields.edits.values().any(|e| {
                        (section || e.binding.id == field)
                            && (e.dirty || e.state.read(cx).is_composing())
                    })
                {
                    return;
                }
                if !p.fields.disclosures.remove(&id) {
                    p.fields.disclosures.insert(id);
                }
                cx.notify();
            }));
        (open, button)
    }

    fn text(
        &mut self,
        b: &Binding,
        label: &str,
        text: &str,
        hint: Option<&str>,
        error: Option<&str>,
    ) -> Control {
        let c = self.panel.colors;
        let preview = if text.is_empty() {
            hint.unwrap_or("未填写")
        } else {
            text
        };
        let summary = column()
            .gap(space::XXS)
            .max_w(field::TEXT_MAX)
            .child(
                self.display
                    .caption(c, ("text-preview", b.id), preview.to_owned())
                    .whitespace_normal()
                    .line_clamp(typography::SUMMARY_LINES),
            )
            .children(error.map(|e| {
                self.display
                    .caption(c, ("validation", b.id), e.to_owned())
                    .text_color(c.danger)
            }));
        self.expander(b, label, summary, |form| {
            form.edit(
                b,
                Entry::Text,
                label,
                text.to_owned(),
                hint.unwrap_or_default(),
            )
        })
    }

    pub(super) fn secret(
        &mut self,
        b: &Binding,
        label: &str,
        saved: bool,
        masked: Option<&str>,
        hint: Option<&str>,
        clear: Source,
    ) -> Control {
        let status = if saved {
            masked.unwrap_or("已保存")
        } else {
            "未设置"
        };
        let preview = caption(self.panel.colors, status.to_owned()).max_w(field::SECRET_MAX);
        self.expander(b, label, preview, |form| {
            let hint = hint.unwrap_or(if saved {
                "输入新凭据以替换"
            } else {
                "输入凭据"
            });
            let input = form.edit(b, Entry::Secret, label, String::new(), hint);
            let title = format!("清除“{label}”的凭据？");
            input.when(saved, |el| {
                let clear = form.binding(b.id, clear);
                el.child(
                    row().justify_end().child(
                        button(key((clear.id, "clear")), "清除凭据")
                            .disabled(form.locked())
                            .on_click(form.cx.listener(move |p, _, w, cx| {
                                if p.replace_edit(&clear, w, cx) {
                                    p.confirm_field(
                                        &clear,
                                        (
                                            title.clone(),
                                            "清除后，需要重新输入凭据才能使用相关功能。".into(),
                                            "清除",
                                        ),
                                        clear.secret(None),
                                        w,
                                        cx,
                                    );
                                }
                            })),
                    ),
                )
            })
        })
    }

    fn palette(
        &mut self,
        b: &Binding,
        label: &str,
        text: &str,
        presets: impl Iterator<Item = Color>,
    ) -> Control {
        let c = self.panel.colors;
        let Some(current) = parse_color(text) else {
            return Control::inline(caption(c, "颜色格式不正确").text_color(c.warning));
        };
        let preview = row()
            .child(
                div()
                    .size(field::SWATCH)
                    .rounded(radius::CONTROL)
                    .border(stroke::LINE)
                    .border_color(c.line)
                    .bg(color(current)),
            )
            .child(self.display.caption(c, ("color", b.id), text.to_owned()));
        self.expander(b, label, preview, |form| {
            let input = form.edit(b, Entry::Color, label, text.to_owned(), "#RRGGBB");
            let selected = parse_color(&form.panel.fields.edits[&b.id].state.read(form.cx).value())
                .unwrap_or(current);
            let mut line = row().flex_wrap().child(input.w(field::COLOR));
            if !form.locked() {
                line = line.child(form.picker(b, label, selected));
            }
            line = line.child(form.display.caption(
                c,
                ("contrast", b.id),
                format!("黑底对比度 {:.2}:1", selected.contrast_on_black()),
            ));
            let mut seen = HashSet::new();
            let mut presets = presets.filter(|v| seen.insert(*v)).peekable();
            let mut body = column().child(line);
            if presets.peek().is_some() {
                body = body.child(row().flex_wrap().children(presets.map(|swatch| {
                    let b = b.clone();
                    let id = key((b.id, swatch));
                    let rgb = color(swatch);
                    let apply = form.cx.listener(move |p, _: &ClickEvent, w, cx| {
                        if p.replace_edit(&b, w, cx) {
                            p.submit(&b, Some(Value::String(rgb.to_hex())), cx);
                        }
                    });
                    let chosen = swatch == selected;
                    focus_target(ColorSwatch::new(id, rgb))
                        .selected(chosen)
                        .disabled(form.locked())
                        .size(field::PRESET)
                        .rounded(radius::CONTROL)
                        .border(stroke::STRONG)
                        .border_color(if chosen { c.accent } else { c.line })
                        .focus_visible(|s| s.border_color(c.text))
                        .bg(rgb)
                        .on_click(move |_, e, w, cx| apply(e, w, cx))
                })));
            }
            body
        })
    }

    fn picker(&mut self, b: &Binding, label: &str, current: Color) -> Div {
        let rgb = color(current);
        let weak = self.cx.weak_entity();
        let b = b.clone();
        let picker = self.window.use_keyed_state(
            ("picker", b.id),
            self.cx,
            |w, cx: &mut Context<ColorPickerState>| {
                // 取色面板的滑条会连续改变值。只在关闭时提交一次，避免触发多次热重载。
                let mut initial = None;
                cx.observe_in(&cx.entity(), w, move |picker, _, w, cx| {
                    if picker.is_open() {
                        initial = initial.or(picker.value());
                    } else if let (Some(start), Some(mut value)) = (initial.take(), picker.value())
                    {
                        // Settings 只接受六位 RGB，不携带取色器的透明度。
                        value.a = 1.;
                        if value.to_hex() != start.to_hex() {
                            let _ = weak.update(cx, |p, cx| {
                                if p.fields.visible.contains(&b.id) && p.replace_edit(&b, w, cx) {
                                    p.submit(&b, Some(Value::String(value.to_hex())), cx);
                                }
                            });
                        }
                    }
                })
                .detach();
                ColorPickerState::new(w, cx).default_value(rgb)
            },
        );
        let state = picker.read(self.cx);
        if !state.is_open() && state.value() != Some(rgb) {
            picker.update(self.cx, |s, cx| s.set_value(rgb, self.window, cx));
        }
        focus_target(row())
            .child(ColorPicker::new(&picker).accessibility_label(format!("选择{label}")))
    }

    fn tags(
        &mut self,
        b: &Binding,
        label: &str,
        values: Arc<[Value]>,
        kind: Option<TagItemType>,
        unit: Option<&str>,
    ) -> Control {
        let c = self.panel.colors;
        let id = b.id;
        let preview = self
            .display
            .caption(c, ("tags", b.id), format!("{} 项", values.len()));
        self.expander(b, label, preview, |form| {
            let list = List {
                binding: b.clone(),
                values: values.clone(),
            };
            let mut body = column().gap(space::XS);
            let mut occurrences = HashMap::<u64, usize>::new();
            for (i, value) in values.iter().enumerate() {
                let text = match value {
                    Value::String(s) => s.clone(),
                    _ => summary(value),
                } + unit.unwrap_or_default();
                // 排序时焦点跟随值，类型和重复次数用来区分同名标签。
                let identity = key((id, &text, discriminant(value)));
                let count = occurrences.entry(identity).or_default();
                *count += 1;
                let item = key((identity, *count));
                let remove = list.clone();
                let entry = row()
                    .rounded(radius::CONTROL)
                    .hover(|s| s.bg(c.hover))
                    .child(form.grip(&list, item, i, &text))
                    .child(
                        form.display
                            .body(("tag", item), text.clone())
                            .flex_1()
                            .whitespace_normal(),
                    )
                    .child(
                        icon_button(key((item, "remove")), "\u{e711}", format!("移除{text}"))
                            .disabled(form.locked())
                            .on_click(form.cx.listener(move |p, _, w, cx| {
                                remove.change(i, None, p, w, cx);
                            })),
                    );
                body = body.child(form.drop_target(entry, &list, i));
            }
            // 动态标签可混合类型，不能把用户输入的文本「001」自动变成数字。
            let numeric = form.panel.fields.number_tags.contains(&id);
            let mut add = row().flex_wrap().mt(space::XS);
            if kind.is_none() && !form.locked() {
                let change = form.cx.listener(move |p, &n: &usize, w, cx| {
                    if p.fields.visible.contains(&id) && p.blur_field(w, cx) {
                        if n == 1 {
                            p.fields.number_tags.insert(id);
                        } else {
                            p.fields.number_tags.remove(&id);
                        }
                        cx.notify();
                    }
                });
                add = add.child(div().w(field::TAG).child(selector(
                    key((id, "type")),
                    vec!["文本".into(), "数字".into()],
                    usize::from(numeric),
                    move |i, w, cx| change(&i, w, cx),
                )));
            }
            let kind = kind.unwrap_or(if numeric {
                TagItemType::Float
            } else {
                TagItemType::String
            });
            let input = form.edit(
                b,
                Entry::Tag(values, kind),
                label,
                String::new(),
                "输入标签，按 Enter 添加",
            );
            body.child(
                add.child(input.flex_1().min_w(field::TAG)).child(
                    icon_button(key((id, "add")), "\u{e710}", "添加标签")
                        .disabled(form.locked())
                        .on_click(form.cx.listener(move |p, _, w, cx| {
                            p.edit_event(id, &InputEvent::Blur, w, cx);
                        })),
                ),
            )
        })
    }
}

#[derive(Clone)]
pub(super) struct List {
    pub(super) binding: Binding,
    pub(super) values: Arc<[Value]>,
}

impl List {
    fn slot(&self, i: usize) -> u64 {
        // 集合按显示顺序排版，在途顺序可能与快照不同；同一位置换了实体也要撤销旧手柄。
        let name = match self.values.get(i) {
            Some(Value::String(name)) => Some(name),
            _ => None,
        };
        key(("reorder", &self.binding, i, name))
    }

    fn movable(&self, fields: &Fields, from: usize, to: usize) -> bool {
        // 移除再插入会移动区间内的每一行。拖放和方向键都不能挤动禁用项。
        (from.min(to)..=from.max(to)).all(|i| fields.visible.contains(&self.slot(i)))
    }

    fn change(
        &self,
        from: usize,
        to: Option<usize>,
        panel: &mut Panel,
        w: &mut Window,
        cx: &mut Context<Panel>,
    ) {
        if to.is_some_and(|i| i == from || !self.movable(&panel.fields, from, i))
            || !panel.prepare(&self.binding, w, cx)
        {
            return;
        }
        let latest = panel.fields.items(&self.binding, &self.values);
        // 失焦可能刚追加一项；原来的前缀还在才可沿用旧下标。
        if !latest.starts_with(&self.values)
            || from >= latest.len()
            || to.is_some_and(|i| i >= latest.len())
        {
            return;
        }
        let mut values = latest.to_vec();
        let item = values.remove(from);
        if let Some(i) = to {
            values.insert(i, item);
        }
        panel.submit(&self.binding, Some(Value::Array(values)), cx);
    }
}

#[derive(Clone)]
struct Drag {
    panel: WeakEntity<Panel>,
    list: List,
    from: usize,
}

impl Drag {
    fn movable(&self, to: usize, cx: &App) -> bool {
        self.panel
            .upgrade()
            .is_some_and(|p| self.list.movable(&p.read(cx).fields, self.from, to))
    }
}

impl Render for Drag {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.movable(self.from, cx) {
            // GPUI 排版拖动视图时暂时取走了拖动对象，归还后再撤销，避免重新启用时复活。
            cx.defer_in(w, |_, w, cx| {
                cx.stop_active_drag(w);
            });
        }
        Empty
    }
}

impl Form<'_, '_> {
    pub(super) fn grip(
        &self,
        list: &List,
        item: u64,
        from: usize,
        label: &str,
    ) -> impl IntoElement + use<> {
        let c = self.panel.colors;
        let list = list.clone();
        let drag = Drag {
            panel: self.cx.weak_entity(),
            list: list.clone(),
            from,
        };
        focus_target(row())
            .id(key((item, "grip")))
            .size(control::HEIGHT)
            .rounded(radius::CONTROL)
            .justify_center()
            .text_color(c.secondary)
            .child(icon("\u{e700}"))
            .when(!self.locked(), |el| {
                el.focusable()
                    .tab_stop(true)
                    .role(Role::ListItem)
                    .aria_label(format!("{label}，拖动或按方向键排序"))
                    .cursor(CursorStyle::OpenHand)
                    .focus_visible(|s| s.border(stroke::LINE).border_color(c.accent))
                    .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
                    .on_key_down(self.cx.listener(move |p, e: &KeyDownEvent, w, cx| {
                        let to = match e.keystroke.key.as_str() {
                            "left" | "up" => from.saturating_sub(1),
                            "right" | "down" => from + 1,
                            _ => return,
                        };
                        list.change(from, Some(to), p, w, cx);
                        cx.stop_propagation();
                    }))
            })
    }

    pub(super) fn drop_target(&mut self, entry: Div, list: &List, to: usize) -> Div {
        if self.locked() {
            return entry;
        }
        self.panel.fields.visible.insert(list.slot(to));
        let list = list.clone();
        let id = list.binding.id;
        let c = self.panel.colors;
        entry
            .drag_over::<Drag>(move |s, drag, _, cx| {
                if drag.list.binding.id == id && drag.movable(to, cx) {
                    s.bg(c.pressed)
                } else {
                    s
                }
            })
            .on_drop(self.cx.listener(move |p, drag: &Drag, w, cx| {
                if key(&drag.list.binding) == key(&list.binding)
                    && list.values.starts_with(&drag.list.values)
                {
                    list.change(drag.from, Some(to), p, w, cx);
                }
            }))
    }
}

fn prompt_file(
    cx: &App,
    directory: bool,
) -> impl Future<Output = Result<Option<String>, &'static str>> + use<> {
    let selection = cx.prompt_for_paths(PathPromptOptions {
        files: !directory,
        directories: directory,
        multiple: false,
        prompt: None,
    });
    async move {
        let paths = match selection.await {
            Ok(Ok(Some(paths))) => paths,
            Ok(Ok(None)) => return Ok(None),
            _ => return Err("无法打开文件选择器"),
        };
        // Lua 路径必须原样传递，不能以替代字符悄悄指向另一个文件。
        let [path] = paths.as_slice() else {
            return Err(if directory {
                "请选择一个文件夹"
            } else {
                "请选择一个文件"
            });
        };
        let path = path
            .to_str()
            .filter(|s| !s.is_empty())
            .ok_or("无法读取所选文件的路径")?;
        Ok(Some(path.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ActionId, Binding, Fields, FileButton, FileTarget, List, Source, Value, prompt_file,
    };
    use gpui::{AppContext as _, TestAppContext};

    #[gpui::test]
    fn file_reply_survives_blur_only_for_the_same_named_field_and_path(cx: &mut TestAppContext) {
        let target = |field, revision, original: &'static str, shown: &'static str| FileTarget {
            binding: Binding {
                id: 1,
                source: Source::Action(2, ActionId::File { field, revision }),
            },
            original: original.into(),
            shown: shown.into(),
            directory: false,
        };
        let trigger = cx.new(FileButton::new);
        let cx = cx.add_empty_window();
        cx.update(|w, cx| trigger.update(cx, |s, cx| s.pick(target(3, 0, "a", "a"), w, cx)));
        cx.simulate_path_prompt_response(|_| Some(vec!["c".into()]));
        cx.run_until_parked();
        let (reply, result) = trigger.update(cx, |s, _| s.reply.take().unwrap());
        assert_eq!(result.as_deref(), Ok("c"));
        assert!(reply.accepts(&target(3, 0, "a", "a")));
        assert!(!reply.accepts(&target(3, 2, "a", "a")));
        assert!(!reply.accepts(&target(4, 0, "a", "a")));
        let pending = target(3, 0, "a", "b");
        assert!(pending.accepts(&target(3, 1, "b", "b")));
        assert!(!pending.accepts(&target(3, 1, "external", "b")));
        assert!(!pending.accepts(&target(3, 2, "a", "b")));
        assert!(!pending.accepts(&target(3, 3, "b", "b")));
        // 第二次选择先回到窗口时，命令还需在插件执行处核对在途路径。
        let mut fields = Fields::default();
        fields.submitted(
            &Default::default(),
            &pending.binding,
            Some(Value::String("b".into())),
            1,
        );
        let super::Command::Action { event, .. } =
            fields.input_command(&pending.binding, Some(Value::String("c".into())))
        else {
            panic!()
        };
        assert!(matches!(event.id,
            ActionId::FileAfter { field: 3, revision: 0, ref pending } if **pending == *"b"));
        assert_eq!(event.payload, Some(Value::String("c".into())));
        let mut changed = reply.clone();
        changed.binding.source = Source::Action(
            4,
            ActionId::File {
                field: 3,
                revision: 0,
            },
        );
        assert!(!reply.accepts(&changed));
        changed.binding.source = Source::Action(2, ActionId::Inline(7));
        assert!(!reply.accepts(&changed));
        let mut folder = target(3, 0, "a", "a");
        folder.directory = true;
        assert!(!reply.accepts(&folder));
    }

    #[test]
    fn reorder_checks_both_ends_and_cannot_shift_a_disabled_row() {
        let mut fields = Fields::default();
        let list = List {
            binding: fields.bind(1, Source::Action(1, ActionId::Named("order".into()))),
            values: ["A", "B", "C"].map(|s| Value::String(s.into())).into(),
        };
        fields.visible.extend((0..3).map(|i| list.slot(i)));
        assert!(list.movable(&fields, 0, 1));
        fields.visible.remove(&list.slot(0));
        assert!(!list.movable(&fields, 0, 1));
        assert!(!list.movable(&fields, 1, 0));
        assert!(list.movable(&fields, 1, 2));
        fields.visible.insert(list.slot(0));
        fields.visible.remove(&list.slot(1));
        assert!(!list.movable(&fields, 2, 0));
    }

    #[gpui::test]
    async fn file_prompt_distinguishes_cancel_from_a_single_path(cx: &mut TestAppContext) {
        let cancelled = cx.update(|cx| prompt_file(cx, false));
        cx.simulate_path_prompt_response(|options| {
            assert!(options.files && !options.directories && !options.multiple);
            None
        });
        assert_eq!(cancelled.await, Ok(None));

        let picked = cx.update(|cx| prompt_file(cx, false));
        let path = r"C:\用户\a b.txt";
        cx.simulate_path_prompt_response(|_| Some(vec![path.into()]));
        assert_eq!(picked.await, Ok(Some(path.to_owned())));

        let folder = cx.update(|cx| prompt_file(cx, true));
        cx.simulate_path_prompt_response(|options| {
            assert!(!options.files && options.directories && !options.multiple);
            Some(vec![r"C:\用户\项目 文件夹".into()])
        });
        assert_eq!(folder.await, Ok(Some(r"C:\用户\项目 文件夹".into())));
    }
}
