//! 插件业务构件。标题、操作和字段按声明组合，页面与动作都由当前会话提供。
mod charts;
mod navigation;

use super::*;
use controls::{Control, List};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    progress::Progress,
};
use island_core::prefs::{
    Action as PrefsAction, ActionStyle, Badge, Empty as EmptyState, EntityItem, Meter, PrefsAxis,
    PrefsGap, PrefsInput, PrefsNode as Node, PrefsTone, SymbolId,
};

fn identity(node: &Node, page: &Weak<PrefsPage>) -> u64 {
    // 显式身份取代可变文案，但不能跨字段类型、动作或凭据页面复用编辑器。
    let id = node.id();
    let kind = (discriminant(node.content()), id, node.disabled());
    match node.content() {
        // 文件路径确认只推进投递版本，不能丢掉按钮焦点或中断下一次选择。
        Node::Input {
            on_change: ActionId::File { field, .. },
            ..
        } => key((kind, "file", field)),
        Node::Input {
            label,
            field,
            on_change,
        } => key((
            kind,
            id.is_none().then_some(label),
            discriminant(field),
            on_change,
        )),
        Node::SecretInput {
            label, on_change, ..
        } => key((kind, label, on_change, page.as_ptr())),
        Node::RangePair { on_change, .. } => key((kind, on_change)),
        Node::Collection { on_reorder, .. } => key((kind, on_reorder)),
        Node::TemplatePicker { on_select, .. } => key((kind, on_select)),
        Node::ManagedSetting { key: name } => key((kind, name)),
        _ if id.is_some() => key(kind),
        Node::Row {
            title, trailing, ..
        } => key((kind, title, trailing.as_deref().map(|n| identity(n, page)))),
        Node::Section { title, .. } | Node::Tree { title, .. } => key((kind, title)),
        Node::Card { title, .. } | Node::ManagedSettingsSection { title, .. } => key((kind, title)),
        Node::Action(a) => key((kind, &a.on_click, &a.label)),
        _ => key(kind),
    }
}

fn child_ids(scope: u64, page: &Weak<PrefsPage>, nodes: &[Node]) -> Vec<u64> {
    // 普通命名输入可跨重建保留草稿；重名项和凭据只能在本页复用。
    let mut counts = HashMap::<_, usize>::new();
    let mut ids: Vec<_> = nodes.iter().map(|node| identity(node, page)).collect();
    for id in &ids {
        *counts.entry(*id).or_default() += 1;
    }
    for (index, id) in ids.iter_mut().enumerate() {
        let duplicate = (counts[id] > 1).then_some((page.as_ptr(), index));
        *id = key((scope, *id, duplicate));
    }
    ids
}

fn trailing_id(id: u64, tail: Option<&Node>, page: &Weak<PrefsPage>) -> u64 {
    key((id, tail.map(|n| identity(n, page))))
}

fn business_views<'a>(
    plugin: &Plugin,
    session: &Session,
    page: &'a PrefsPage,
) -> impl Iterator<Item = (u64, &'a [Node], &'a [PrefsAction])> {
    let root = key((&plugin.id, plugin.generation, session.id));
    // 标题和内联动作随重建变化；编辑器只跟随插件线程确认的草稿身份。
    let draft = page.subview.iter().map(move |s| {
        (
            key((root, "draft", s.draft_id)),
            s.children.as_slice(),
            s.footer_actions.as_slice(),
        )
    });
    draft.chain(page.tabs.iter().map(move |t| {
        (
            key((root, "tab", &t.id)),
            t.children.as_slice(),
            t.actions.as_slice(),
        )
    }))
}

impl Fields {
    pub(super) fn revoke_inputs(&mut self, snapshot: &Snapshot) {
        let Some(session) = &snapshot.session else {
            self.inputs.clear();
            return;
        };
        let Some(page) = session
            .page
            .as_ref()
            .filter(|_| snapshot.config_error.is_none())
        else {
            self.inputs.clear();
            return;
        };
        let weak = Arc::downgrade(page);
        if self.page.ptr_eq(&weak) {
            return;
        }
        let Some(plugin) = snapshot.plugins.iter().find(|p| p.id == session.plugin) else {
            self.inputs.clear();
            return;
        };
        // 仅在有在途输入且声明更新时核对整页。未选中的子页和折叠分节不在 visible 中。
        let mut old = mem::take(&mut self.inputs);
        let mut keep = |id| {
            if let Some(value) = old.remove(&id) {
                self.inputs.insert(id, value);
            }
        };
        for (scope, nodes, _) in business_views(plugin, session, page) {
            for (node, id) in nodes.iter().zip(child_ids(scope, &weak, nodes)) {
                enabled_inputs(id, node, &weak, &mut keep);
            }
        }
    }
}

fn enabled_inputs(id: u64, node: &Node, page: &Weak<PrefsPage>, keep: &mut impl FnMut(u64)) {
    if node.disabled() {
        return;
    }
    let mut toggle = |id, item: &EntityItem| {
        if !item.disabled
            && let Some(a) = &item.on_toggle
        {
            keep(key((id, "toggle", a)));
        }
    };
    match node.content() {
        Node::Input { .. } | Node::RangePair { .. } => keep(id),
        Node::Stack { children, .. }
        | Node::Grid { children, .. }
        | Node::Card { children, .. }
        | Node::Tree { children, .. }
        | Node::Section { children, .. } => {
            for (child, id) in children.iter().zip(child_ids(id, page, children)) {
                enabled_inputs(id, child, page, keep);
            }
        }
        Node::Row {
            trailing: Some(tail),
            ..
        } => {
            enabled_inputs(trailing_id(id, Some(tail), page), tail, page, keep);
        }
        Node::EntityItem(item) => toggle(id, item),
        Node::Collection {
            items,
            reorderable,
            on_reorder,
            ..
        } => {
            for item in items {
                toggle(key((id, &item.id)), item);
            }
            if *reorderable && on_reorder.is_some() && !items.is_empty() {
                keep(id);
            }
        }
        _ => {}
    }
}

fn spacing(gap: PrefsGap) -> Pixels {
    match gap {
        PrefsGap::Xs => space::XS,
        PrefsGap::Sm => space::SM,
        PrefsGap::Md => space::MD,
        PrefsGap::Lg => space::LG,
    }
}

fn grid_columns(width: Pixels, gap: Pixels, requested: u16) -> u16 {
    let fit = ((width + gap) / (layout::FORM_COLUMN_MIN + gap)) as u16;
    requested.min(fit).max(1)
}

fn symbol(id: SymbolId) -> Div {
    icon(id.glyph().to_string())
}

fn markdown(id: u64, text: Arc<str>, display: &DisplayText) -> Div {
    // 只排版文档。外链和媒体仍走 p.link、p.image 的验证与加载路径。
    let document = gpui_base::TextView::markdown(("markdown", id), text)
        .markdown_raw_html(false)
        .link(|_, _| None)
        .image_source(|_| {
            ImageSource::from(|_: &mut Window, _: &mut App| {
                Some(Err(ImageCacheError::Asset("请使用 p.image".into())))
            })
        })
        .selectable(display.selectable)
        .text_size(typography::BODY)
        .line_height(relative(typography::BODY_LINE / typography::BODY))
        .map(|view| display.apply(view));
    column().flex_shrink_0().child(document)
}

fn badge(c: Colors, id: u64, badge: &Badge, display: &DisplayText) -> Div {
    let ink = c.tone(badge.tone);
    row()
        .max_w_full()
        .gap(space::XS)
        .px(space::SM)
        .py(field::BADGE_Y)
        .rounded(radius::CONTROL)
        .bg(tint(ink))
        .text_color(ink)
        .children(badge.icon.map(symbol))
        .child(
            display
                .with(&badge.style)
                .caption(c, ("badge", id), badge.text.clone())
                .text_color(ink),
        )
}

fn meter(c: Colors, id: u64, m: &Meter, display: &DisplayText) -> Div {
    let display = display.with(&m.style);
    let ink = c.tone(m.tone);
    let text = m
        .text
        .clone()
        .unwrap_or_else(|| format!("{} / {}", m.value, m.max));
    let bar = Progress::new(id)
        .with_size(field::METER_HEIGHT)
        .color(ink)
        .accessibility_label(text.clone())
        .value((m.value / m.max * 100.) as f32);
    column()
        .child(
            row()
                .flex_wrap()
                .justify_between()
                .child(display.caption(c, ("meter", id), text).text_color(ink))
                .children(
                    m.sub
                        .clone()
                        .map(|s| display.caption(c, ("meter-sub", id), s)),
                ),
        )
        .child(
            div()
                .relative()
                .w_full()
                .child(bar)
                .children(m.markers.iter().map(|mark| {
                    div()
                        .absolute()
                        .left(relative((mark / m.max) as f32))
                        .top(-field::MARKER_OVERHANG)
                        .w(stroke::LINE)
                        .h(field::METER_HEIGHT + field::MARKER_OVERHANG * 2.)
                        .bg(c.text)
                })),
        )
}

fn rows(c: Colors, in_card: bool, mut items: impl Iterator<Item = Div>) -> Div {
    let Some(first) = items.next() else {
        return column();
    };
    let surface = if in_card {
        column().gap(space::SM)
    } else {
        group(c)
    };
    items.fold(surface.child(first), |g, item| {
        g.child(if in_card {
            divider(c)
        } else {
            setting_divider(c)
        })
        .child(item)
    })
}

impl Panel {
    pub(in super::super) fn business(
        &mut self,
        plugin: &Plugin,
        session: &Session,
        tab: usize,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(page) = session
            .page
            .as_ref()
            .filter(|_| plugin.id == session.plugin)
        else {
            return column();
        };
        let draft = page.subview.as_ref();
        let Some((scope, children, actions)) = business_views(plugin, session, page).nth(tab)
        else {
            return column();
        };
        self.fields
            .begin(scope, &self.snapshot, Some(session), self.received);
        let c = self.colors;
        let mut body = column().gap(space::LG).whitespace_normal();
        if let Some(draft) = draft {
            body = body.child(
                row()
                    .child(
                        DisplayText::default()
                            .heading(("draft", scope), draft.title.clone())
                            .flex_1(),
                    )
                    .child(button(key((scope, "cancel")), "取消").on_click(cx.listener(
                        |p, _, w, cx| {
                            p.cancel_draft(w, cx);
                        },
                    ))),
            );
        }
        if self.fields.confirm {
            body = body.child(info_bar(
                c,
                Severity::Warning,
                "表单已更新，请重新确认操作。",
            ));
        }
        let mut form = Form {
            panel: self,
            plugin,
            window,
            cx,
            disabled: false,
            display: DisplayText::default(),
            in_card: false,
            width,
        };
        let buttons =
            (!actions.is_empty()).then(|| form.actions(session, scope, actions).justify_end());
        if draft.is_some() {
            body.child(form.compose(session, scope, children))
                .children(buttons)
        } else {
            body.children(buttons)
                .child(form.compose(session, scope, children))
        }
    }
}

impl Form<'_, '_> {
    fn bind(&mut self, session: &Session, id: u64, action: &ActionId) -> Binding {
        self.binding(id, Source::Action(session.id, action.clone()))
    }

    fn command_button(
        &self,
        button: Button,
        b: Binding,
        payload: Option<Value>,
        danger: Option<(String, String, &'static str)>,
    ) -> Button {
        let pending = matches!(&b.source, Source::Action(session, action)
            if self.panel.submitted.contains(&key((session, action))));
        button
            .disabled(self.locked() || pending)
            .on_click(self.cx.listener(move |p, _, w, cx| {
                if !p.prepare(&b, w, cx) {
                    return;
                }
                let command = b.command(payload.clone());
                if let Some(prompt) = &danger {
                    p.confirm_field(&b, prompt.clone(), command, w, cx);
                } else {
                    p.send(command, cx);
                }
            }))
    }

    fn action(&mut self, session: &Session, scope: u64, a: &PrefsAction) -> Button {
        let id = match &a.id {
            Some(id) => key((scope, id)),
            None => key((scope, &a.on_click, &a.label, discriminant(&a.style))),
        };
        let label = if a.loading && self.panel.reduced {
            format!("{}（处理中）", a.label)
        } else {
            a.label.clone()
        };
        let btn = button(id, label)
            .max_w_full()
            .when_some(a.icon.filter(|_| !a.loading), |btn, s| btn.child(symbol(s)))
            .loading(a.loading && !self.panel.reduced);
        let btn = match a.style {
            ActionStyle::Primary => btn.primary(),
            ActionStyle::Secondary => btn,
            ActionStyle::Destructive => btn.danger().outline(),
            ActionStyle::Subtle => btn.ghost(),
        };
        if self.disabled || a.disabled || a.loading {
            return btn.disabled(true);
        }
        // 草稿取消复用 on_close，即便字段无效，也不应触发一次隐式保存。
        if session
            .page
            .as_ref()
            .and_then(|p| p.subview.as_ref())
            .is_some_and(|d| d.on_close == a.on_click)
        {
            return btn.on_click(self.cx.listener(|p, _, w, cx| {
                p.cancel_draft(w, cx);
            }));
        }
        let binding = self.bind(session, id, &a.on_click);
        let danger = (a.style == ActionStyle::Destructive).then(|| {
            (
                format!("确认“{}”？", a.label),
                format!("将由“{}”执行此操作，更改可能无法撤销。", self.plugin.name),
                "继续",
            )
        });
        self.command_button(btn, binding, None, danger)
    }

    fn actions(&mut self, session: &Session, scope: u64, actions: &[PrefsAction]) -> Div {
        row()
            .flex_wrap()
            .max_w_full()
            .children(actions.iter().enumerate().map(|(i, a)| {
                self.action(
                    session,
                    key((scope, "actions", a.id.is_none().then_some(i))),
                    a,
                )
            }))
    }

    fn compose(&mut self, session: &Session, scope: u64, nodes: &[Node]) -> Div {
        let c = self.panel.colors;
        let in_card = self.in_card;
        let mut body = column().gap(space::LG);
        let is_row = |node: &Node| {
            matches!(
                node.content(),
                Node::Row { .. }
                    | Node::Input { .. }
                    | Node::SecretInput { .. }
                    | Node::RangePair { .. }
                    | Node::ManagedSetting { .. }
                    | Node::EntityItem(_)
            )
        };
        let ids = child_ids(scope, &self.panel.fields.page, nodes);
        let mut ids = ids.into_iter();
        // 只合并相邻设置行；分节、预览、提示等仍按插件声明顺序独立排版。
        for chunk in nodes.chunk_by(|a, b| is_row(a) && is_row(b)) {
            let items = chunk
                .iter()
                .zip(&mut ids)
                .map(|(node, id)| self.node(session, id, node));
            body = if is_row(&chunk[0]) {
                body.child(rows(c, in_card, items))
            } else {
                body.children(items)
            };
        }
        body
    }

    fn surface(&self) -> Div {
        if self.in_card {
            column()
        } else {
            card(self.panel.colors)
        }
    }

    fn layout(&mut self, session: &Session, id: u64, node: &Node) -> Div {
        // 显式布局直接排子节点，不再套用页面的自动分组。嵌套网格按所在列的净宽回落。
        let mut horizontal = false;
        let (body, children) = match node {
            Node::Stack {
                axis,
                gap,
                children,
            } => {
                horizontal = *axis == PrefsAxis::Horizontal;
                let body = if horizontal {
                    row().items_start().flex_wrap()
                } else {
                    column()
                };
                if horizontal && children.len() > 1 {
                    self.width = self.width.min(layout::FORM_COLUMN_MIN);
                }
                (body.gap(spacing(*gap)), children)
            }
            Node::Grid {
                columns,
                gap,
                children,
            } => {
                let gap = spacing(*gap);
                let count = grid_columns(self.width, gap, *columns);
                self.width = (self.width - gap * (count - 1) as usize) / f32::from(count);
                (
                    div().grid().grid_cols(count).min_w_0().w_full().gap(gap),
                    children,
                )
            }
            Node::Card {
                title,
                gap,
                children,
            } => {
                let body = self
                    .surface()
                    .gap(spacing(*gap))
                    .children(title.clone().map(|s| {
                        section_header(self.panel.colors, self.display.heading(("card", id), s))
                    }));
                if !self.in_card {
                    self.width -= (space::CARD_X + stroke::LINE) * 2.;
                    self.in_card = true;
                }
                (body, children)
            }
            _ => unreachable!("仅布局节点有子项排版"),
        };
        let ids = child_ids(id, &self.panel.fields.page, children);
        body.flex_shrink_0()
            .children(children.iter().zip(ids).map(|(n, id)| {
                // 筛选栏直接显示单行输入框，嵌套设置行仍需展开。
                let content = n.content();
                let item = if horizontal
                    && let Node::Input {
                        field, on_change, ..
                    } = content
                    && let PrefsInput::Text {
                        value,
                        placeholder,
                        validation_error,
                    } = field
                {
                    let mut form = self.child(n);
                    let b = form.bind(session, id, on_change);
                    let value = match form.panel.fields.pending(&b) {
                        Some(Value::String(s)) => s,
                        _ => value,
                    };
                    let c = form.panel.colors;
                    let label = input_label(content);
                    let hint = placeholder.as_deref().unwrap_or(label);
                    let error = validation_error.as_ref().map(|e| {
                        form.display
                            .caption(c, ("validation", id), e.clone())
                            .text_color(c.danger)
                    });
                    form.edit(&b, Entry::Text, label, value.clone(), hint)
                        .children(error)
                } else {
                    self.node(session, id, n)
                };
                // 按钮、徽章按内容换行；字段与容器平分剩余空间，窄列中独占一行。
                if horizontal
                    && !matches!(
                        content,
                        Node::Action(_)
                            | Node::ActionGroup(_)
                            | Node::Menu { .. }
                            | Node::Dialog { .. }
                            | Node::Link { .. }
                            | Node::Badge(_)
                            | Node::Divider
                    )
                {
                    column().flex_1().min_w(self.width).child(item)
                } else {
                    item
                }
            }))
    }

    fn node(&mut self, session: &Session, id: u64, node: &Node) -> Div {
        let c = self.panel.colors;
        let in_card = self.in_card;
        // 子树独占排版上下文；剥离元数据不增加递归深度，叶子控件的临时值也不占用祖先栈帧。
        let mut form = self.child(node);
        let node = node.content();
        match node {
            Node::Stack { .. } | Node::Grid { .. } | Node::Card { .. } => {
                form.layout(session, id, node)
            }
            Node::Divider => divider(c),
            Node::Tree { title, children } => {
                let (open, button) = form.disclosure(id, title, true);
                let branch = column().child(
                    row()
                        .child(button)
                        .child(form.display.heading(("tree", id), title.clone()).flex_1()),
                );
                if !open {
                    return branch;
                }
                // 层级线只占可用余量，窄列和深层设备仍需留出完整的控件宽度。
                let indent = (form.width - layout::FORM_COLUMN_MIN).clamp(px(0.), space::LG);
                form.width -= indent;
                branch.child(
                    div()
                        .min_w_0()
                        .when(indent > stroke::LINE, |d| {
                            d.border_l(stroke::LINE)
                                .border_color(c.line)
                                .pl(indent - stroke::LINE)
                        })
                        .child(form.compose(session, id, children)),
                )
            }
            Node::Section {
                title,
                description,
                collapsible,
                actions,
                children,
            } => {
                let mut head = row().flex_wrap().child(
                    form.display
                        .heading(("heading", id), title.clone())
                        .flex_1()
                        .min_w(field::HEADING_MIN),
                );
                if *collapsible {
                    let (open, button) = form.disclosure(id, title, true);
                    head = head.child(button);
                    if !open {
                        return head;
                    }
                }
                if !actions.is_empty() {
                    head = head.child(form.actions(session, id, actions));
                }
                column()
                    .child(head)
                    .children(
                        description
                            .clone()
                            .map(|s| form.display.caption(c, ("section", id), s)),
                    )
                    .child(form.compose(session, id, children))
            }
            Node::Row {
                title,
                description,
                icon,
                badge: mark,
                modified,
                on_reset,
                trailing,
            } => {
                let tail = trailing.as_deref();
                let child = trailing_id(id, tail, &form.panel.fields.page);
                form.disabled |= tail.is_some_and(Node::disabled);
                if !in_card {
                    form.width -= space::CARD_X * 2.;
                    form.in_card = true;
                }
                let mut control = match tail {
                    Some(n) => form.child(n).trailing(session, child, n.content(), title),
                    None => Control::inline(row()),
                };
                control.trailing = row()
                    .max_w_full()
                    .flex_wrap()
                    .justify_end()
                    .when(*modified, |el| {
                        el.child(
                            form.display
                                .caption(c, ("modified", id), "已修改")
                                .text_color(c.accent),
                        )
                    })
                    .children(mark.as_ref().map(|b| badge(c, id, b, &form.display)))
                    .child(control.trailing);
                let reset = on_reset
                    .as_ref()
                    .or_else(|| range_reset(tail.map(Node::content)))
                    .map(|a| {
                        let b = form.bind(session, child, a);
                        form.reset(b, title)
                    });
                let field = control.row(&form, id, title, description.as_deref(), reset, in_card);
                if let Some(icon) = icon {
                    row()
                        .when(!in_card, |r| r.gap_0().pl(space::CARD_X))
                        .child(symbol(*icon))
                        .child(field.flex_1())
                } else {
                    field
                }
            }
            _ => form.leaf(session, id, node),
        }
    }

    fn leaf(&mut self, session: &Session, id: u64, node: &Node) -> Div {
        let c = self.panel.colors;
        let in_card = self.in_card;
        match node {
            Node::With { .. }
            | Node::Stack { .. }
            | Node::Grid { .. }
            | Node::Card { .. }
            | Node::Divider
            | Node::Section { .. }
            | Node::Row { .. }
            | Node::Tree { .. } => unreachable!("已在上层排版"),
            Node::Markdown(text) => markdown(id, text.clone(), &self.display),
            Node::Text(text) => column()
                .flex_shrink_0()
                .child(self.display.body(("text", id), text.clone())),
            Node::Link { label, url } => self.link(id, label, url),
            Node::ActionGroup(actions) => self.actions(session, id, actions),
            Node::Menu { label, actions } => self.popup(session, id, label, actions, None),
            Node::Dialog {
                label,
                title,
                message,
                actions,
            } => self.popup(session, id, label, actions, Some((title, message))),
            Node::Input { .. } | Node::RangePair { .. } | Node::SecretInput { .. } => {
                let label = input_label(node);
                let reset = range_reset(Some(node)).map(|a| {
                    let b = self.bind(session, id, a);
                    self.reset(b, label)
                });
                self.trailing(session, id, node, label)
                    .row(self, id, label, None, reset, in_card)
            }
            // 草稿里的所有更改都须经过显式保存，包括嵌套行中的字段。
            Node::ManagedSetting { .. } | Node::ManagedSettingsSection { .. }
                if session
                    .page
                    .as_ref()
                    .is_some_and(|page| page.subview.is_some()) =>
            {
                caption(c, "草稿中不能直接修改托管设置").text_color(c.warning)
            }
            Node::ManagedSetting { key: name } => self.managed(id, name),
            Node::ManagedSettingsSection { keys, title } => {
                let block = if let Some(keys) = keys {
                    // managed 已按设置键区分字段，只为同键的多处展示追加序号。
                    let mut counts = HashMap::<_, usize>::new();
                    rows(
                        c,
                        in_card,
                        keys.iter().map(|name| {
                            let index = counts.entry(name).or_default();
                            *index += 1;
                            self.managed(key((id, *index)), name)
                        }),
                    )
                } else {
                    let plugin = self.plugin;
                    rows(
                        c,
                        in_card,
                        plugin.schema.iter().map(|(name, _)| self.managed(id, name)),
                    )
                };
                column()
                    .children(
                        title
                            .clone()
                            .map(|s| section_header(c, self.display.heading(("settings", id), s))),
                    )
                    .child(block)
            }
            Node::Action(a) => row().child(self.action(session, id, a)),
            Node::Badge(b) => row().child(badge(c, id, b, &self.display)),
            Node::Meter(m) => self.surface().child(meter(c, id, m, &self.display)),
            Node::Chart(chart) => self.chart(id, chart),
            Node::Table { columns, rows } => {
                // 窄列按记录堆叠，保留每个值的列名，避免横向滚动隐藏操作。
                let width = if self.in_card {
                    self.width
                } else {
                    self.width - (space::CARD_X + stroke::LINE) * 2.
                };
                let compact = width < (field::METRIC_MIN + space::SM) * columns.len();
                let line = |cells: &[String], index: usize| {
                    let header = index == 0;
                    let body = if compact {
                        column().gap(space::XS)
                    } else {
                        row().items_start()
                    };
                    body.children(columns.iter().zip(cells).enumerate().map(
                        |(col, (label, text))| {
                            column()
                                .when(!compact, |el| el.flex_1())
                                .gap_0()
                                .when(compact && !header, |el| {
                                    el.child(self.display.caption(
                                        c,
                                        key(("column", id, index, col)),
                                        label.clone(),
                                    ))
                                })
                                .child(
                                    self.display
                                        .body(key((id, index, col)), text.clone())
                                        .whitespace_normal()
                                        .when(header, |d| d.font_weight(typography::EMPHASIS)),
                                )
                        },
                    ))
                };
                let mut table = self.surface();
                if !compact || rows.is_empty() {
                    table = table.child(line(columns, 0));
                }
                for (i, cells) in rows.iter().enumerate() {
                    if !compact || i > 0 {
                        table = table.child(divider(c));
                    }
                    table = table.child(line(cells, i + 1));
                }
                table
            }
            Node::SummaryStrip(metrics) => self
                .surface()
                .flex_row()
                .flex_wrap()
                .items_start()
                .children(metrics.iter().enumerate().map(|(i, m)| {
                    let display = self.display.with(&m.style);
                    let id = key((id, i));
                    column()
                        .flex_1()
                        .min_w(field::METRIC_MIN)
                        .gap(field::METRIC_GAP)
                        .child(row().children(m.icon.map(symbol)).child(display.caption(
                            c,
                            ("metric", id),
                            m.label.clone(),
                        )))
                        .child(
                            display
                                .heading(("value", id), m.value.clone())
                                .text_color(c.tone(m.tone)),
                        )
                        .children(m.sub.clone().map(|s| display.caption(c, ("sub", id), s)))
                })),
            Node::Callout {
                tone,
                title,
                message,
                action,
            } => {
                let severity = match tone {
                    PrefsTone::Neutral | PrefsTone::Accent => Severity::Info,
                    PrefsTone::Positive => Severity::Success,
                    PrefsTone::Warning => Severity::Warning,
                    PrefsTone::Destructive => Severity::Error,
                };
                let text = match message {
                    Some(s) => format!("{title}\n{s}"),
                    None => title.clone(),
                };
                let text = SharedString::from(text);
                let content = self.display.selectable.then(|| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(gpui_base::SelectableText::new("message", text.clone()))
                });
                // InfoBar 为自绘文字提供读屏播报；同页多条反馈各自需要独立的父级。
                div().child(
                    self.display
                        .apply(info_bar_content(c, severity, text, content))
                        .id(id)
                        .flex_wrap()
                        .children(action.as_ref().map(|a| self.action(session, id, a))),
                )
            }
            Node::IslandPreview(response) => {
                self.panel
                    .stage(id, response.clone(), None, &self.plugin.name, self.cx)
            }
            Node::Image(item) | Node::Avatar(item) | Node::QrCode(item) => {
                let Some(frame) = self.panel.images.get(&item.source) else {
                    return div().child(self.display.caption(c, ("alt", id), item.alt.clone()));
                };
                let image = img(frame.clone()).object_fit(ObjectFit::Contain);
                let image = match node {
                    Node::Avatar(_) => image
                        .size(media::AVATAR)
                        .rounded_full()
                        .object_fit(ObjectFit::Cover),
                    // 短窗口给授权提示留出空间，扫码时不必滚动才能看到完整白边。
                    Node::QrCode(_) => {
                        let limit = self.window.viewport_size().height * media::QR_HEIGHT_RATIO;
                        image.size(media::QR_CODE.min(self.width).min(limit))
                    }
                    _ => {
                        let (w, h) = item.source.natural;
                        let ratio = w as f32 / h as f32;
                        let width = self
                            .width
                            .min(px(w as f32))
                            .min(media::IMAGE_MAX_HEIGHT * ratio);
                        image.w(width).h(width / ratio)
                    }
                };
                row().flex_shrink_0().justify_center().child(
                    image
                        .max_w_full()
                        .id(("prefs-media", id))
                        .role(Role::Image)
                        .aria_label(item.alt.clone()),
                )
            }
            Node::Empty(empty) => self.empty_state(session, id, empty),
            Node::EntityItem(item) => self.entity(session, id, item, None),
            Node::Collection {
                items,
                empty,
                reorderable,
                on_reorder,
            } => {
                if items.is_empty() {
                    return empty
                        .as_ref()
                        .map_or_else(column, |e| self.empty_state(session, id, e));
                }
                let Some(action) = on_reorder.as_ref().filter(|_| *reorderable) else {
                    return rows(
                        c,
                        in_card,
                        items.iter().map(|item| {
                            self.nested(item.disabled).entity(
                                session,
                                key((id, &item.id)),
                                item,
                                None,
                            )
                        }),
                    );
                };
                let binding = self.bind(session, id, action);
                let values = match self.panel.fields.pending(&binding) {
                    Some(Value::Array(order)) => Arc::from(order.as_slice()),
                    _ => items
                        .iter()
                        .map(|item| Value::String(item.id.clone()))
                        .collect(),
                };
                let list = List { binding, values };
                let by_id: HashMap<_, _> = items.iter().map(|item| (&item.id, item)).collect();
                rows(
                    c,
                    in_card,
                    list.values.iter().enumerate().filter_map(|(i, value)| {
                        let Value::String(name) = value else {
                            return None;
                        };
                        let item = *by_id.get(name)?;
                        let mut form = self.nested(item.disabled);
                        let item = form.entity(session, key((id, name)), item, Some((&list, i)));
                        Some(form.drop_target(item, &list, i))
                    }),
                )
            }
            Node::TemplatePicker { items, on_select } => rows(
                c,
                in_card,
                items.iter().map(|item| {
                    let id = key((id, &item.id));
                    let binding = self.bind(session, id, on_select);
                    let pick =
                        button(id, "选择").accessibility_label(format!("选择{}", item.title));
                    let select = self.command_button(
                        pick,
                        binding,
                        Some(Value::String(item.id.clone())),
                        None,
                    );
                    let display = self.display.with(&item.style);
                    row()
                        .gap_0()
                        .when_some(item.icon, |el, s| {
                            el.when(!in_card, |r| r.pl(space::CARD_X)).child(symbol(s))
                        })
                        .child(
                            setting_row(
                                display.body(("template", id), item.title.clone()),
                                item.description
                                    .clone()
                                    .map(|s| display.caption(c, ("template-sub", id), s)),
                                select,
                            )
                            .when(in_card, |r| r.p_0().min_h(control::HEIGHT))
                            .flex_1(),
                        )
                }),
            ),
        }
    }

    fn trailing(&mut self, session: &Session, id: u64, node: &Node, title: &str) -> Control {
        match node {
            Node::Input {
                label,
                field,
                on_change,
            } => {
                let b = self.bind(session, id, on_change);
                self.dynamic_input(
                    &b,
                    label.as_deref().filter(|s| !s.is_empty()).unwrap_or(title),
                    field,
                )
            }
            Node::SecretInput {
                label,
                has_value,
                masked_hint,
                placeholder,
                on_change,
                on_clear,
            } => {
                if !matches!(
                    on_change,
                    ActionId::SecretNamed(_) | ActionId::SecretInline(_)
                ) {
                    return Control::inline(caption(self.panel.colors, "凭据输入动作无效"));
                }
                let change = self.bind(session, id, on_change);
                self.secret(
                    &change,
                    label,
                    *has_value,
                    masked_hint.as_deref(),
                    placeholder.as_deref(),
                    Source::Action(session.id, on_clear.clone()),
                )
            }
            Node::RangePair {
                low,
                high,
                bounds,
                on_change,
                ..
            } => {
                let b = self.bind(session, id, on_change);
                self.numeric(
                    &b,
                    title,
                    Scale::dynamic(*low, Some(*high), bounds),
                    bounds.unit.as_deref(),
                    true,
                )
            }
            Node::Meter(m) => Control::inline(
                meter(self.panel.colors, id, m, &self.display)
                    .w(field::METER)
                    .max_w_full(),
            ),
            Node::Action(_) | Node::Badge(_) => Control::inline(self.node(session, id, node)),
            _ => Control {
                trailing: row(),
                detail: Some(self.node(session, id, node)),
            },
        }
    }

    fn empty_state(&mut self, session: &Session, id: u64, empty: &EmptyState) -> Div {
        let c = self.panel.colors;
        let display = self.display.with(&empty.style);
        let mut buttons = row().flex_wrap().justify_center();
        if let Some(a) = &empty.primary_action {
            buttons = buttons.child(self.action(session, key((id, "primary")), a));
        }
        if !empty.quick_picks.is_empty() {
            buttons = buttons.child(self.actions(session, id, &empty.quick_picks));
        }
        self.surface()
            .items_center()
            .py(space::CARD_EMPTY_Y)
            .child(
                symbol(empty.icon)
                    .map(typography::card_empty_icon)
                    .text_color(c.secondary),
            )
            .child(display.heading(("empty", id), empty.title.clone()))
            .child(
                display
                    .caption(c, ("empty-sub", id), empty.description.clone())
                    .text_center(),
            )
            .child(buttons)
    }

    fn entity(
        &mut self,
        session: &Session,
        id: u64,
        item: &EntityItem,
        order: Option<(&List, usize)>,
    ) -> Div {
        let c = self.panel.colors;
        let title = &item.title;
        let display = self.display.with(&item.style);
        let mut actions = self.actions(session, id, &item.quick_actions);
        if let Some(a) = &item.on_edit {
            let b = self.bind(session, key((id, "edit")), a);
            let edit = icon_button(b.id, "\u{e70f}", format!("编辑{title}"));
            actions = actions.child(self.command_button(edit, b, None, None));
        }
        if let Some(a) = &item.on_delete {
            let b = self.bind(session, key((id, "delete")), a);
            let delete = icon_button(b.id, "\u{e74d}", format!("删除{title}")).text_color(c.danger);
            let prompt = (
                format!("删除“{title}”？"),
                format!("此项目将从“{}”中移除。", self.plugin.name),
                "删除",
            );
            actions = actions.child(self.command_button(delete, b, None, Some(prompt)));
        }
        if let Some(a) = &item.on_toggle {
            let b = self.bind(session, key((id, "toggle", a)), a);
            actions = actions.child(self.toggle(&b, title, item.enabled.unwrap_or(true)));
        } else if let Some(enabled) = item.enabled {
            actions = actions.child(toggle(
                key((id, "toggle")),
                title.clone(),
                enabled,
                true,
                |_, _, _| {},
            ));
        }
        let title = row()
            .flex_wrap()
            .child(
                display
                    .body(("entity", id), title.clone())
                    .text_color(c.tone(item.status_tone)),
            )
            .children(
                item.badges
                    .iter()
                    .enumerate()
                    .map(|(i, b)| badge(c, key((id, i)), b, &display)),
            );
        let label = column()
            .gap(space::XXS)
            .flex_1()
            .min_w(field::LABEL_MIN)
            .child(title)
            .children(
                item.subtitle
                    .clone()
                    .map(|s| display.caption(c, ("subtitle", id), s)),
            );
        column()
            .when(!self.in_card, |r| r.px(space::CARD_X).py(space::CARD_Y))
            .flex_shrink_0()
            .child(
                row()
                    .flex_wrap()
                    .when_some(order, |r, (list, i)| {
                        r.child(self.grip(list, id, i, &item.title))
                    })
                    .children(item.icon.map(symbol))
                    .child(label)
                    .child(actions),
            )
            .children(
                item.meter
                    .as_ref()
                    .map(|m| meter(c, key((id, "meter")), m, &display)),
            )
    }
}

fn range_reset(node: Option<&Node>) -> Option<&ActionId> {
    match node {
        Some(Node::RangePair { on_reset, .. }) => on_reset.as_ref(),
        _ => None,
    }
}

fn input_label(node: &Node) -> &str {
    match node {
        Node::SecretInput { label, .. } => label,
        Node::Input { label, field, .. } => {
            label
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(match field {
                    PrefsInput::Toggle(_) => "开关",
                    PrefsInput::Number { .. } | PrefsInput::Slider { .. } => "数值",
                    PrefsInput::Tags(_) => "标签",
                    PrefsInput::Text { .. } => "文本",
                    PrefsInput::Textarea { .. } => "多行文本",
                    PrefsInput::TimePicker { .. } => "时间",
                    PrefsInput::FilePicker {
                        directory: true, ..
                    } => "文件夹",
                    PrefsInput::FilePicker { .. } => "文件",
                    PrefsInput::Select { .. } | PrefsInput::SearchSelect { .. } => "选项",
                    PrefsInput::MultiSelect { .. } => "多选",
                    PrefsInput::Color { .. } => "颜色",
                })
        }
        _ => "关联阈值",
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ActionId, Arc, DisplayText, Edit, Entry, Fields, InputEvent, Node, PrefsInput, PrefsPage,
        PrefsTextStyle, Scale, Session, Snapshot, Source, Value, child_ids, grid_columns, layout,
        space,
    };
    use gpui::{AppContext as _, Empty, Subscription, TestAppContext};
    use island_core::prefs::NumberBounds;

    #[gpui::test]
    fn copy_uses_rendered_text_only(cx: &mut TestAppContext) {
        use gpui::{Modifiers, MouseButton, Window, point, prelude::*, px};

        struct Guide(gpui::FocusHandle);
        impl Render for Guide {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let display = DisplayText::default();
                let locked = display.with(&PrefsTextStyle {
                    font: Some("monospace".into()),
                    font_size: Some(16.),
                    selectable: Some(false),
                });
                let enabled = locked.with(&PrefsTextStyle {
                    selectable: Some(true),
                    ..Default::default()
                });
                assert_eq!(enabled.font.as_deref(), Some(super::typography::FONTS.mono));
                assert_eq!(enabled.size, Some(px(16.)));
                super::column()
                    // 与 Panel 一样，普通文字由页面持有键盘焦点。
                    .track_focus(&self.0)
                    .capture_action(super::copy_selection)
                    .gap_0()
                    .child(display.body("value", "  计划 A  ").line_height(px(32.)))
                    .child(locked.body("locked", "不可选").line_height(px(32.)))
                    .child(enabled.body("code", "  x = 42").line_height(px(32.)))
                    .child(super::div().h(px(32.)).child(super::markdown(
                        2,
                        "**不可选**".into(),
                        &locked,
                    )))
                    .child(super::markdown(
                        1,
                        "**专注** `25` [分钟](file:///local)".into(),
                        &enabled,
                    ))
            }
        }

        // 只操作 GPUI 测试平台的剪贴板，私有桌面仍与用户共享系统剪贴板。
        cx.update(gpui_component::init);
        let (_, cx) = cx.add_window_view(|w, cx| {
            gpui_component::Root::new(cx.new(|cx| Guide(cx.focus_handle())), w, cx)
        });
        cx.update(|w, cx| w.draw(cx).clear(cx));
        // 禁用选区后拖选、复制都不能改变剪贴板。
        for (y, expected) in [
            (12., "  计划 A  "),
            (44., "  计划 A  "),
            (76., "  x = 42"),
            (108., "  x = 42"),
            (140., "专注 25 分钟"),
        ] {
            let start = point(px(1.), px(y));
            let end = point(px(240.), px(y));
            cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
            cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
            cx.simulate_keystrokes("ctrl-c");
            assert_eq!(
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some(expected)
            );
        }
    }

    fn page() -> Arc<PrefsPage> {
        Arc::new(PrefsPage {
            tabs: vec![],
            subview: None,
        })
    }

    fn snapshot() -> Snapshot {
        Snapshot {
            session: Some(Session {
                plugin: "test".into(),
                id: 3,
                page: Some(page()),
                error: None,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn grids_use_the_available_column_width() {
        let full = layout::DEFAULT.width - layout::NAV - layout::PAGE_INSET * 2.;
        let narrow = layout::MIN.width - layout::NAV_RAIL - layout::COMPACT_INSET * 2.;
        assert_eq!(grid_columns(full, space::MD, 2), 2);
        assert_eq!(grid_columns(narrow, space::MD, 2), 1);
        assert_eq!(grid_columns((full - space::MD) / 2., space::XS, 3), 1);
    }

    #[test]
    fn named_fields_survive_reordering_and_conditional_siblings_without_sharing_edits() {
        let (a, b) = (page(), page());
        let text = |id: &str, label: &str, action: &str| Node::With {
            style: Default::default(),
            id: Some(id.into()),
            disabled: false,
            node: Box::new(Node::Input {
                label: Some(label.into()),
                field: PrefsInput::Text {
                    value: String::new(),
                    placeholder: None,
                    validation_error: None,
                },
                on_change: ActionId::Named(action.into()),
            }),
        };
        let original = |id| text(id, "姓名", "edit");
        let first = child_ids(42, &Arc::downgrade(&a), &[original("a"), original("b")]);
        let next = child_ids(
            42,
            &Arc::downgrade(&b),
            &[original("b"), original("c"), text("a", "负责人", "edit")],
        );
        assert_eq!(first, [next[2], next[0]]);
        assert_ne!(first[0], first[1]);
        assert!(!first.contains(&next[1]));

        let changed = text("a", "姓名", "other");
        assert_ne!(first[0], child_ids(42, &Arc::downgrade(&b), &[changed])[0]);
    }

    #[test]
    #[ignore = "在私有桌面核对真实编辑焦点、重排和禁用"]
    fn rebuilt_grid_keeps_focus_and_revokes_a_disabled_draft() {
        use crate::preferences::tests::{action, drive, settle, window};
        use gpui::EntityInputHandler;
        use island_core::prefs::window::Target;

        let (prefs, rx) = window(Target::Settings("clock".into()));
        action(&prefs, "grid");
        settle(&prefs);
        let id = drive(&prefs, |p, w, cx| {
            let e = p.fields.edits.values().find(|e| e.original == "1").unwrap();
            e.state.update(cx, |s, cx| {
                s.focus(w, cx);
                s.replace_text_in_range(Some(0..1), "78", w, cx);
            });
            w.resize(layout::MIN);
            e.binding.id
        });
        action(&prefs, "reorder");
        drive(&prefs, move |p, w, cx| {
            let e = &p.fields.edits[&id];
            assert!(e.dirty && e.group.contains_focused(w, cx));
            assert_eq!(e.state.read(cx).value().as_str(), "78");
            assert_eq!(p.fields.edits.values().filter(|e| e.dirty).count(), 1);
        });
        action(&prefs, "disable");
        drive(&prefs, move |p, _, cx| {
            assert!(!p.fields.edits.contains_key(&id));
            let next = p.fields.edits.values().next().unwrap();
            assert_eq!(next.state.read(cx).value().as_str(), "1");
            assert!(!p.fields.current(&p.snapshot, &next.binding));
        });
        assert!(!rx.try_iter().any(|c| {
            matches!(c, super::Command::Action { event, .. } if event.payload.is_some())
        }));
    }

    #[test]
    #[ignore = "私有桌面核对多选跨业务子页和宿主分段的在途值"]
    fn pending_multiselect_survives_tab_switches_until_reply_or_rejection() {
        use crate::preferences::navigation::PluginTab;
        use crate::preferences::tests::{action, click, drive, window};
        use island_core::prefs::window::Target;
        use std::time::Duration;

        let (prefs, rx) = window(Target::Settings("clock".into()));
        action(&prefs, "choices");
        let tab = |x| click(&prefs, x, 110.);
        let pick = |y, expected: &[&str]| {
            click(&prefs, 1035., 176.);
            click(&prefs, 400., y);
            let value = loop {
                if let super::Command::Action { event, .. } = rx
                    .recv_timeout(Duration::from_secs(2))
                    .expect("未收到多选动作")
                    && let Some(value) = event.payload
                {
                    break value;
                }
            };
            assert_eq!(
                value,
                Value::Array(
                    expected
                        .iter()
                        .map(|s| Value::String((*s).into()))
                        .collect()
                )
            );
        };
        tab(285.);
        pick(266., &["A"]);
        // 两页有完全相同的字段和命名动作，在途值不能互借。
        tab(405.);
        pick(298., &["B"]);
        tab(525.);
        assert!(drive(&prefs, |p, _, _| p.detail.as_ref().unwrap().tab
            == PluginTab::Shortcuts));
        tab(645.);
        assert!(drive(&prefs, |p, _, _| p.detail.as_ref().unwrap().tab
            == PluginTab::Diagnostics));
        tab(285.);
        pick(298., &["A", "B"]);
        tab(525.);
        action(&prefs, "done");
        assert!(drive(&prefs, |p, _, _| p.fields.inputs.is_empty()));
        tab(285.);
        pick(298., &["B"]);
        tab(405.);
        pick(266., &["A"]);
        // 重建时一页隐藏、当前页禁用，恢复原声明也不能找回被撤销的在途值。
        action(&prefs, "revoke-choices");
        tab(645.);
        action(&prefs, "choices");
        assert!(drive(&prefs, |p, _, _| p.snapshot.actions_pending
            && p.fields.inputs.is_empty()));
        tab(285.);
        pick(266., &["A"]);
        action(&prefs, "replace-session");
        assert!(drive(&prefs, |p, _, _| p.snapshot.actions_pending
            && p.fields.inputs.is_empty()));
        pick(298., &["B"]);
        action(&prefs, "reject");
        assert!(drive(&prefs, |p, _, _| p.fields.inputs.is_empty()));
    }

    #[test]
    #[ignore = "私有桌面核对子视图重命名和切换对象时的多行草稿"]
    fn subview_title_preserves_textarea_focus_but_another_draft_does_not() {
        use crate::preferences::tests::{action, drive, window};
        use gpui::EntityInputHandler;
        use island_core::prefs::window::Target;

        let (prefs, rx) = window(Target::Settings("clock".into()));
        action(&prefs, "notes");
        let id = drive(&prefs, |p, w, cx| {
            let area = p.fields.areas.values().next().unwrap();
            area.state.update(cx, |s, cx| {
                s.focus(w, cx);
                s.replace_text_in_range(None, "未提交\n备注", w, cx);
            });
            area.binding.id
        });
        action(&prefs, "rename");
        drive(&prefs, move |p, w, cx| {
            let area = &p.fields.areas[&id];
            assert!(area.dirty && area.group.contains_focused(w, cx));
            assert_eq!(area.state.read(cx).value().as_str(), "未提交\n备注");
        });
        action(&prefs, "switch-account");
        drive(&prefs, move |p, _, cx| {
            assert!(!p.fields.areas.contains_key(&id));
            let next = p.fields.areas.values().next().unwrap();
            assert!(!next.dirty && next.state.read(cx).value().is_empty());
        });
        assert!(!rx.try_iter().any(|c| {
            matches!(c, super::Command::Action { event, .. } if event.payload.is_some())
        }));
    }

    #[test]
    fn intermediate_pages_and_delivery_alone_do_not_roll_back_the_latest_range() {
        let mut snapshot = snapshot();
        let mut fields = Fields::default();
        fields.begin(1, &snapshot, snapshot.session.as_ref(), 0);
        let range = fields.bind(1, Source::Action(3, ActionId::Named("range".into())));
        let toggle = fields.bind(2, Source::Action(3, ActionId::Named("toggle".into())));
        let bounds = NumberBounds {
            min: None,
            max: None,
            step: None,
            unit: None,
        };
        let scale = Scale::dynamic(2., Some(9.), &bounds);
        fields.submitted(&snapshot, &range, Some(scale.edit("6", true).unwrap()), 1);
        fields.submitted(&snapshot, &toggle, Some(Value::Bool(true)), 2);
        fields.submitted(&snapshot, &range, Some(scale.edit("4", true).unwrap()), 3);

        // 切换子页不应把尚未转交的提交当作回执。
        fields.begin(2, &snapshot, snapshot.session.as_ref(), 0);
        fields.begin(1, &snapshot, snapshot.session.as_ref(), 0);
        assert_eq!(fields.pending(&toggle), Some(&Value::Bool(true)));

        // 第一批已完成，第三次提交还没转交。随后插件在执行期间再次发布中间页。
        snapshot.session.as_mut().unwrap().page = Some(page());
        fields.begin(1, &snapshot, snapshot.session.as_ref(), 2);
        assert!(fields.pending(&toggle).is_none());
        assert!(fields.pending(&range).is_some());
        snapshot.actions_pending = true;
        snapshot.session.as_mut().unwrap().page = Some(page());
        // 同批其他命令报错时，尚未执行完的输入仍须参与联动校验。
        snapshot.error = Some("其他命令失败".into());
        fields.begin(1, &snapshot, snapshot.session.as_ref(), 3);
        let shown = Scale::dynamic(2., Some(6.), &bounds).with_value(fields.pending(&range));
        assert!(shown.edit("5", false).is_err());
        assert!(shown.edit("4", false).is_ok());

        // 结束回执可与最后一页分开发送；之后插件校正值和外部更新都不能被本地值遮住。
        snapshot.actions_pending = false;
        fields.begin(1, &snapshot, snapshot.session.as_ref(), 3);
        assert!(fields.pending(&range).is_none());
        fields.submitted(&snapshot, &toggle, Some(Value::Bool(false)), 4);
        fields.begin(1, &snapshot, snapshot.session.as_ref(), 4);
        assert!(fields.pending(&toggle).is_some());
        snapshot.session.as_mut().unwrap().error = Some("输入被拒绝".into());
        fields.begin(1, &snapshot, snapshot.session.as_ref(), 4);
        assert!(fields.pending(&toggle).is_none());

        // 同一错误的后续快照不能撤回重试；新的外部页面则可接管无重绘的提交。
        fields.submitted(&snapshot, &toggle, Some(Value::Bool(true)), 5);
        fields.begin(1, &snapshot, snapshot.session.as_ref(), 5);
        assert_eq!(fields.pending(&toggle), Some(&Value::Bool(true)));
        snapshot.session.as_mut().unwrap().page = Some(page());
        fields.begin(1, &snapshot, snapshot.session.as_ref(), 5);
        assert!(fields.pending(&toggle).is_none());
    }

    #[gpui::test]
    fn a_new_page_wipes_secrets_before_draw(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let (_, cx) = cx.add_window_view(|_, _| Empty);
        cx.update(|w, cx| {
            let mut snapshot = snapshot();
            let mut fields = Fields::default();
            fields.begin(1, &snapshot, snapshot.session.as_ref(), 0);
            let binding = fields.bind(42, Source::Action(3, ActionId::SecretNamed("edit".into())));
            let state = cx.new(|cx| Entry::Secret.input(w, cx).default_value("draft"));
            fields.edits.insert(
                42,
                Edit {
                    state: state.clone(),
                    group: cx.focus_handle(),
                    _events: std::array::from_fn(|_| Subscription::new(|| {})),
                    _step: None,
                    binding,
                    kind: Entry::Secret,
                    original: String::new(),
                    dirty: true,
                },
            );
            fields.revoke_secrets(&snapshot, w, cx);
            assert!(fields.edit_target(42, &InputEvent::Blur, cx).is_some());
            assert!(state.read(cx).presentation().is_masked());
            assert_ne!(state.read(cx).text().len(), 0);

            snapshot.session.as_mut().unwrap().page = Some(page());
            fields.revoke_secrets(&snapshot, w, cx);
            assert!(!fields.edits.contains_key(&42));
            assert_eq!(state.read(cx).text().len(), 0);
        });
    }

    #[test]
    fn stale_actions_cannot_cross_a_refresh_or_reuse_a_hidden_binding() {
        let mut snapshot = snapshot();
        let mut fields = Fields::default();
        fields.begin(1, &snapshot, snapshot.session.as_ref(), 0);
        let secret = fields.bind(42, Source::Action(3, ActionId::SecretNamed("edit".into())));
        let delete = fields.bind(42, Source::Action(3, ActionId::Inline(7)));
        assert!(fields.current(&snapshot, &secret));
        assert!(fields.current(&snapshot, &delete));

        snapshot.session.as_mut().unwrap().page = Some(page());
        assert!(!fields.current(&snapshot, &secret));
        fields.visible.clear();
        fields.begin(1, &snapshot, snapshot.session.as_ref(), 0);
        let ordinary = fields.bind(42, Source::Action(3, ActionId::Named("edit".into())));
        assert!(!fields.current(&snapshot, &secret));
        assert!(!fields.current(&snapshot, &delete));
        assert!(fields.current(&snapshot, &ordinary));
        snapshot.session.as_mut().unwrap().id += 1;
        assert!(!fields.current(&snapshot, &ordinary));
    }

    #[test]
    fn credentials_are_page_local_even_when_the_account_name_and_action_match() {
        let (a, b) = (page(), page());
        let secret = || Node::SecretInput {
            label: "凭据".into(),
            has_value: false,
            masked_hint: None,
            placeholder: None,
            on_change: ActionId::SecretNamed("change".into()),
            on_clear: ActionId::ClearNamed("clear".into()),
        };
        let keys = |page, count| child_ids(42, &Arc::downgrade(page), &vec![secret(); count]);
        let duplicates = keys(&a, 2);
        assert_ne!(duplicates[0], duplicates[1]);
        assert_eq!(duplicates, keys(&a, 2));
        assert_ne!(duplicates, keys(&b, 2));
        assert!(!duplicates.contains(&keys(&b, 1)[0]));
        assert_ne!(keys(&a, 1), keys(&b, 1));
        let keyed = Node::With {
            style: Default::default(),
            id: Some("token".into()),
            disabled: false,
            node: Box::new(secret()),
        };
        let ids = |p| child_ids(42, &Arc::downgrade(p), std::slice::from_ref(&keyed));
        assert_ne!(ids(&a), ids(&b));
    }
}
