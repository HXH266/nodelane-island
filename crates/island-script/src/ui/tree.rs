mod list;
mod stepper;
pub(super) use list::list;
pub(super) use stepper::stepper;

use super::options::{Finite, Options, Target};
use island_core::{
    activity::{ActivityViews, ExpandedSize, ExpandedViews, Extent, Presentation, TransientRoot},
    layout::{Identity, NodeId, Slot, ViewPath, segmented_cell},
    view::{
        Align, Button, ButtonHold, Common, EditorEvent, Grid, Key, MAX_GRID_ITEMS, MAX_PAGES, Rect,
        Ring, RingView, SegmentedOption, Size, Stack, View, ViewKind,
    },
};
use mlua::{AnyUserData, Error, FromLua, Function, Lua, Result, Table, Value};
use std::{
    collections::{BTreeMap, HashSet},
    num::NonZeroU16,
    sync::Arc,
};

// Children and callbacks live in Lua user values so that the VM can collect cycles,
// e.g. a Button whose on_click closure captures its own View.
struct Element {
    common: Common,
    kind: Kind,
    placed: bool,
}

enum Kind {
    // 已构建的子树，只有根节点可带 Lua 回调。
    Built(ViewKind),
    List,
    Stepper(stepper::Stepper),
    Stack {
        build: fn(Stack) -> ViewKind,
        spacing: f32,
        gaps: f32,
        align: Align,
    },
    Pager {
        grid: Option<Grid>,
        generation: u64,
        initial_page: u8,
        open_from: Arc<BTreeMap<Key, Key>>,
        notify: bool,
    },
    Ring(Ring),
    Button(Button, u64),
}

pub(super) fn leaf(lua: &Lua, opts: &Options, kind: ViewKind) -> Result<AnyUserData> {
    lua.create_any_userdata(Element {
        common: opts.common(if matches!(kind, ViewKind::Image(_)) {
            Target::Image
        } else {
            Target::View
        })?,
        placed: !matches!(kind, ViewKind::PageIndicator { count: 1, .. }),
        kind: Kind::Built(kind),
    })
}

fn view_arg(value: &AnyUserData) -> Result<mlua::UserDataRef<Element>> {
    if value.is::<Element>() {
        value.borrow()
    } else {
        Err(Error::runtime("expected an island.ui View"))
    }
}

pub(crate) fn theme_canvas(value: &AnyUserData) -> Result<island_core::view::Canvas> {
    // 只借用录制结果，主题表面不参与 View 回调路由，也不启动独立滚动时钟。
    if let Kind::Built(ViewKind::Canvas(c)) = &view_arg(value)?.kind
        && c.width > 0.
        && c.height > 0.
        && c.scroll.is_none()
        && !c.hover
    {
        return Ok(c.clone());
    }
    Err(Error::runtime(
        "主题表面需要宽高为正、不带 scroll 或 on_hover 的 ui.canvas",
    ))
}

fn children(lua: &Lua, args: &Table) -> Result<(Table, usize, bool)> {
    let mut items = Vec::with_capacity(args.raw_len());
    let mut count = 0usize;
    let mut placed = false;
    args.for_each(|key: Value, value: Value| {
        if let Value::Integer(index) = key {
            let child = AnyUserData::from_lua(value, lua)?;
            let element = view_arg(&child)?;
            if element.placed {
                count += 1;
                placed |= !matches!(element.kind, Kind::Built(ViewKind::Spacer { .. }));
            }
            items.push((index, child));
        }
        Ok(())
    })?;
    items.sort_unstable_by_key(|(index, _)| *index);
    let children = lua.create_table_with_capacity(items.len(), 0)?;
    for (index, (_, child)) in items.into_iter().enumerate() {
        children.raw_set(index + 1, child)?;
    }
    Ok((children, count, placed))
}

fn pager_grid(args: &Table, spec: Table) -> Result<Grid> {
    spec.for_each(|field: Value, _: Value| match field {
        Value::String(s) if s == "min_w" || s == "min_h" || s == "spacing" => Ok(()),
        _ => Err(Error::runtime(
            "pager grid only accepts min_w, min_h and spacing",
        )),
    })?;
    let min_w = spec.raw_get::<Finite>("min_w")?.0;
    let min_h = spec.raw_get::<Finite>("min_h")?.0;
    // 在 Lua 精度下排除负间距，极小的负数转成 DIP 后可能已经是 -0。
    let spacing = spec
        .raw_get::<Option<Value>>("spacing")?
        .map_or(Ok(0.), super::options::number)?;
    if min_w <= 0. || min_h <= 0. || spacing < 0. || !(spacing as f32).is_finite() {
        return Err(Error::runtime(
            "pager grid requires positive min_w and min_h and finite nonnegative spacing",
        ));
    }

    // 手排页允许稀疏下标；网格按原始下标路由动作，不能压紧空洞或丢弃尾项。
    let len = args.raw_len();
    let invalid = || Error::runtime("pager grid requires 1–32 consecutive items");
    if !(1..=MAX_GRID_ITEMS).contains(&len) {
        return Err(invalid());
    }
    let mut count = 0;
    args.for_each(|key: Value, value: Value| {
        match key {
            Value::Integer(i) if (1..=len as i64).contains(&i) => count += 1,
            Value::String(s) if s == "grid" || s == "padding" || s == "opacity" => {}
            Value::String(s) if s == "key" => {
                if !matches!(value, Value::String(k) if super::valid_key(&k.to_str()?)) {
                    return Err(Error::runtime(
                        "pager grid key must be nonempty text without NUL",
                    ));
                }
            }
            Value::String(s) => {
                return Err(Error::runtime(format!("pager grid does not accept {s:?}")));
            }
            _ => return Err(invalid()),
        }
        Ok(())
    })?;
    if count != len {
        return Err(invalid());
    }
    Ok(Grid {
        min_w,
        min_h,
        spacing: spacing as f32,
    })
}

pub(super) fn pager(lua: &Lua, args: Table, generation: u64) -> Result<AnyUserData> {
    // 按原类型读两端，避免数字被转换成 Key，或命中 ui.list 的内部身份。
    fn key(value: Value) -> Result<Key> {
        if let Value::String(s) = value {
            let s = s.to_str()?;
            if super::valid_key(&s) {
                return Ok(Key::from(s.as_ref()));
            }
        }
        Err(Error::runtime(
            "pager open_from keys and values must be nonempty strings without NUL",
        ))
    }
    let grid = args
        .raw_get::<Option<Table>>("grid")?
        .map(|spec| pager_grid(&args, spec))
        .transpose()?;
    let (pages, _, placed) = children(lua, &args)?;
    let count = pages.raw_len();
    if grid.is_none() && !(1..=usize::from(MAX_PAGES)).contains(&count) {
        return Err(Error::runtime("pager requires 1–8 pages"));
    }
    // 网格铺满正文，只读取显式声明的通用选项，防止 __index 补入 frame 或手排路由。
    let args = if grid.is_some() && args.metatable().is_some() {
        let opts = lua.create_table()?;
        for field in ["key", "padding", "opacity"] {
            opts.raw_set(field, args.raw_get::<Value>(field)?)?;
        }
        opts
    } else {
        args
    };
    // 与 on_change 共用从 1 开始的页码，按实际页数校验后再换算为宿主下标。
    let initial_page = match args.raw_get("initial_page")? {
        Value::Nil => 0,
        Value::Integer(page) if page > 0 && page as usize <= count => page as u8 - 1,
        _ => {
            return Err(Error::runtime(
                "pager initial_page must be an integer from 1 to the page count",
            ));
        }
    };
    let mut open_from = BTreeMap::new();
    if let Some(routes) = args.get::<Option<Table>>("open_from")? {
        routes.for_each(|source, page| {
            open_from.insert(key(source)?, key(page)?);
            Ok(())
        })?;
    }
    let change: Option<Function> = args.raw_get("on_change")?;
    let element = lua.create_any_userdata(Element {
        common: Options(Some(args)).common(Target::View)?,
        kind: Kind::Pager {
            grid,
            generation,
            initial_page,
            open_from: Arc::new(open_from),
            notify: change.is_some(),
        },
        placed,
    })?;
    element.set_user_value(pages)?;
    if let Some(change) = change {
        element.set_nth_user_value(2, change)?;
    }
    Ok(element)
}

pub(super) fn stack(lua: &Lua, args: Table, build: fn(Stack) -> ViewKind) -> Result<AnyUserData> {
    let (children, count, placed) = children(lua, &args)?;
    let opts = Options(Some(args));
    let common = opts.common(Target::Stack)?;
    let spacing = opts.number("spacing")?.unwrap_or_default();
    let element = lua.create_any_userdata(Element {
        common,
        placed,
        kind: Kind::Stack {
            build,
            spacing,
            gaps: spacing.max(0.) * count.saturating_sub(1) as f32,
            align: match opts.get::<String>("align")?.as_deref() {
                None | Some("center") => Align::Center,
                Some("start") => Align::Start,
                Some("end") => Align::End,
                _ => return Err(Error::runtime("align must be start, center or end")),
            },
        },
    })?;
    element.set_user_value(children)?;
    Ok(element)
}

pub(super) fn ring(lua: &Lua, (v, opts): (Value, Options), gauge: bool) -> Result<AnyUserData> {
    let (value, binding) = super::reading(v)?;
    let width = opts.number("width")?;
    if width.is_some_and(|n| n <= 0.) {
        return Err(Error::runtime("ring width must be positive"));
    }
    let clockwise = match opts.get::<String>("direction")?.as_deref() {
        None | Some("clockwise") => true,
        Some("counterclockwise") => false,
        _ => {
            return Err(Error::runtime(
                "direction must be clockwise or counterclockwise",
            ));
        }
    };
    // 用 Lua 原始精度校验整数段数、折回多圈角度，避免先转 f32 丢掉小数或起点。
    let number = |key, default| opts.get(key)?.map_or(Ok(default), super::finite_number);
    let segments = number("segments", 1.)?;
    if segments.fract() != 0. || !(1. ..=f64::from(Ring::MAX_SEGMENTS)).contains(&segments) {
        return Err(Error::runtime("segments must be an integer from 1 to 60"));
    }
    // 分段缝宽按角度固定，不能让圆头跨缝接上下一段。
    let round = match opts.get::<String>("cap")?.as_deref() {
        None | Some("flat") => false,
        Some("round") if segments == 1. => true,
        Some("round") => return Err(Error::runtime("round caps require segments = 1")),
        _ => return Err(Error::runtime("cap must be flat or round")),
    };
    // 反向读数仍让仪表开口朝下；作者指定起点时则只反转扫过方向。
    let start = match (gauge, clockwise) {
        (false, _) => 0.,
        (true, true) => 225.,
        (true, false) => 135.,
    };
    let element = lua.create_any_userdata(Element {
        common: opts.common(Target::View)?,
        placed: true,
        kind: Kind::Ring(Ring {
            value,
            binding,
            color: opts.color("color")?,
            width,
            start_angle: number("start_angle", start)?.rem_euclid(360.) as f32,
            clockwise,
            round,
            segments: segments as u8,
            gauge,
        }),
    })?;
    if let Some(center) = opts.get("center")? {
        view_arg(&center)?;
        element.set_user_value(center)?;
    }
    Ok(element)
}

pub(super) fn button(
    lua: &Lua,
    (child, click, opts): (AnyUserData, Option<Function>, Options),
    generation: u64,
) -> Result<AnyUserData> {
    // mlua 的 bool 接受任意真值；字符串 "false" 不能意外禁用按钮。
    let flag = |key| match opts.get::<Value>(key)? {
        None => Ok(false),
        Some(Value::Boolean(value)) => Ok(value),
        _ => Err(Error::runtime(format!("button {key} must be a boolean"))),
    };
    let accessible_name = match opts.get::<Value>("accessible_name")? {
        None => None,
        Some(Value::String(name))
            if !name.to_str()?.trim().is_empty() && !name.as_bytes().contains(&0) =>
        {
            Some(name.to_str()?.trim().into())
        }
        _ => {
            return Err(Error::runtime(
                "button accessible_name must be nonempty text without NUL",
            ));
        }
    };
    let repeat_ms = match opts.get::<Value>("repeat_ms")? {
        None => None,
        Some(Value::Integer(ms @ 50..=60000)) => NonZeroU16::new(ms as u16),
        _ => {
            return Err(Error::runtime(
                "button repeat_ms must be an integer from 50 to 60000",
            ));
        }
    };
    let long = opts.get::<Function>("on_long_press")?;
    let options = Button {
        accent: opts.color("accent")?,
        plain: match opts.get::<String>("style")?.as_deref() {
            None => false,
            Some("plain") => true,
            _ => return Err(Error::runtime("unknown button style")),
        },
        bounds: match opts.get::<String>("coverage")?.as_deref() {
            None => false,
            Some("bounds") => true,
            _ => return Err(Error::runtime("unknown button coverage")),
        },
        disabled: flag("disabled")?,
        loading: flag("loading")?,
        selected: flag("selected")?,
        accessible_name,
        hold: (long.is_some() || repeat_ms.is_some()).then_some(ButtonHold {
            long_press: long.is_some(),
            repeat_ms,
        }),
    };
    let enabled = options.enabled();
    if enabled && click.is_none() {
        return Err(Error::runtime("enabled button requires on_click"));
    }
    let element = lua.create_any_userdata(Element {
        common: opts.common(Target::View)?,
        kind: Kind::Button(options, generation),
        placed: view_arg(&child)?.placed,
    })?;
    element.set_user_value(child)?;
    if enabled {
        element.set_nth_user_value(2, click)?;
        if let Some(long) = long {
            element.set_nth_user_value(3, long)?;
        }
    }
    Ok(element)
}

pub(super) fn segmented(
    lua: &Lua,
    (value, change, args): (Value, Function, Table),
    generation: u64,
) -> Result<AnyUserData> {
    // mlua 的 String 和 bool 会隐式转换数字；稳定身份与禁用标记必须按原类型核对。
    fn string(v: Value) -> Result<Arc<str>> {
        if let Value::String(s) = v {
            let text = s.to_str()?;
            if !text.trim().is_empty() {
                return Ok(text.as_ref().into());
            }
        }
        Err(Error::runtime(
            "segmented value, keys and labels must be non-empty strings",
        ))
    }
    let value = Key(string(value)?);
    let count = args.raw_len();
    let invalid = || Error::runtime("segmented requires 2 to 4 consecutive options");
    if !(2..=4).contains(&count) {
        return Err(invalid());
    }
    // Lua 的 # 对稀疏表不确定，尾部孤立的选项也不能静默丢掉。
    args.for_each(|key: Value, _: Value| match key {
        Value::String(_) => Ok(()),
        Value::Integer(i) if (1..=count as i64).contains(&i) => Ok(()),
        _ => Err(invalid()),
    })?;
    let mut options = Vec::<SegmentedOption>::with_capacity(count);
    for i in 1..=count {
        let item: Table = args.raw_get(i)?;
        let key = Key(string(item.raw_get("key")?)?);
        if options.iter().any(|o| o.key == key) {
            return Err(Error::runtime("duplicate segmented option key"));
        }
        options.push(SegmentedOption {
            key,
            label: string(item.raw_get("label")?)?,
            disabled: match item.raw_get("disabled")? {
                Value::Nil => false,
                Value::Boolean(disabled) => disabled,
                _ => return Err(Error::runtime("segmented disabled must be boolean")),
            },
        });
    }
    if !options.iter().any(|o| o.key == value) {
        return Err(Error::runtime("segmented value must match an option key"));
    }
    string(args.raw_get("key")?)?;
    let opts = Options(Some(args));
    let element = leaf(
        lua,
        &opts,
        ViewKind::Segmented {
            value,
            options: options.into(),
            color: opts.color("color")?,
            generation,
        },
    )?;
    element.set_nth_user_value(2, change)?;
    Ok(element)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Button,
    Choice,
    PageChanged,
    CanvasHover,
    Editor(EditorEvent),
    Hold(ButtonHold),
    /// 当前快照允许请求的目标值。
    Toggle(bool),
    Slider,
}

#[derive(Clone)]
struct Callback {
    identity: Option<Identity>,
    path: ViewPath,
    action: Action,
    function: Function,
}

#[derive(Default)]
pub(crate) struct Actions {
    callbacks: Vec<Callback>,
    expanded_size: ExpandedSize,
    root_editor: Option<Vec<usize>>,
}

impl Actions {
    pub(crate) fn root_editor<'a>(
        &mut self,
        root: Option<&'a mut TransientRoot>,
    ) -> Result<Option<&'a mut View>> {
        let (Some(root), Some(path)) = (root, self.root_editor.take()) else {
            return Ok(None);
        };
        // 系统 EDIT 总在绘制层上方，仅允许横纵栈，不能盖住其他交互或嵌入按钮。
        let mut view = &mut root.view;
        for i in path {
            let (ViewKind::HStack(s) | ViewKind::VStack(s)) = &mut view.kind else {
                return Err(Error::runtime(
                    "Transient text_editor requires hstack or vstack ancestors",
                ));
            };
            view = &mut s.children[i];
        }
        Ok(Some(view))
    }

    // End 和下一次 Upsert 可能合并，不能只靠 VM 代次和 Key 识别一篇连续在场的文档。
    // 直接复用 ViewPath 的代次校验，让焦点、输入收件箱和回调同时失效。
    pub(crate) fn bind_editor(
        &mut self,
        field: Option<&mut View>,
        previous: Option<(Key, u64)>,
    ) -> Option<(Key, u64)> {
        let view = field?;
        let ViewKind::TextEditor { generation, .. } = &mut view.kind else {
            return None;
        };
        let key = view.common.key.as_ref()?;
        let document = previous
            .filter(|(old, _)| old == key)
            .unwrap_or_else(|| (key.clone(), crate::mailbox::next_revision()));
        *generation = document.1;
        for callback in &mut self.callbacks {
            if matches!(callback.action, Action::Editor(_)) {
                callback.path.generation = *generation;
            }
        }
        Some(document)
    }

    pub(crate) fn get(
        &self,
        node: &NodeId,
        path: &ViewPath,
        action: Action,
        prominent: bool,
    ) -> Option<Function> {
        let callback = self.callbacks.iter().find(|c| {
            c.action == action
                && match node {
                    NodeId::Path(_) => c.identity.is_none() && &c.path == path,
                    NodeId::Stable(id) => {
                        c.identity.as_ref() == Some(id) && c.path.same_scope(path)
                    }
                }
        })?;
        // 分页器换 Slot 会重置页坐标，同 Key 也不能接收原位置积压的翻页通知。
        if action == Action::PageChanged && &callback.path != path {
            return None;
        }
        // 其他控件同 Key 可换 Slot。强提醒实际按 XL 排版，即使声明 S 也有 bottom。
        if !matches!(action, Action::Button | Action::Hold(_))
            && callback.path.slot == Slot::Bottom
            && self.expanded_size == ExpandedSize::S
            && !prominent
        {
            return None;
        }
        Some(callback.function.clone())
    }
}

#[derive(Default)]
struct Snapshot {
    actions: Actions,
    expanded_background_size: Size,
    path: Vec<usize>,
    keys: HashSet<Key>,
    // 所在 Slot 及是否由宿主按网格分页。
    pager: Option<(Slot, bool)>,
}

impl Snapshot {
    fn background(&mut self, opts: &Options, field: &str, slot: Slot) -> Result<Option<View>> {
        let background = self.slot(opts, field, slot)?;
        if background.as_ref().is_some_and(|v| !v.is_background()) {
            let name = if slot == Slot::Background {
                format!("expanded.{field}")
            } else {
                field.to_owned()
            };
            return Err(Error::runtime(format!(
                "{name} requires an image, a nonempty positive-size canvas or a flat zstack of these layers with default layout"
            )));
        }
        // 两种背景与正文各自续接 Key。
        self.keys.clear();
        Ok(background)
    }

    fn compact(&mut self, compact: &Options, table: &Options) -> Result<ActivityViews> {
        let views = ActivityViews {
            background: self.background(table, "background", Slot::CapsuleBackground)?,
            background_vertical: self.background(
                table,
                "background_vertical",
                Slot::CapsuleBackground,
            )?,
            compact_leading: self.slot(compact, "leading", Slot::CompactLeading)?,
            compact_trailing: self.slot(compact, "trailing", Slot::CompactTrailing)?,
            ..Default::default()
        };
        // 同一胶囊内共用 Key，切换方向或展开时允许复用 Key 做形变迁移。
        self.keys.clear();
        Ok(views)
    }

    fn slot(&mut self, opts: &Options, field: &str, slot: Slot) -> Result<Option<View>> {
        opts.get(field)?
            .map(|v| {
                self.node(
                    v,
                    slot,
                    None,
                    Size::new(f32::MAX, f32::MAX),
                    slot.presentation() == Presentation::Expanded,
                )
            })
            .transpose()
    }

    fn node(
        &mut self,
        value: AnyUserData,
        slot: Slot,
        parent: Option<(&Key, usize)>,
        available: Size,
        controls: bool,
    ) -> Result<View> {
        let element = value.borrow::<Element>()?;
        // Layout grants the first occurrence of a Key in tree order stable identity.
        // Its unkeyed descendants are identified relative to that node, across moves.
        let key = element
            .common
            .key
            .as_ref()
            .filter(|k| self.keys.insert((*k).clone()));
        let child_parent = key.map(|k| (k, self.path.len())).or(parent);
        // 零面积子树仍须占据原 Key 和路径，但不能接收上一份快照的迟到动作。
        let available = if element.common.opacity > 0. {
            element.common.content_limit(available)
        } else {
            Size::default()
        };
        let visible = available.width > 0. && available.height > 0.;
        let room = (controls && visible).then_some(available);
        let path = |generation| ViewPath {
            slot,
            children: self.path.as_slice().into(),
            generation,
        };
        let mut register = |generation, action, index| -> Result<()> {
            self.actions.callbacks.push(Callback {
                identity: match &element.common.key {
                    Some(_) => key.cloned().map(Identity::Key),
                    None => parent
                        .map(|(k, depth)| Identity::Child(k.clone(), self.path[depth..].into())),
                },
                path: path(generation),
                action,
                function: value.nth_user_value(index)?,
            });
            Ok(())
        };
        match &element.kind {
            Kind::Button(b, generation)
            | Kind::Built(ViewKind::Button {
                options: b,
                generation,
                ..
            }) if visible && b.enabled() => {
                register(*generation, Action::Button, 2)?;
                if let Some(hold) = b.hold {
                    register(
                        *generation,
                        Action::Hold(hold),
                        if hold.long_press { 3 } else { 2 },
                    )?;
                }
            }
            Kind::Built(ViewKind::Slider { generation, .. }) if room.is_some() => {
                register(*generation, Action::Slider, 2)?;
            }
            Kind::Built(ViewKind::Canvas(c))
                if visible && !slot.is_background() && c.hover && c.width > 0. && c.height > 0. =>
            {
                register(c.generation, Action::CanvasHover, 2)?;
            }
            // 编辑通知来自已激活的文档，不是新命中。提交时隐藏同 Key 编辑框仍须交付确认和失焦。
            Kind::Built(ViewKind::TextEditor {
                options,
                generation,
                ..
            }) if controls => {
                for (_, event) in super::EDITOR_CALLBACKS {
                    if options.listens(event) {
                        register(*generation, Action::Editor(event), 2 + event as usize)?;
                    }
                }
            }
            Kind::Pager {
                grid,
                generation,
                notify,
                ..
            } => {
                if self.pager.is_some()
                    || !self.path.is_empty()
                    || slot.presentation() != Presentation::Expanded
                {
                    return Err(Error::runtime(
                        "pager must be the root of one Expanded Slot",
                    ));
                }
                if grid.is_some() && slot != Slot::Bottom {
                    return Err(Error::runtime("pager grid requires expanded.bottom"));
                }
                self.pager = Some((slot, grid.is_some()));
                if *notify && room.is_some() {
                    register(*generation, Action::PageChanged, 2)?;
                }
            }
            Kind::Built(ViewKind::Toggle {
                value, generation, ..
            }) if room.is_some() => register(*generation, Action::Toggle(!value), 2)?,
            // 外框可见不代表选项可见；按布局的同一内缩规则检查等宽选项。
            Kind::Built(ViewKind::Segmented {
                value: current,
                options,
                generation,
                ..
            }) if room.is_some_and(|s| {
                let rect = Rect::new(0., 0., s.width, s.height);
                let cell = segmented_cell(rect, options.len(), 0., 1.);
                cell.width > 0. && cell.height > 0.
            }) =>
            {
                let group =
                    key.ok_or_else(|| Error::runtime("segmented requires a unique group key"))?;
                let change: Function = value.nth_user_value(2)?;
                let path = path(*generation);
                // 只给可切换项登记动作。即使连续点击已排队，回传新值后旧点击也会失效。
                for option in options.iter().filter(|o| !o.disabled && o.key != *current) {
                    self.actions.callbacks.push(Callback {
                        identity: Some(Identity::Choice(group.clone(), option.key.clone())),
                        path: path.clone(),
                        action: Action::Choice,
                        function: change.clone(),
                    });
                }
            }
            _ => {}
        }
        if matches!(element.kind, Kind::List) {
            // 列表必须独占底栏、自由根或手排的一整页；网格子项无法保证行高和命中区。
            let page = self.pager == Some((slot, false)) && self.path.len() == 1;
            if !matches!(slot, Slot::Bottom | Slot::Root)
                || !(self.path.is_empty() || page)
                || self.actions.expanded_size == ExpandedSize::S
            {
                return Err(Error::runtime(
                    "ui.list requires expanded.bottom in M, L or XL, or Transient expanded.root",
                ));
            }
            if self.actions.expanded_size == ExpandedSize::M
                && value.user_value::<Table>()?.raw_len() > 1
            {
                return Err(Error::runtime(
                    "two ui.list rows require expanded.size = 'l' or 'xl'",
                ));
            }
        }
        let mut children = |available| -> Result<Vec<View>> {
            let items: Table = value.user_value()?;
            let mut children = Vec::with_capacity(items.raw_len());
            for (i, child) in items.sequence_values().enumerate() {
                self.path.push(i);
                children.push(self.node(child?, slot, child_parent, available, controls)?);
                self.path.pop();
            }
            Ok(children)
        };
        let kind = match &element.kind {
            // 同一张图用作全幅背景时按展开体首选尺寸处理，不能沿用正文的 size 和 fit。
            Kind::Built(ViewKind::Image(image)) => {
                let size = if slot == Slot::Background {
                    self.expanded_background_size
                } else {
                    slot.image_size(self.actions.expanded_size)
                };
                super::image::layer(&value, image, slot, size)?
            }
            Kind::Built(kind @ ViewKind::TextEditor { options, .. }) if slot == Slot::Root => {
                if options.style.multiline
                    || self.pager.is_some()
                    || self.actions.root_editor.is_some()
                    || key.is_none()
                    || !controls
                {
                    return Err(Error::runtime(
                        "Transient requires a single uniquely keyed, single-line text_editor without pager",
                    ));
                }
                // 临时岛关闭即撤销文档，不能承诺在关闭之后交付草稿。需要保存时显式确认。
                if [EditorEvent::Commit, EditorEvent::Cancel, EditorEvent::Blur]
                    .into_iter()
                    .any(|event| options.listens(event))
                {
                    return Err(Error::runtime(
                        "Transient text_editor uses on_change and on_submit, not on_commit, on_cancel or on_blur",
                    ));
                }
                self.actions.root_editor = Some(self.path.clone());
                kind.clone()
            }
            Kind::Built(kind) => {
                if matches!(
                    kind,
                    ViewKind::ScrollText { .. } | ViewKind::TextEditor { .. }
                ) && (!matches!(slot, Slot::Bottom | Slot::Root)
                    || !self.path.is_empty()
                    || self.actions.expanded_size == ExpandedSize::S
                    || self.pager.is_some()
                    || key.is_none())
                {
                    return Err(Error::runtime(
                        "scroll_text and text_editor require a unique key, no pager and expanded.bottom in M, L or XL, or Transient expanded.root",
                    ));
                }
                // 头像已在构造时解码，不经 Lua 子树；按布局的树序占用 Key，避免后续动作误接。
                if let ViewKind::AvatarGroup(avatars) = kind {
                    self.keys
                        .extend(avatars.iter().filter_map(|v| v.common.key.clone()));
                }
                kind.clone()
            }
            Kind::Pager {
                grid,
                generation,
                initial_page,
                open_from,
                notify,
            } => {
                // 只快照业务子项，宿主重排时不向动作路径中插入页、行或列。
                let pages = children(available)?;
                if !pages.iter().all(content) {
                    return Err(Error::runtime(if grid.is_some() {
                        "pager grid items require content"
                    } else {
                        "pager pages require content"
                    }));
                }
                ViewKind::Pager {
                    grid: *grid,
                    pages,
                    initial_page: *initial_page,
                    open_from: open_from.clone(),
                    notify: *notify,
                    generation: *generation,
                }
            }
            Kind::List => View::vstack(10., children(available)?).kind,
            Kind::Stack {
                build,
                spacing,
                gaps,
                align,
            } => {
                let mut kind = build(Stack {
                    children: Vec::new(),
                    spacing: *spacing,
                    align: *align,
                });
                // 先扣主轴实际间距；层叠不留间距。即使空间耗尽也须保留子树校验和 Key 顺序。
                let (stack, reserved) = match &mut kind {
                    ViewKind::HStack(s) => (s, Size::new(*gaps, 0.)),
                    ViewKind::VStack(s) => (s, Size::new(0., *gaps)),
                    ViewKind::ZStack(s) => (s, Size::default()),
                    _ => unreachable!(),
                };
                let available = Size::new(
                    available.width - reserved.width,
                    available.height - reserved.height,
                );
                stack.children = children(available)?;
                kind
            }
            Kind::Ring(ring) => {
                let center = value
                    .user_value::<Option<_>>()?
                    .map(|child| {
                        self.path.push(0);
                        let view = self.node(child, slot, child_parent, available, controls);
                        self.path.pop();
                        view.map(Box::new)
                    })
                    .transpose()?;
                ViewKind::Ring(RingView {
                    ring: *ring,
                    center,
                })
            }
            Kind::Button(options, generation) => {
                // 禁用和加载保留布局，但整棵子树的迟到动作都要失效。
                let available = if options.enabled() {
                    available
                } else {
                    Size::default()
                };
                self.path.push(0);
                let child = self.node(value.user_value()?, slot, child_parent, available, false)?;
                self.path.pop();
                ViewKind::Button {
                    child: Box::new(child),
                    options: options.clone(),
                    generation: *generation,
                }
            }
            Kind::Stepper(s) => {
                let visible = slot != Slot::Bottom || self.actions.expanded_size != ExpandedSize::S;
                // 三列还要扣掉自身两处共 20 DIP 间距；无余量时只排读数，不绑定左右按钮。
                let key =
                    key.filter(|_| visible && room.is_some_and(|r| r.width > 2. * stepper::GAP));
                self.stepper(s, key, slot, &value)?
            }
        };
        Ok(View {
            kind,
            common: element.common.clone(),
        })
    }
}

pub(crate) fn views(table: Table) -> Result<(ActivityViews, Actions)> {
    let compact = table.get("compact")?;
    let expanded: Options = table.get("expanded")?;
    if expanded.get::<Value>("root")?.is_some() {
        return Err(Error::runtime("expanded.root requires Transient"));
    }
    slot_views(table, &compact, &expanded)
}

fn slot_size(expanded: &Options) -> Result<(ExpandedSize, Option<f32>, Option<f32>)> {
    let (tier, width, height) = match expanded.get::<Value>("size")? {
        Some(Value::Table(t)) => {
            // 单根 View 的 fit、百分比和上下限没有分栏语义，不能静默忽略。
            t.for_each(|key: Value, _: Value| match key {
                Value::String(k) if k == "tier" || k == "w" || k == "h" => Ok(()),
                _ => Err(Error::runtime(
                    "expanded.size only accepts tier, w and h for Slots",
                )),
            })?;
            let size = Options(Some(t));
            let (w, h) = (size.number("w")?, size.number("h")?);
            if (w.is_none() && h.is_none())
                || w.is_some_and(|n| n <= 0.)
                || h.is_some_and(|n| n <= 0.)
            {
                return Err(Error::runtime("expanded.size requires positive DIP w or h"));
            }
            (size.get::<Value>("tier")?, w, h)
        }
        tier => (tier, None, None),
    };
    let tier = match tier {
        None => ExpandedSize::M,
        Some(Value::String(s)) if s == "s" => ExpandedSize::S,
        Some(Value::String(s)) if s == "m" => ExpandedSize::M,
        Some(Value::String(s)) if s == "l" => ExpandedSize::L,
        Some(Value::String(s)) if s == "xl" => ExpandedSize::Xl,
        _ => return Err(Error::runtime("expanded.size tier must be s, m, l or xl")),
    };
    Ok((tier, width, height))
}

fn slot_views(
    table: Table,
    compact: &Options,
    expanded: &Options,
) -> Result<(ActivityViews, Actions)> {
    let mut tree = Snapshot::default();
    let table = Options(Some(table));
    let mut views = tree.compact(compact, &table)?;
    views.compact_vertical = tree.slot(compact, "vertical", Slot::CompactVertical)?;
    tree.keys.clear();
    views.minimal = tree.slot(&table, "minimal", Slot::Minimal)?;
    tree.keys.clear();
    let (size, width, height) = slot_size(expanded)?;
    tree.actions.expanded_size = size;
    tree.expanded_background_size = size.preferred_size(width, height);
    let header_height = if let Some(value) = expanded.get("header_height")? {
        // 只有显式的零才隐藏顶行，不能把下溢到零的 Lua 数值当成整页排版。
        let height = super::options::number(value)?;
        let dip = height as f32;
        if size == ExpandedSize::S || !dip.is_finite() || (height != 0. && dip <= 0.) {
            return Err(Error::runtime(
                "expanded.header_height requires a nonnegative DIP value in M, L or XL",
            ));
        }
        Some(dip)
    } else {
        None
    };
    // 整页排版时跳过模板中的顶行，不占用正文的 Key，也不保留隐藏操作的回调。
    let header = if header_height == Some(0.) {
        &Options(None)
    } else {
        expanded
    };
    views.expanded = ExpandedViews {
        size,
        width,
        height,
        header_height,
        background: tree.background(expanded, "background", Slot::Background)?,
        leading: tree.slot(header, "leading", Slot::Leading)?,
        center: tree.slot(header, "center", Slot::Center)?,
        trailing: tree.slot(header, "trailing", Slot::Trailing)?,
        bottom: tree.slot(expanded, "bottom", Slot::Bottom)?,
    };
    if header_height == Some(0.) && !views.expanded.bottom.as_ref().is_some_and(content) {
        return Err(Error::runtime(
            "expanded.header_height = 0 requires bottom content",
        ));
    }
    if views.expanded.size == ExpandedSize::S && matches!(tree.pager, Some((Slot::Bottom, _))) {
        return Err(Error::runtime("Expanded-S has no bottom Slot for pager"));
    }
    Ok((views, tree.actions))
}

// 只验证结构，不根据颜色、透明度或文案猜测作者意图。
fn content(view: &View) -> bool {
    match &view.kind {
        ViewKind::Spacer { .. } | ViewKind::PageIndicator { count: 1, .. } => false,
        ViewKind::AvatarGroup(avatars) => !avatars.is_empty(),
        ViewKind::HStack(s) | ViewKind::VStack(s) | ViewKind::ZStack(s) => {
            s.children.iter().any(content)
        }
        ViewKind::Button { child, .. } => content(child),
        ViewKind::Text(t) => !t.content.is_empty(),
        ViewKind::ScrollText { content, .. } => !content.is_empty(),
        ViewKind::Canvas(c) => !c.ops.is_empty(),
        _ => true,
    }
}

// 用户可随时切换打扰等级；发布和预览都必须有对应内容，不能从另一种呈现拼凑。
pub(crate) fn validate_alert(views: &ActivityViews) -> Result<()> {
    let expanded = &views.expanded;
    if expanded.width.is_some() || expanded.height.is_some() {
        return Err(Error::runtime(
            "Alert does not support custom expanded.size",
        ));
    }
    if expanded.size == ExpandedSize::Xl {
        return Err(Error::runtime(
            "Alert does not support expanded.size = 'xl'",
        ));
    }
    for view in [
        &expanded.leading,
        &expanded.center,
        &expanded.trailing,
        &expanded.bottom,
    ]
    .into_iter()
    .flatten()
    {
        match view.kind {
            ViewKind::Pager { .. } => return Err(Error::runtime("Alert does not support pager")),
            ViewKind::ScrollText { .. } => {
                return Err(Error::runtime("Alert does not support scroll_text"));
            }
            ViewKind::TextEditor { .. } => {
                return Err(Error::runtime("Alert does not support text_editor"));
            }
            _ => {}
        }
    }
    validate_content(views, "Alert", true)
}

fn extent(size: &Options, key: &str) -> Result<Extent> {
    match size.get::<Value>(key)? {
        None => return Ok(Extent::Fit),
        Some(Value::String(s)) if s == "fit" => return Ok(Extent::Fit),
        Some(Value::String(s)) if s == "fill" => return Ok(Extent::Fraction(1.)),
        Some(Value::String(s)) => {
            if let Some(percent) = s.to_str()?.strip_suffix('%')
                && let Ok(n) = percent.parse::<f32>()
                && n > 0.
                && n <= 100.
            {
                return Ok(Extent::Fraction(n / 100.));
            }
        }
        Some(v) => {
            let n = Finite::parse(v)?.0;
            if n > 0. {
                return Ok(Extent::Dip(n));
            }
        }
    }
    Err(Error::runtime(format!(
        "size.{key} requires a positive DIP value, fit, fill or 0–100%"
    )))
}

pub(crate) fn transient_views(
    table: Table,
    compact_required: bool,
) -> Result<(ActivityViews, Option<Box<TransientRoot>>, Actions)> {
    let expanded: Options = table.get("expanded")?;
    let (views, root, actions) = if let Some(value) = expanded.get("root")? {
        for key in [
            "leading",
            "center",
            "trailing",
            "bottom",
            "background",
            "header_height",
        ] {
            if expanded.get::<Value>(key)?.is_some() {
                return Err(Error::runtime("expanded.root cannot be mixed with Slots"));
            }
        }
        let size = Options(expanded.get("size")?);
        let (min_w, max_w) = size.limits("min_w", "max_w")?;
        let (min_h, max_h) = size.limits("min_h", "max_h")?;
        if max_w < 34. || max_h < 34. {
            return Err(Error::runtime(
                "Transient maximum dimensions must be at least 34 DIP",
            ));
        }
        let mut tree = Snapshot::default();
        let views = tree.compact(&table.get("compact")?, &Options(Some(table)))?;
        if compact_required && !has_compact(&views) {
            return Err(Error::runtime("Transient requires compact content"));
        }
        // 自由根沿用 XL 的默认控件度量。
        tree.actions.expanded_size = ExpandedSize::Xl;
        let max = Size::new(max_w, max_h);
        let view = tree.node(value, Slot::Root, None, max, true)?;
        if !content(&view) {
            return Err(Error::runtime("Transient requires nonempty root content"));
        }
        let root = TransientRoot {
            view,
            width: extent(&size, "w")?,
            height: extent(&size, "h")?,
            min: Size::new(min_w, min_h),
            max,
        };
        (views, Some(Box::new(root)), tree.actions)
    } else {
        // __index 可以动态生成 View，分栏与 root 判定必须使用同一次读取的展开体。
        let compact = table.get("compact")?;
        let (views, actions) = slot_views(table, &compact, &expanded)?;
        validate_content(&views, "Transient", compact_required)?;
        if matches!(
            views.expanded.bottom.as_ref().map(|v| &v.kind),
            Some(ViewKind::TextEditor { .. })
        ) {
            return Err(Error::runtime(
                "Transient text_editor requires expanded.root",
            ));
        }
        (views, None, actions)
    };
    if actions
        .callbacks
        .iter()
        .any(|c| c.path.slot.presentation() == Presentation::Compact)
    {
        return Err(Error::runtime("Transient compact cannot contain actions"));
    }
    Ok((views, root, actions))
}

fn has_compact(views: &ActivityViews) -> bool {
    [&views.compact_leading, &views.compact_trailing]
        .into_iter()
        .flatten()
        .any(content)
}

fn validate_content(views: &ActivityViews, kind: &str, compact_required: bool) -> Result<()> {
    let expanded = &views.expanded;
    let top = [&expanded.leading, &expanded.center, &expanded.trailing]
        .into_iter()
        .flatten()
        .any(content);
    let bottom = expanded.size != ExpandedSize::S && expanded.bottom.as_ref().is_some_and(content);
    if compact_required && !has_compact(views) || !(top || bottom) {
        let required = if compact_required {
            "both compact and expanded"
        } else {
            "expanded"
        };
        return Err(Error::runtime(format!(
            "{kind} requires {required} content"
        )));
    }
    Ok(())
}
