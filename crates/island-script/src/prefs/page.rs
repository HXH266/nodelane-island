//! Interpret the curated vocabulary. Only core values and action keys leave the VM.
mod chart;
mod input;
mod media;

use super::preview_views;
pub(super) use crate::ui::{flag, read_array};
use input::{bounds, finite, number};
use island_core::prefs::*;
use mlua::{AnyUserData, Error, FromLua, Function, Lua, Result, Table, Value};
use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    sync::atomic::{AtomicU64, Ordering},
};

// Options and child nodes live in Lua user values, so cycles involving closures are collectable.
struct Element(&'static str);

pub(super) fn constructors(lua: &Lua) -> Result<Table> {
    let p = lua.create_table()?;
    for name in [
        "page",
        "stack",
        "grid",
        "card",
        "tree",
        "divider",
        "markdown",
        "link",
        "action_group",
        "menu",
        "confirm",
        "dialog",
        "detail",
        "section",
        "row",
        "subview",
        "empty",
        "summary_strip",
        "key_value",
        "metric",
        "loading",
        "error",
        "meter",
        "badge",
        "callout",
        "island_preview",
        "image",
        "avatar",
        "qrcode",
        "collection",
        "filter_bar",
        "table",
        "sparkline",
        "line_chart",
        "bar_chart",
        "entity_item",
        "template_picker",
        "setting",
        "settings_section",
        "action",
        "secret",
        "range_pair",
        "toggle",
        "slider",
        "number",
        "select",
        "search_select",
        "multiselect",
        "text",
        "textarea",
        "time_picker",
        "file_picker",
        "tags",
        "color",
    ] {
        p.raw_set(
            name,
            lua.create_function(move |lua, options: Table| {
                let node = lua.create_any_userdata(Element(name))?;
                node.set_user_value(options)?;
                Ok(node)
            })?,
        )?;
    }
    // 同义构件共享节点身份，嵌套的 badge 和 meter 槽也能接受对应的语义写法。
    for (alias, name) in [
        ("columns", "grid"),
        ("list", "collection"),
        ("status", "badge"),
        ("progress", "meter"),
    ] {
        p.raw_set(alias, p.raw_get::<Function>(name)?)?;
    }
    Ok(p)
}

fn options(node: AnyUserData, kind: &str) -> Result<Table> {
    if node.borrow::<Element>()?.0 != kind {
        return Err(Error::runtime(format!("expected p.{kind}")));
    }
    node.user_value()
}

fn list<T: FromLua, R>(t: &Table, key: &str, read: impl FnMut(T) -> Result<R>) -> Result<Vec<R>> {
    match t.raw_get::<Option<Table>>(key)? {
        Some(array) => read_array(array, read),
        None => Ok(Vec::new()),
    }
}

// 隐藏节点连同子树一起跳过，不能在解码时留下可调用的动作。
fn visible(t: &Table) -> Result<bool> {
    Ok(flag(t, "visible")? != Some(false))
}

fn text_style(t: &Table) -> Result<PrefsTextStyle> {
    Ok(PrefsTextStyle {
        font: crate::ui::font_name(t)?,
        font_size: crate::ui::font_size(t.raw_get("font_size")?)?,
        selectable: flag(t, "selectable")?,
    })
}

fn display_text(t: &Table, key: &str) -> Result<mlua::LuaString> {
    let Value::String(text) = t.raw_get(key)? else {
        return Err(Error::runtime(format!(
            "{key} requires a UTF-8 text string"
        )));
    };
    // Windows 剪贴板以 NUL 结尾，避免显示内容和复制结果不一致。
    if text.as_bytes().contains(&0) {
        return Err(Error::runtime("display text cannot contain NUL"));
    }
    Ok(text)
}

fn markdown(t: &Table) -> Result<PrefsNode> {
    let text = display_text(t, "text")?;
    let text = text.to_str()?;
    let text = text.as_ref();
    // 与 GPUI 的 MarkdownExtensions 对齐围栏规则；解析器遇到异常输入可能 panic。
    let parse = |source: &str, math| {
        std::panic::catch_unwind(|| {
            let mut options = markdown::ParseOptions::gfm();
            options.constructs.html_flow = false;
            options.constructs.html_text = false;
            options.constructs.math_flow = math;
            options.constructs.math_text = math;
            markdown::to_mdast(source, &options)
        })
    };
    let Ok(Ok(root)) = parse(text, true) else {
        return Err(Error::runtime("invalid p.markdown text"));
    };
    // 即使已超限也要逐层拆开，直接丢弃深树同样会递归析构。
    let mut stack = vec![(root, 0usize)];
    let mut deepest = 0;
    while let Some((mut node, depth)) = stack.pop() {
        deepest = deepest.max(depth);
        if let Some(children) = node.children_mut() {
            stack.extend(children.drain(..).map(|child| (child, depth + 1)));
        } else if let markdown::mdast::Node::InlineMath(formula) = node
            && let Some(pos) = formula.position
            && let Some(span) = text.get(pos.start.offset..pos.end.offset)
            && let Ok(Ok(prose)) = parse(span, false)
        {
            // GPUI 把行内 $…$ 当正文重解析，拼回时去掉临时根节点和段落两层。
            stack.push((prose, depth.saturating_sub(2)));
        }
    }
    if deepest > 16 {
        return Err(Error::runtime("p.markdown depth exceeds 16"));
    }
    Ok(PrefsNode::Markdown(text.into()))
}

fn elements<R>(
    t: &Table,
    key: &str,
    kind: &str,
    mut read: impl FnMut(Table) -> Result<R>,
) -> Result<Vec<R>> {
    let items = list(t, key, |v| {
        let t = options(v, kind)?;
        visible(&t)?.then(|| read(t)).transpose()
    })?;
    Ok(items.into_iter().flatten().collect())
}

fn optional<R>(
    t: &Table,
    key: &str,
    kind: &str,
    read: impl FnOnce(Table) -> Result<R>,
) -> Result<Option<R>> {
    let Some(v) = t.raw_get::<Option<AnyUserData>>(key)? else {
        return Ok(None);
    };
    let t = options(v, kind)?;
    visible(&t)?.then(|| read(t)).transpose()
}

fn id(t: &Table, key: &str) -> Result<String> {
    let value: String = t.raw_get(key)?;
    if value.trim().is_empty() {
        return Err(Error::runtime(format!("empty {key}")));
    }
    Ok(value)
}

fn node_id(t: &Table) -> Result<Option<String>> {
    match t.raw_get::<Value>("id")? {
        Value::Nil => Ok(None),
        Value::String(_) => id(t, "id").map(Some),
        _ => Err(Error::runtime("preference node id must be a string")),
    }
}

fn gap(t: &Table) -> Result<PrefsGap> {
    Ok(match t.raw_get::<Option<String>>("gap")?.as_deref() {
        Some("xs") => PrefsGap::Xs,
        Some("sm") => PrefsGap::Sm,
        None | Some("md") => PrefsGap::Md,
        Some("lg") => PrefsGap::Lg,
        _ => return Err(Error::runtime("gap must be xs, sm, md or lg")),
    })
}

fn distinct<'a>(ids: impl Iterator<Item = &'a str>) -> Result<()> {
    let mut seen = HashSet::new();
    for id in ids {
        if !seen.insert(id) {
            return Err(Error::runtime(format!("duplicate id: {id}")));
        }
    }
    Ok(())
}

fn tone(t: &Table, key: &str) -> Result<PrefsTone> {
    Ok(match t.raw_get::<Option<String>>(key)?.as_deref() {
        None | Some("neutral") => PrefsTone::Neutral,
        Some("accent") => PrefsTone::Accent,
        Some("positive") => PrefsTone::Positive,
        Some("warning") => PrefsTone::Warning,
        Some("destructive") => PrefsTone::Destructive,
        _ => return Err(Error::runtime("unknown preference tone")),
    })
}

fn icon(t: &Table) -> Result<Option<SymbolId>> {
    t.raw_get::<Option<String>>("icon")?
        .as_deref()
        .map(crate::ui::symbol)
        .transpose()
}

fn metric(t: Table) -> Result<SummaryMetric> {
    Ok(SummaryMetric {
        style: text_style(&t)?,
        label: t.raw_get("label")?,
        value: t.raw_get("value")?,
        sub: t.raw_get("sub")?,
        tone: tone(&t, "tone")?,
        icon: icon(&t)?,
    })
}

fn badge(t: Table) -> Result<Badge> {
    Ok(Badge {
        style: text_style(&t)?,
        text: t.raw_get("text")?,
        tone: tone(&t, "tone")?,
        icon: icon(&t)?,
    })
}

fn meter(t: Table) -> Result<Meter> {
    let value = number(&t, "value")?;
    let max = t
        .raw_get::<Option<Value>>("max")?
        .map(finite)
        .transpose()?
        .unwrap_or(1.);
    let markers = list(&t, "markers", finite)?;
    if max <= 0.
        || !(0. ..=max).contains(&value)
        || markers.iter().any(|m| !(0. ..=max).contains(m))
    {
        return Err(Error::runtime(
            "meter requires max > 0 and value/markers within 0..max",
        ));
    }
    Ok(Meter {
        style: text_style(&t)?,
        value,
        max,
        markers,
        text: t.raw_get("text")?,
        sub: t.raw_get("sub")?,
        tone: tone(&t, "tone")?,
    })
}

#[derive(Default)]
pub(super) struct Actions {
    pub callbacks: HashMap<ActionId, Option<Function>>,
    pub on_close: Option<ActionId>,
    draft_id: u64,
    files: HashMap<FileKey, Option<FileState>>,
}

#[derive(Hash, PartialEq, Eq)]
struct FileKey {
    tab: Option<String>,
    draft: u64,
    path: Vec<(&'static str, bool, Option<String>)>,
    action: String,
}

struct FileState {
    field: u64,
    revision: u64,
    value: String,
}

impl Actions {
    pub(super) fn resolve(&self, id: &ActionId) -> Option<&Option<Function>> {
        let ActionId::FileAfter {
            field,
            revision,
            pending,
        } = id
        else {
            return self.callbacks.get(id);
        };
        // 两次选择可能一起排队。只允许前一次显示的路径恰好被确认一次，不能越过外部更新。
        let current = self.files.values().flatten().find(|f| f.field == *field)?;
        if current.revision != *revision
            && (revision.checked_add(1) != Some(current.revision) || current.value != **pending)
        {
            return None;
        }
        self.callbacks.get(&ActionId::File {
            field: *field,
            revision: current.revision,
        })
    }
}

fn next_action_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .expect("exhausted all preference action keys")
}

pub(super) fn snapshot(
    root: AnyUserData,
    named: Option<Table>,
    previous: &Actions,
) -> Result<(PrefsPage, Actions)> {
    let mut decoder = Decoder {
        named,
        previous,
        tab: None,
        actions: Actions {
            draft_id: previous.draft_id,
            ..Default::default()
        },
        media: media::Cache::default(),
        ancestors: Vec::new(),
        disabled: false,
    };
    let t = options(root, "page")?;
    let tabs = list(&t, "tabs", |tab: Table| {
        decoder.tab = Some(id(&tab, "id")?);
        Ok(Subpage {
            title: tab.raw_get("title")?,
            actions: decoder.actions(&tab, "actions")?,
            children: decoder.children(&tab)?,
            id: decoder.tab.take().expect("解码期间持有子页 ID"),
        })
    })?;
    if tabs.is_empty() {
        return Err(Error::runtime("p.page requires at least one tab"));
    }
    distinct(tabs.iter().map(|t| t.id.as_str()))?;
    let subview = t
        .raw_get::<Option<AnyUserData>>("subview")?
        .map(|v| {
            let t = options(v, "subview")?;
            // 打开草稿会遮住所有业务子页，不能再接收背后页面的文件选择。
            if !decoder.actions.files.is_empty() {
                decoder.actions.files.clear();
                decoder
                    .actions
                    .callbacks
                    .retain(|id, _| !matches!(id, ActionId::File { .. }));
            }
            let on_close = decoder.key(&t, "on_close")?;
            // 只延续同一份草稿的编辑身份，旧页的内联动作仍须失效。关闭后再打开也算新草稿。
            let same = match (&previous.on_close, &on_close) {
                (Some(old @ ActionId::Inline(_)), ActionId::Inline(_)) => {
                    previous.callbacks[old] == decoder.actions.callbacks[&on_close]
                }
                (old, new) => old.as_ref() == Some(new),
            };
            if !same {
                decoder.actions.draft_id += 1;
            }
            decoder.actions.on_close = Some(on_close.clone());
            Ok::<_, Error>(Subview {
                draft_id: decoder.actions.draft_id,
                title: t.raw_get("title")?,
                on_close,
                children: decoder.children(&t)?,
                footer_actions: decoder.actions(&t, "footer_actions")?,
            })
        })
        .transpose()?;
    Ok((PrefsPage { tabs, subview }, decoder.actions))
}

struct Decoder<'a> {
    named: Option<Table>,
    previous: &'a Actions,
    tab: Option<String>,
    actions: Actions,
    media: media::Cache,
    ancestors: Vec<(&'static str, AnyUserData)>,
    disabled: bool,
}

enum Binding<'a> {
    Ordinary { enabled: bool },
    File(&'a str),
    Secret,
    Clear,
}

impl Decoder<'_> {
    fn file_action(&mut self, action: String, value: &str) -> Result<ActionId> {
        // 只为命名文件控件计算路径。显式 ID 优先，未命名的容器和字段沿用窗口的标题、标签。
        let mut path = Vec::with_capacity(self.ancestors.len());
        for &(kind, ref node) in &self.ancestors {
            let t: Table = node.user_value()?;
            let id = node_id(&t)?;
            let explicit = id.is_some();
            let name = match id {
                Some(id) => Some(id),
                None if kind == "file_picker" => t.raw_get("label")?,
                None if matches!(kind, "card" | "section" | "detail" | "tree" | "row") => {
                    t.raw_get("title")?
                }
                None => None,
            };
            path.push((kind, explicit, name));
        }
        let key = FileKey {
            tab: self.tab.clone(),
            draft: self.actions.draft_id,
            path,
            action,
        };
        // 两层消息槽都只保留最新页。只继承上次成功快照中连续启用的字段，逐次记录路径变化。
        let entry = match self.actions.files.entry(key) {
            Entry::Vacant(entry) => entry,
            Entry::Occupied(mut entry) => {
                // 匿名祖先重复时无法可靠区分同名字段，下一页不继承其中任何一个的身份。
                entry.insert(None);
                return Ok(ActionId::Inline(next_action_id()));
            }
        };
        let (field, revision) = match self.previous.files.get(entry.key()) {
            Some(Some(old)) => (old.field, old.revision + u64::from(old.value != value)),
            _ => (next_action_id(), 0),
        };
        entry.insert(Some(FileState {
            field,
            revision,
            value: value.into(),
        }));
        Ok(ActionId::File { field, revision })
    }

    fn callback(&mut self, t: &Table, field: &str, enabled: bool) -> Result<Option<ActionId>> {
        self.bind(t, field, Binding::Ordinary { enabled })
    }

    fn bind(&mut self, t: &Table, field: &str, binding: Binding<'_>) -> Result<Option<ActionId>> {
        let enabled = !self.disabled && !matches!(binding, Binding::Ordinary { enabled: false });
        let (name, function) = match t.raw_get::<Value>(field)? {
            Value::Nil => return Ok(None),
            Value::String(name) => {
                let name = name.to_str()?;
                let missing = || Error::runtime(format!("missing preference action {name}"));
                let named = self.named.as_ref().ok_or_else(missing)?;
                let function = named
                    .raw_get::<Option<Function>>(&*name)?
                    .ok_or_else(missing)?;
                (Some(name.to_owned()), function)
            }
            Value::Function(f) => {
                // 仅同页启用的取消按钮复用关闭动作。禁用按钮须有独立标记，不能覆盖返回入口。
                if enabled
                    && field == "on_click"
                    && let Some(close @ ActionId::Inline(_)) = &self.actions.on_close
                    && self.actions.callbacks[close].as_ref() == Some(&f)
                {
                    return Ok(Some(close.clone()));
                }
                (None, f)
            }
            _ => {
                return Err(Error::runtime(format!(
                    "{field} must be an action name or function"
                )));
            }
        };
        let key = if let Some(name) = name.filter(|_| enabled) {
            match binding {
                Binding::File(value) => self.file_action(name, value)?,
                Binding::Secret => ActionId::SecretNamed(name),
                Binding::Clear => ActionId::ClearNamed(name),
                _ => ActionId::Named(name),
            }
        } else {
            // 禁用项单独发放本页无效标记，不能借同名的可用动作（包括关闭和凭据）绕过禁用。
            let id = next_action_id();
            match binding {
                Binding::Secret => ActionId::SecretInline(id),
                Binding::Clear => ActionId::ClearInline(id),
                _ => ActionId::Inline(id),
            }
        };
        self.actions
            .callbacks
            .insert(key.clone(), enabled.then_some(function));
        Ok(Some(key))
    }

    fn key(&mut self, t: &Table, field: &str) -> Result<ActionId> {
        self.callback(t, field, true)?
            .ok_or_else(|| Error::runtime(format!("missing {field}")))
    }

    fn action(&mut self, t: Table) -> Result<Action> {
        let disabled = flag(&t, "disabled")?.unwrap_or(false) || self.disabled;
        let loading = flag(&t, "loading")?.unwrap_or(false);
        Ok(Action {
            id: node_id(&t)?,
            label: t.raw_get("label")?,
            icon: icon(&t)?,
            style: match t.raw_get::<Option<String>>("style")?.as_deref() {
                Some("primary") => ActionStyle::Primary,
                None | Some("secondary") => ActionStyle::Secondary,
                Some("subtle") => ActionStyle::Subtle,
                Some("destructive") => ActionStyle::Destructive,
                _ => return Err(Error::runtime("unknown action style")),
            },
            disabled,
            loading,
            on_click: self
                .callback(&t, "on_click", !disabled && !loading)?
                .ok_or_else(|| Error::runtime("missing on_click"))?,
        })
    }

    fn actions(&mut self, t: &Table, key: &str) -> Result<Vec<Action>> {
        let actions = elements(t, key, "action", |t| self.action(t))?;
        distinct(actions.iter().filter_map(|a| a.id.as_deref()))?;
        Ok(actions)
    }

    fn optional_action(&mut self, t: &Table, key: &str) -> Result<Option<Action>> {
        optional(t, key, "action", |t| self.action(t))
    }

    fn empty(&mut self, t: Table) -> Result<Empty> {
        // 集合内的空态可单独禁用，作用域只覆盖它自己的操作。
        let parent = self.disabled;
        self.disabled |= flag(&t, "disabled")?.unwrap_or(false);
        let empty = Empty {
            style: text_style(&t)?,
            title: t.raw_get("title")?,
            description: t.raw_get("description")?,
            icon: crate::ui::symbol(&t.raw_get::<String>("icon")?)?,
            primary_action: self.optional_action(&t, "primary_action")?,
            quick_picks: self.actions(&t, "quick_picks")?,
        };
        self.disabled = parent;
        Ok(empty)
    }

    fn entity(&mut self, t: Table) -> Result<EntityItem> {
        let parent = self.disabled;
        self.disabled |= flag(&t, "disabled")?.unwrap_or(false);
        let item = EntityItem {
            style: text_style(&t)?,
            id: node_id(&t)?.ok_or_else(|| Error::runtime("missing entity id"))?,
            disabled: self.disabled,
            title: t.raw_get("title")?,
            subtitle: t.raw_get("subtitle")?,
            icon: icon(&t)?,
            badges: elements(&t, "badges", "badge", badge)?,
            meter: optional(&t, "meter", "meter", meter)?,
            status_tone: tone(&t, "status_tone")?,
            enabled: flag(&t, "enabled")?,
            on_toggle: self.callback(&t, "on_toggle", true)?,
            on_edit: self.callback(&t, "on_edit", true)?,
            on_delete: self.callback(&t, "on_delete", true)?,
            quick_actions: self.actions(&t, "quick_actions")?,
        };
        self.disabled = parent;
        Ok(item)
    }

    fn children(&mut self, t: &Table) -> Result<Vec<PrefsNode>> {
        let nodes: Vec<_> = list(t, "children", |v| self.node(v))?
            .into_iter()
            .flatten()
            .collect();
        distinct(nodes.iter().filter_map(PrefsNode::id))?;
        Ok(nodes)
    }

    fn node(&mut self, node: AnyUserData) -> Result<Option<PrefsNode>> {
        let kind = node.borrow::<Element>()?.0;
        let t: Table = node.user_value()?;
        if !visible(&t)? {
            return Ok(None);
        }
        // children 和 trailing 共用深度预算；仅检查祖先，允许不同分支复用同一构件。
        if self.ancestors.len() >= 16 {
            return Err(Error::runtime("preference node depth exceeds 16"));
        }
        if self.ancestors.iter().any(|(_, n)| n == &node) {
            return Err(Error::runtime("cyclic preference page"));
        }
        self.ancestors.push((kind, node));
        let parent = self.disabled;
        // 动作和实体也能出现在专用列表中，公共属性由各自的解码入口处理。
        let (id, disabled) = match kind {
            "action" | "entity_item" => (None, false),
            _ => (node_id(&t)?, flag(&t, "disabled")?.unwrap_or(false)),
        };
        // 专用插槽的构件由自身携带文字选项，避免重复包装丢失实体身份。
        let style = match kind {
            "action" | "entity_item" | "badge" | "meter" | "empty" | "metric" => Default::default(),
            _ => text_style(&t)?,
        };
        self.disabled |= disabled;
        let mut node = self.content(kind, t)?;
        self.disabled = parent;
        self.ancestors.pop();
        if id.is_some() || disabled || style != PrefsTextStyle::default() {
            node = PrefsNode::With {
                id,
                disabled,
                style,
                node: Box::new(node),
            };
        }
        Ok(Some(node))
    }

    fn content(&mut self, kind: &str, t: Table) -> Result<PrefsNode> {
        if matches!(
            kind,
            "stack" | "grid" | "card" | "tree" | "filter_bar" | "detail"
        ) && t.raw_get::<Value>("children")?.is_nil()
        {
            return Err(Error::runtime(format!("p.{kind} requires children")));
        }
        Ok(match kind {
            "stack" | "filter_bar" => PrefsNode::Stack {
                axis: match t.raw_get::<Option<String>>("axis")?.as_deref() {
                    None if kind == "filter_bar" => PrefsAxis::Horizontal,
                    None | Some("vertical") => PrefsAxis::Vertical,
                    Some("horizontal") => PrefsAxis::Horizontal,
                    _ => return Err(Error::runtime("stack axis must be horizontal or vertical")),
                },
                gap: gap(&t)?,
                children: self.children(&t)?,
            },
            "grid" => PrefsNode::Grid {
                columns: match t.raw_get::<Value>("columns")? {
                    Value::Nil => 2,
                    Value::Integer(n) if n > 0 && n <= u16::MAX.into() => n as u16,
                    _ => {
                        return Err(Error::runtime(
                            "columns must be a positive integer up to 65535",
                        ));
                    }
                },
                gap: gap(&t)?,
                children: self.children(&t)?,
            },
            "tree" => PrefsNode::Tree {
                title: id(&t, "title")?,
                children: self.children(&t)?,
            },
            "card" => PrefsNode::Card {
                title: t.raw_get("title")?,
                gap: gap(&t)?,
                children: self.children(&t)?,
            },
            "divider" => PrefsNode::Divider,
            "markdown" => markdown(&t)?,
            "link" => {
                // URL 解析器会修复缺斜杠、控制字符等错误；拒绝修复和内嵌凭据，只传规范化地址。
                let invalid = std::cell::Cell::new(false);
                let url = url::Url::options()
                    .syntax_violation_callback(Some(&|_| invalid.set(true)))
                    .parse(&t.raw_get::<String>("url")?)
                    .ok()
                    .filter(|url| {
                        !invalid.get()
                            && url.scheme() == "https"
                            && url.has_host()
                            && url.port() != Some(0)
                    })
                    .ok_or_else(|| {
                        Error::runtime("p.link requires a valid HTTPS URL without credentials")
                    })?;
                PrefsNode::Link {
                    label: id(&t, "label")?,
                    url: url.into(),
                }
            }
            "action_group" | "menu" | "dialog" if t.raw_get::<Value>("actions")?.is_nil() => {
                return Err(Error::runtime(format!("p.{kind} requires actions")));
            }
            "action_group" => PrefsNode::ActionGroup(self.actions(&t, "actions")?),
            "menu" => PrefsNode::Menu {
                label: id(&t, "label")?,
                actions: self.actions(&t, "actions")?,
            },
            "confirm" | "dialog" => {
                let label = id(&t, "label")?;
                let title = id(&t, "title")?;
                let message = id(&t, "message")?;
                // 确认框只有一个同名操作；取消始终由宿主提供，不绑定插件动作。
                let actions = if kind == "confirm" {
                    vec![self.action(t)?]
                } else {
                    self.actions(&t, "actions")?
                };
                // Windows 原生对话框以 NUL 截断文本，不能让可见后果与实际动作不符。
                if title.contains('\0')
                    || message.contains('\0')
                    || actions
                        .iter()
                        .any(|a| a.label.trim().is_empty() || a.label.contains('\0'))
                {
                    return Err(Error::runtime("invalid dialog text or action label"));
                }
                PrefsNode::Dialog {
                    label,
                    title,
                    message,
                    actions,
                }
            }
            "detail" => PrefsNode::Section {
                title: id(&t, "title")?,
                description: t.raw_get("description")?,
                collapsible: true,
                actions: Vec::new(),
                children: self.children(&t)?,
            },
            "section" => PrefsNode::Section {
                title: t.raw_get("title")?,
                description: t.raw_get("description")?,
                collapsible: flag(&t, "collapsible")?.unwrap_or(false),
                actions: self.actions(&t, "actions")?,
                children: self.children(&t)?,
            },
            "row" => {
                let trailing = match t.raw_get::<Option<AnyUserData>>("trailing")? {
                    Some(v) => self.node(v)?.map(Box::new),
                    None => None,
                };
                PrefsNode::Row {
                    title: t.raw_get("title")?,
                    description: t.raw_get("description")?,
                    icon: icon(&t)?,
                    badge: optional(&t, "badge", "badge", badge)?,
                    modified: flag(&t, "modified")?.unwrap_or(false),
                    on_reset: self.callback(
                        &t,
                        "on_reset",
                        !trailing.as_deref().is_some_and(PrefsNode::disabled),
                    )?,
                    trailing,
                }
            }
            "empty" => PrefsNode::Empty(self.empty(t)?),
            // 等价的语义构件共用同一种快照和宿主渲染，插件无需手写几层容器。
            "key_value" | "text"
                if kind == "key_value" || t.raw_get::<Value>("on_change")?.is_nil() =>
            {
                // 带标签的只读文本沿用键值行，不建编辑器或登记动作。
                let value = if kind == "text" {
                    let text = display_text(&t, "value")?.to_str()?;
                    if t.raw_get::<Value>("label")?.is_nil() {
                        return Ok(PrefsNode::Text(text.as_ref().into()));
                    }
                    text.to_owned()
                } else {
                    t.raw_get("value")?
                };
                PrefsNode::Row {
                    title: t.raw_get("label")?,
                    description: Some(value),
                    icon: icon(&t)?,
                    badge: None,
                    modified: false,
                    on_reset: None,
                    trailing: None,
                }
            }
            "metric" => PrefsNode::SummaryStrip(vec![metric(t)?]),
            "summary_strip" => {
                let items = list(&t, "items", metric)?;
                if items.is_empty() {
                    return Err(Error::runtime(
                        "p.summary_strip requires at least one metric",
                    ));
                }
                PrefsNode::SummaryStrip(items)
            }
            "meter" => PrefsNode::Meter(meter(t)?),
            "badge" => PrefsNode::Badge(badge(t)?),
            "callout" | "loading" | "error" => PrefsNode::Callout {
                title: if kind == "loading" {
                    t.raw_get::<Option<String>>("title")?
                        .unwrap_or_else(|| "正在加载…".into())
                } else {
                    t.raw_get("title")?
                },
                message: t.raw_get("message")?,
                tone: if kind == "error" {
                    PrefsTone::Destructive
                } else {
                    tone(&t, "tone")?
                },
                action: self.optional_action(&t, "action")?,
            },
            "island_preview" => PrefsNode::IslandPreview(preview_views(&t)?.into()),
            "image" => PrefsNode::Image(self.media.image(&t, false)?),
            "avatar" => PrefsNode::Avatar(self.media.image(&t, true)?),
            "qrcode" => PrefsNode::QrCode(self.media.qrcode(&t)?),
            "table" => {
                let columns: Vec<String> = read_array(t.raw_get("columns")?, Ok)?;
                if columns.is_empty() || columns.iter().any(|c| c.trim().is_empty()) {
                    return Err(Error::runtime("expected table column names"));
                }
                let rows = read_array(t.raw_get("rows")?, |row| {
                    let cells = read_array(row, Ok)?;
                    if cells.len() != columns.len() {
                        return Err(Error::runtime("table row does not match columns"));
                    }
                    Ok(cells)
                })?;
                PrefsNode::Table { columns, rows }
            }
            "sparkline" => chart::parse(PrefsChartKind::Sparkline, &t)?,
            "line_chart" => chart::parse(PrefsChartKind::Line, &t)?,
            "bar_chart" => chart::parse(PrefsChartKind::Bar, &t)?,
            "collection" => {
                let items = elements(&t, "items", "entity_item", |t| self.entity(t))?;
                distinct(items.iter().map(|i| i.id.as_str()))?;
                let reorderable = flag(&t, "reorderable")?.unwrap_or(false);
                let on_reorder = self.callback(&t, "on_reorder", reorderable)?;
                if reorderable && on_reorder.is_none() {
                    return Err(Error::runtime("reorderable collection requires on_reorder"));
                }
                PrefsNode::Collection {
                    items,
                    reorderable,
                    on_reorder,
                    empty: optional(&t, "empty", "empty", |t| self.empty(t))?,
                }
            }
            "entity_item" => PrefsNode::EntityItem(Box::new(self.entity(t)?)),
            "template_picker" => {
                let items = list(&t, "items", |item: Table| {
                    Ok(PrefsTemplate {
                        style: text_style(&item)?,
                        id: id(&item, "id")?,
                        title: item.raw_get("title")?,
                        description: item.raw_get("description")?,
                        icon: icon(&item)?,
                    })
                })?;
                distinct(items.iter().map(|i| i.id.as_str()))?;
                PrefsNode::TemplatePicker {
                    items,
                    on_select: self.key(&t, "on_select")?,
                }
            }
            // 托管项失焦即写，嵌套在草稿内也会绕过保存与取消。
            "setting" | "settings_section" if self.actions.on_close.is_some() => {
                return Err(Error::runtime(
                    "managed Settings cannot be used in p.subview",
                ));
            }
            "setting" => PrefsNode::ManagedSetting {
                key: id(&t, "key")?,
            },
            "settings_section" => PrefsNode::ManagedSettingsSection {
                keys: t
                    .raw_get::<Option<Table>>("keys")?
                    .map(|keys| read_array(keys, Ok))
                    .transpose()?,
                title: t.raw_get("title")?,
            },
            "action" => PrefsNode::Action(self.action(t)?),
            "secret" => PrefsNode::SecretInput {
                label: t.raw_get("label")?,
                has_value: flag(&t, "has_value")?
                    .ok_or_else(|| Error::runtime("missing has_value"))?,
                masked_hint: t.raw_get("masked_hint")?,
                placeholder: t.raw_get("placeholder")?,
                on_change: self
                    .bind(&t, "on_change", Binding::Secret)?
                    .ok_or_else(|| Error::runtime("missing on_change"))?,
                on_clear: self
                    .bind(&t, "on_clear", Binding::Clear)?
                    .ok_or_else(|| Error::runtime("missing on_clear"))?,
            },
            "range_pair" => {
                let low = number(&t, "low")?;
                let high = number(&t, "high")?;
                if low > high {
                    return Err(Error::runtime("range_pair requires low <= high"));
                }
                PrefsNode::RangePair {
                    low,
                    high,
                    bounds: bounds(&t, low, high)?,
                    on_change: self.key(&t, "on_change")?,
                    on_reset: self.callback(&t, "on_reset", true)?,
                }
            }
            "page" | "subview" => {
                return Err(Error::runtime(
                    "p.page and p.subview cannot be nested in children",
                ));
            }
            _ => {
                let field = input::parse(kind, &t)?;
                let on_change = match &field {
                    PrefsInput::FilePicker { value, .. } => self
                        .bind(&t, "on_change", Binding::File(value))?
                        .ok_or_else(|| Error::runtime("missing on_change"))?,
                    _ => self.key(&t, "on_change")?,
                };
                PrefsNode::Input {
                    label: t.raw_get("label")?,
                    field,
                    on_change,
                }
            }
        })
    }
}

#[cfg(test)]
mod navigation_tests {
    use super::*;

    #[test]
    fn scrollable_tabs_and_wrapping_metrics_keep_all_items() -> Result<()> {
        let lua = Lua::new();
        let root = lua
            .load(
                r#"
            local p, tabs = ..., {}
            for i = 1, 5 do
                local items = {}
                for j = 1, i do items[j] = {label="值", value=j, font="monospace"} end
                tabs[i] = {id=tostring(i), title="页", children={p.summary_strip{items=items}}}
            end
            return p.page{tabs=tabs}
        "#,
            )
            .call(constructors(&lua)?)?;
        let (page, _) = snapshot(root, None, &Default::default())?;
        assert_eq!(page.tabs.len(), 5);
        for (i, tab) in page.tabs.iter().enumerate() {
            assert!(matches!(&tab.children[0], PrefsNode::SummaryStrip(items)
                if items.len() == i + 1 && items[i].style.font.as_deref() == Some("monospace")));
        }
        Ok(())
    }

    #[test]
    fn draft_identity_follows_the_close_name_or_function_until_closed() -> Result<()> {
        let lua = Lua::new();
        let p = constructors(&lua)?;
        let (build, named): (Function, Table) = lua
            .load(
                r#"
            local p = ...
            local function a() end
            local function b() end
            return function(close)
                return p.page{tabs={{id="a",title="测试"}},subview=close and
                    p.subview{title="编辑",on_close=close,children={}}}
            end, {a=a, b=b}
        "#,
            )
            .call(p)?;
        let mut actions = Actions::default();
        let mut show = |close: Value| -> Result<Option<u64>> {
            let (page, next) = snapshot(build.call(close)?, Some(named.clone()), &actions)?;
            actions = next;
            Ok(page.subview.map(|s| s.draft_id))
        };
        let a = named.raw_get::<Value>("a")?;
        let first = show(a.clone())?;
        assert_eq!(show(a.clone())?, first);
        let second = show(named.raw_get("b")?)?;
        assert_ne!(second, first);
        let name = Value::String(lua.create_string("b")?);
        let third = show(name.clone())?;
        assert_ne!(third, second);
        named.raw_set("b", a)?;
        assert_eq!(show(name.clone())?, third);
        let fourth = show(Value::String(lua.create_string("a")?))?;
        assert_ne!(fourth, third);
        assert_eq!(show(Value::Nil)?, None);
        assert_ne!(show(Value::String(lua.create_string("a")?))?, fourth);
        Ok(())
    }

    #[test]
    fn links_reject_ambiguous_targets_and_popups_only_bind_available_actions() -> Result<()> {
        let lua = Lua::new();
        let p = constructors(&lua)?;
        let build = lua.load(r#"
            local p, url = ...
            local function run() end
            local remove = p.action {label="移除", style="destructive", on_click=run}
            return p.page {tabs={{id="test", title="测试", children={
                p.detail {title="详情", children={
                    p.link {label="帮助", url=url},
                    p.action_group {actions={p.action {visible=false}, remove}},
                    p.menu {label="操作", actions={p.action {label="稍候", loading=true, on_click=run}}},
                    p.dialog {label="更多", title="选择", message="操作", actions={remove}},
                    p.confirm {disabled=true, label="清空", title="清空？", message="不可撤销", on_click=run}
                }}
            }}}}
        "#).into_function()?;
        let decode = |url: &str| snapshot(build.call((p.clone(), url))?, None, &Actions::default());
        for url in [
            "http://example.org",
            "file:///C:/file",
            "https:example.org",
            "https:///example.org",
            "https://",
            "https://user@example.org",
            "https://example.org:0",
            "https://a\\b",
            "https://e\nxample.org",
            "https://example.org/%zz",
        ] {
            assert!(decode(url).is_err(), "{url:?}");
        }
        let (page, actions) = decode("HTTPS://EXAMPLE.ORG/help?q=1#intro")?;
        let PrefsNode::Section {
            children,
            collapsible: true,
            ..
        } = &page.tabs[0].children[0]
        else {
            panic!()
        };
        assert!(
            matches!(&children[0], PrefsNode::Link { url, .. } if url == "https://example.org/help?q=1#intro")
        );
        assert!(matches!(&children[1], PrefsNode::ActionGroup(items) if items.len() == 1));
        for (i, enabled) in [(2, false), (3, true), (4, false)] {
            let (PrefsNode::Menu { actions: items, .. } | PrefsNode::Dialog { actions: items, .. }) =
                children[i].content()
            else {
                panic!()
            };
            assert_eq!(actions.callbacks[&items[0].on_click].is_some(), enabled);
            if enabled {
                assert_eq!(items[0].style, ActionStyle::Destructive);
            }
        }
        Ok(())
    }
}
