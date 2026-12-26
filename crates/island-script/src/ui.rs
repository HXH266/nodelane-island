//! Plugin-thread View construction. Only the finished core trees leave this LuaJIT VM.
mod canvas;
pub(crate) mod image;
mod options;
#[cfg(test)]
mod tests;
mod tree;
pub use image::decode_image;

pub(crate) use options::{color, color_value, flag, read_array};
pub(crate) use tree::{Action, Actions, theme_canvas, transient_views, validate_alert, views};

use island_core::clock::ProgressBinding;
use island_core::theme::palette::{Role, Usage};
use island_core::view::{
    Color, ContentTransition, EDITOR_LIMIT, EditorEvent, EditorOptions, MAX_PAGES, NEWLINES,
    Progress, ProgressBar, ScrollMode, ScrollStyle, Series, SeriesKind, Stack, Symbol, SymbolId,
    Text, TextReveal, TextScroll, TextSelection, TextSpan, TextStyle, Truncate, ViewKind,
    editor_units,
};
use mlua::{AnyUserData, Error, FromLua, Lua, Result, Table, Value};
use options::{Finite, Options};
use std::{path::Path, sync::Arc};
use tree::leaf;

pub(crate) fn symbol(name: &str) -> Result<SymbolId> {
    SymbolId::parse(name).ok_or_else(|| Error::runtime(format!("unknown symbol: {name}")))
}

pub(crate) fn install(lua: &Lua, source_dir: &Path, generation: u64) -> Result<Table> {
    let ui = lua.create_table()?;
    ui.set("color", options::colors(lua)?)?;
    for (name, kind) in [
        ("hstack", ViewKind::HStack as fn(Stack) -> ViewKind),
        ("vstack", ViewKind::VStack),
        ("zstack", ViewKind::ZStack),
    ] {
        ui.set(
            name,
            lua.create_function(move |lua, t| tree::stack(lua, t, kind))?,
        )?;
    }
    ui.set(
        "spacer",
        lua.create_function(|lua, (min, opts): (Option<Finite>, Options)| {
            leaf(
                lua,
                &opts,
                ViewKind::Spacer {
                    min: min.map_or(0., |n| n.0),
                },
            )
        })?,
    )?;
    ui.set("text", lua.create_function(text)?)?;
    ui.set(
        "scroll_text",
        lua.create_function(move |lua, args| scroll_text(lua, args, generation))?,
    )?;
    ui.set(
        "text_editor",
        lua.create_function(move |lua, args| text_editor(lua, args, generation))?,
    )?;
    for (name, kind) in [
        ("waveform", SeriesKind::Waveform),
        ("equalizer", SeriesKind::Equalizer),
        ("sparkline", SeriesKind::Sparkline),
    ] {
        ui.set(
            name,
            lua.create_function(move |lua, args| series(lua, args, kind))?,
        )?;
    }
    ui.set(
        "pager",
        lua.create_function(move |lua, args| tree::pager(lua, args, generation))?,
    )?;
    ui.set(
        "page_indicator",
        lua.create_function(|lua, (page, count, opts): (Value, Value, Options)| {
            // 页码按 Lua 原始整数校验，避免转成 DIP 后小数被舍入为合法下标。
            if let (Value::Integer(page), Value::Integer(count)) = (page, count)
                && (1..=MAX_PAGES.into()).contains(&count)
                && (1..=count).contains(&page)
            {
                return leaf(
                    lua,
                    &opts,
                    ViewKind::PageIndicator {
                        index: page as u8 - 1,
                        count: count as u8,
                    },
                );
            }
            Err(Error::runtime(
                "page_indicator requires integers 1 <= page <= count <= 8",
            ))
        })?,
    )?;
    ui.set(
        "symbol",
        lua.create_function(|lua, (name, opts): (String, Options)| {
            let size = opts.number("size")?;
            if size.is_some_and(|n| n <= 0.) {
                return Err(Error::runtime("symbol size must be positive"));
            }
            let color = opts.color("color")?;
            let badge = match opts.get("badge")? {
                Some(Value::Boolean(true)) => {
                    let mut tint =
                        color.ok_or_else(|| Error::runtime("automatic badge requires a color"))?;
                    // 显式用途只约束前景。保留派生底色的原色和透明度，避免 opaque 抹掉 20% 衰减。
                    if tint.usage != Usage::Auto {
                        tint.role = Role::Fixed;
                        tint.usage = Usage::Auto;
                    }
                    Some(tint.with_alpha(f32::from(tint.a) / 255. * 0.2))
                }
                value => value.map(color_value).transpose()?,
            };
            leaf(
                lua,
                &opts,
                ViewKind::Symbol(Symbol {
                    id: symbol(&name)?,
                    size,
                    color,
                    badge,
                }),
            )
        })?,
    )?;
    ui.set("progress", lua.create_function(progress)?)?;
    for (name, gauge) in [("ring", false), ("gauge", true)] {
        ui.set(
            name,
            lua.create_function(move |lua, args| tree::ring(lua, args, gauge))?,
        )?;
    }
    ui.set(
        "spinner",
        lua.create_function(|lua, opts: Options| {
            let size = opts.number("size")?;
            if size.is_some_and(|n| n <= 0.) {
                return Err(Error::runtime("spinner size must be positive"));
            }
            leaf(
                lua,
                &opts,
                ViewKind::Spinner {
                    size,
                    color: opts.color("color")?,
                },
            )
        })?,
    )?;
    image::install(lua, &ui, source_dir)?;
    canvas::install(lua, &ui, generation)?;
    ui.set(
        "list",
        lua.create_function(move |lua, args| tree::list(lua, args, generation))?,
    )?;
    ui.set(
        "button",
        lua.create_function(move |lua, args| tree::button(lua, args, generation))?,
    )?;
    ui.set(
        "toggle",
        lua.create_function(
            move |lua, (value, change, opts): (mlua::Value, mlua::Function, Options)| {
                // mlua 默认把 0 和空字符串也当作真；开关只接受显式布尔值。
                let mlua::Value::Boolean(value) = value else {
                    return Err(Error::runtime("toggle value must be a boolean"));
                };
                let element = leaf(
                    lua,
                    &opts,
                    ViewKind::Toggle {
                        value,
                        color: opts.color("color")?,
                        generation,
                    },
                )?;
                element.set_nth_user_value(2, change)?;
                Ok(element)
            },
        )?,
    )?;
    ui.set(
        "stepper",
        lua.create_function(move |lua, args| tree::stepper(lua, args, generation))?,
    )?;
    ui.set(
        "segmented",
        lua.create_function(move |lua, args| tree::segmented(lua, args, generation))?,
    )?;
    ui.set(
        "slider",
        lua.create_function(
            move |lua, (v, commit, opts): (Finite, mlua::Function, Options)| {
                let element = leaf(
                    lua,
                    &opts,
                    ViewKind::Slider {
                        progress: Progress {
                            value: v.0.clamp(0., 1.),
                            binding: None,
                            color: opts.color("color")?,
                        },
                        generation,
                    },
                )?;
                element.set_nth_user_value(2, commit)?;
                Ok(element)
            },
        )?,
    )?;
    Ok(ui)
}

// 时钟与仪表在 Lua 原始精度下校验时间和角度，不能先转成 DIP。
pub(crate) fn finite_number(value: Value) -> Result<f64> {
    let n = options::number(value)?;
    n.is_finite()
        .then_some(n)
        .ok_or_else(|| Error::runtime("expected a finite number"))
}

// 在 Lua 原始精度下判断范围，先转 f32 会把微小越界值舍入到 0 或 1。
pub(crate) fn normalized(v: Value) -> Result<f32> {
    match v {
        Value::Integer(n @ 0..=1) => Ok(n as f32),
        Value::Number(n) if (0. ..=1.).contains(&n) => Ok(n as f32),
        _ => Err(Error::runtime("expected a number in [0, 1]")),
    }
}

fn reading(v: Value) -> Result<(f32, Option<ProgressBinding>)> {
    if matches!(v, Value::UserData(_)) {
        let binding = crate::clock::progress(v)?;
        return Ok((binding.initial(), Some(binding)));
    }
    // 数值进度条、环和仪表沿用原来的截断规则和弹簧过渡。
    Ok((Finite::parse(v)?.0.clamp(0., 1.), None))
}

fn series(lua: &Lua, (values, opts): (Table, Options), kind: SeriesKind) -> Result<AnyUserData> {
    // 限制单个 View 的弹簧数量，按原始下标取值，不静默截断带空洞的 Lua 数组。
    let n = values.raw_len();
    if !(2..=128).contains(&n) {
        return Err(Error::runtime("expected 2–128 samples"));
    }
    let mut samples = vec![f32::NAN; n];
    values.for_each(|index: mlua::Value, value| {
        if let mlua::Value::Integer(i) = index
            && (1..=n as i64).contains(&i)
        {
            samples[i as usize - 1] = normalized(value)?;
            return Ok(());
        }
        Err(Error::runtime(
            "expected a dense array of samples in [0, 1]",
        ))
    })?;
    if samples.iter().any(|v| v.is_nan()) {
        return Err(Error::runtime("missing sample"));
    }
    let (progress, binding) = match opts.get("progress")? {
        None => (1., None),
        Some(_) if kind != SeriesKind::Waveform => {
            return Err(Error::runtime("only waveform supports progress"));
        }
        Some(v @ Value::UserData(_)) => reading(v)?,
        Some(v) => (normalized(v)?, None),
    };
    leaf(
        lua,
        &opts,
        ViewKind::Series(Series {
            kind,
            samples: samples.into(),
            color: opts.color("color")?,
            progress,
            binding,
            instant: opts.instant_chart()?,
        }),
    )
}

fn progress(lua: &Lua, (v, opts): (Value, Options)) -> Result<AnyUserData> {
    let (value, binding) = reading(v)?;
    let progress = Progress {
        value,
        binding,
        color: opts.color("color")?,
    };
    let buffer = opts.number("buffer")?.map(|v| v.clamp(progress.value, 1.));
    let track = opts.color("track")?.unwrap_or(Color::SURFACE_SUBTLE);
    // 按 Lua 原始精度校验，避免接近整数的小数转成 f32 后被接受。
    let segments = match opts.get("segments")? {
        None => 1,
        Some(Value::Integer(n @ 1..=64)) => n as u8,
        Some(Value::Number(n)) if n.fract() == 0. && (1. ..=64.).contains(&n) => n as u8,
        _ => return Err(Error::runtime("segments must be an integer from 1 to 64")),
    };
    let indeterminate = match opts.get("indeterminate")? {
        None => false,
        Some(Value::Boolean(b)) => b,
        _ => return Err(Error::runtime("indeterminate must be a boolean")),
    };
    if indeterminate && binding.is_some() {
        return Err(Error::runtime(
            "indeterminate progress cannot use a clock binding",
        ));
    }
    // 显式传默认值也沿用原绘制路径。
    if buffer.is_none() && track == Color::SURFACE_SUBTLE && segments == 1 && !indeterminate {
        return leaf(lua, &opts, ViewKind::Progress(progress));
    }
    leaf(
        lua,
        &opts,
        ViewKind::ProgressBar(ProgressBar {
            progress,
            buffer,
            track,
            segments,
            indeterminate,
        }),
    )
}

fn text_style(opts: &Options, default: TextStyle) -> Result<TextStyle> {
    Ok(match opts.get::<String>("style")?.as_deref() {
        None => default,
        Some("label") => TextStyle::Label,
        Some("metric") => TextStyle::Metric,
        Some("title") => TextStyle::Title,
        Some("subtitle") => TextStyle::Subtitle,
        Some("kpi") => TextStyle::Kpi,
        Some("caption") => TextStyle::Caption,
        _ => return Err(Error::runtime("unknown text style")),
    })
}

fn valid_key(s: &str) -> bool {
    !s.trim().is_empty() && !s.contains('\0')
}

fn optional_text(args: &Table, field: &str) -> Result<Option<Arc<str>>> {
    match args.raw_get(field)? {
        Value::Nil => Ok(None),
        Value::String(s) if valid_key(&s.to_str()?) => Ok(Some(s.to_str()?.as_ref().into())),
        _ => Err(Error::runtime(format!(
            "{field} must be a nonempty UTF-8 string without NUL"
        ))),
    }
}

pub(crate) fn directwrite_font_name(args: &Table) -> Result<Option<Arc<str>>> {
    let font = optional_text(args, "font")?;
    if font
        .as_deref()
        .is_some_and(|s| s.contains(char::is_control))
    {
        return Err(Error::runtime("font must not contain control characters"));
    }
    Ok(font)
}

pub(crate) fn font_name(args: &Table) -> Result<Option<Arc<str>>> {
    // 编辑框和偏好构件自身的 font 沿用原有限制；主题字族由绘制端按平台回退。
    let font = directwrite_font_name(args)?;
    if font
        .as_deref()
        .is_some_and(|s| s.encode_utf16().count() > 31)
    {
        return Err(Error::runtime("font must be at most 31 UTF-16 units"));
    }
    Ok(font)
}

pub(crate) fn font_size(value: Value) -> Result<Option<f32>> {
    if value.is_nil() {
        return Ok(None);
    }
    let size = options::number(value)?;
    if !(8.0..=48.0).contains(&size) {
        return Err(Error::runtime("font_size must be in 8..48 DIP"));
    }
    Ok(Some(size as f32))
}

// 两种正文都依赖稳定 Key，不能让 Lua 把数值隐式转成字符串。
fn document_text(name: &str, content: Value, args: &Table) -> Result<mlua::LuaString> {
    let Value::String(content) = content else {
        return Err(Error::runtime(format!("{name} requires a UTF-8 string")));
    };
    if !matches!(args.raw_get("key")?, Value::String(s) if valid_key(&s.to_str()?)) {
        return Err(Error::runtime(format!(
            "{name} requires a nonempty string key without NUL"
        )));
    }
    Ok(content)
}

const EDITOR_CALLBACKS: [(&str, EditorEvent); 9] = [
    ("on_commit", EditorEvent::Commit),
    ("on_change", EditorEvent::Change),
    ("on_focus", EditorEvent::Focus),
    ("on_blur", EditorEvent::Blur),
    ("on_submit", EditorEvent::Submit),
    ("on_cancel", EditorEvent::Cancel),
    ("on_selection_change", EditorEvent::SelectionChange),
    ("on_previous", EditorEvent::Previous),
    ("on_next", EditorEvent::Next),
];

fn editor_index(v: Value) -> Result<usize> {
    match v {
        Value::Integer(n) if (0..=EDITOR_LIMIT as i64).contains(&n) => Ok(n as usize),
        _ => Err(Error::runtime(
            "text_editor index must be an integer in 0..32767",
        )),
    }
}

fn text_editor(lua: &Lua, (content, args): (Value, Table), generation: u64) -> Result<AnyUserData> {
    let content = document_text("text_editor", content, &args)?;
    let opts = Options(Some(args.clone()));
    let multiline = flag(&args, "multiline")?.unwrap_or(true);
    let readonly = flag(&args, "readonly")?.unwrap_or(false);
    let submit_on_enter = match args.raw_get("enter_behavior")? {
        Value::Nil => !multiline,
        Value::String(s) if s == "submit" => true,
        Value::String(s) if s == "newline" && multiline => false,
        _ => {
            return Err(Error::runtime(
                "enter_behavior must be submit or, for multiline, newline",
            ));
        }
    };
    let max_length = match args.raw_get("max_length")? {
        Value::Nil => EDITOR_LIMIT,
        value => editor_index(value)?,
    };
    if max_length == 0 {
        return Err(Error::runtime("max_length must be in 1..32767"));
    }
    let selection = if let Some(t) = args.raw_get::<Option<Table>>("selection")? {
        Some(TextSelection {
            start: editor_index(t.raw_get("start")?)?,
            length: match t.raw_get("length")? {
                Value::Nil => 0,
                v => editor_index(v)?,
            },
        })
    } else {
        None
    };
    let role = text_style(&opts, TextStyle::Subtitle)?;
    let size = font_size(args.get("font_size")?)?.unwrap_or(role.metrics().size);
    let font = font_name(&args)?;
    let placeholder = optional_text(&args, "placeholder")?.unwrap_or_else(|| "点击输入…".into());
    // 先合并 CRLF，再统一阅读态识别的硬换行；常见的 LF 正文无需临时副本。
    let raw = content.to_str()?;
    let normalized = raw
        .contains(|c| c != '\n' && NEWLINES.contains(&c))
        .then(|| raw.replace("\r\n", "\n").replace(NEWLINES, "\n"));
    let content = normalized.as_deref().unwrap_or(&raw);
    if content.contains('\0') || editor_units(content) > max_length {
        return Err(Error::runtime(
            "text_editor content contains NUL or exceeds max_length (UTF-16 with CRLF)",
        ));
    }
    if !multiline && (content.contains('\n') || placeholder.contains(NEWLINES)) {
        return Err(Error::runtime(
            "single-line text_editor does not accept line breaks",
        ));
    }
    let mut events = 0;
    let mut callbacks = Vec::new();
    for (name, event) in EDITOR_CALLBACKS {
        if let Some(f) = args.raw_get::<Option<mlua::Function>>(name)? {
            if multiline && matches!(event, EditorEvent::Previous | EditorEvent::Next) {
                return Err(Error::runtime(
                    "on_previous and on_next require multiline=false",
                ));
            }
            events |= event.bit();
            callbacks.push((event, f));
        }
    }
    if !readonly
        && events
            & (EditorEvent::Commit.bit()
                | EditorEvent::Change.bit()
                | EditorEvent::Submit.bit()
                | EditorEvent::Blur.bit())
            == 0
    {
        return Err(Error::runtime(
            "editable text_editor needs on_commit, on_change, on_submit or on_blur",
        ));
    }
    let element = leaf(
        lua,
        &opts,
        ViewKind::TextEditor {
            content: content.into(),
            placeholder,
            options: EditorOptions {
                style: ScrollStyle {
                    font,
                    size,
                    multiline,
                    ..role.into()
                },
                color: opts.color("color")?.unwrap_or(Color::TEXT_PRIMARY),
                max_length,
                readonly,
                autofocus: flag(&args, "autofocus")?.unwrap_or(false),
                submit_on_enter,
                selection,
                events,
            }
            .into(),
            generation,
        },
    )?;
    for (event, f) in callbacks {
        element.set_nth_user_value(2 + event as usize, f)?;
    }
    Ok(element)
}

fn scroll_text(lua: &Lua, (content, args): (Value, Table), generation: u64) -> Result<AnyUserData> {
    let content = document_text("scroll_text", content, &args)?;
    let opts = Options(Some(args));
    for field in ["lines", "truncate", "transition"] {
        if opts.get::<Value>(field)?.is_some() {
            return Err(Error::runtime(format!(
                "scroll_text does not support {field}"
            )));
        }
    }
    leaf(
        lua,
        &opts,
        ViewKind::ScrollText {
            content: content.to_str()?.as_ref().into(),
            style: text_style(&opts, TextStyle::Label)?,
            color: opts.color("color")?,
            generation,
        },
    )
}

fn text_scroll(scroll: Table) -> Result<TextScroll> {
    let progress = scroll.raw_get::<Option<Value>>("progress")?;
    let mode = match scroll.raw_get("mode")? {
        Value::Nil => ScrollMode::Once,
        Value::String(s) if s == "once" => ScrollMode::Once,
        Value::String(s) if s == "loop" => ScrollMode::Loop,
        Value::String(s) if s == "bounce" => ScrollMode::Bounce,
        _ => return Err(Error::runtime("scroll mode must be once, loop or bounce")),
    };
    // 即使显式传了默认值，进度绑定也不能同时交给宿主自动计时。
    scroll.for_each(
        |field: mlua::LuaString, _: Value| match field.to_str()?.as_ref() {
            "progress" => Ok(()),
            _ if progress.is_some() => Err(Error::runtime("scroll progress must be used alone")),
            "mode" | "speed" | "duration_ms" | "delay_ms" => Ok(()),
            "end_delay_ms" if mode == ScrollMode::Bounce => Ok(()),
            "gap" if mode == ScrollMode::Loop => Ok(()),
            key => Err(Error::runtime(format!("unsupported scroll field: {key}"))),
        },
    )?;
    if let Some(value) = progress {
        return crate::clock::progress(value).map(TextScroll::Progress);
    }

    // 在 Lua 原始精度下验证毫秒整数，避免 f32 舍入吞掉小数或越界值。
    let number = |key: &str| {
        scroll
            .raw_get::<Option<Value>>(key)?
            .map(options::number)
            .transpose()
    };
    let ms = |key: &str, min: u32| {
        let Some(n) = number(key)? else {
            return Ok(None);
        };
        if n.fract() != 0. || !(f64::from(min)..=f64::from(u32::MAX)).contains(&n) {
            return Err(Error::runtime(format!(
                "{key} must be an integer in {min}..4294967295"
            )));
        }
        Ok(Some(n as u32))
    };
    let duration_ms = ms("duration_ms", 1)?;
    let speed = number("speed")?;
    if duration_ms.is_some() && speed.is_some() {
        return Err(Error::runtime(
            "scroll speed and duration_ms are mutually exclusive",
        ));
    }
    let speed = speed.unwrap_or(32.) as f32;
    let gap = number("gap")?.unwrap_or(24.);
    if !speed.is_finite() || speed <= 0. || !(0. ..=f64::from(f32::MAX)).contains(&gap) {
        return Err(Error::runtime(
            "scroll requires finite speed > 0 and gap >= 0",
        ));
    }
    Ok(TextScroll::Auto {
        mode,
        speed,
        duration_ms,
        delay_ms: ms("delay_ms", 0)?.unwrap_or_default(),
        end_delay_ms: ms("end_delay_ms", 0)?.unwrap_or_default(),
        gap: gap as f32,
    })
}

fn text(lua: &Lua, (content, opts): (Value, Options)) -> Result<AnyUserData> {
    let (content, spans) = match content {
        Value::Table(parts) => text_parts(parts)?,
        // 保留原来 mlua 对单个字符串（含数字转换）的语义。
        value => (String::from_lua(value, lua)?, Vec::new()),
    };
    let truncate = match opts.get::<String>("truncate")?.as_deref() {
        None | Some("tail") => Truncate::Tail,
        Some("head") => Truncate::Head,
        Some("middle") => Truncate::Middle,
        _ => return Err(Error::runtime("truncate must be head, middle or tail")),
    };
    let style = text_style(&opts, TextStyle::Label)?;
    let reveal = match opts.get::<String>("reveal")?.as_deref() {
        None | Some("sweep") => TextReveal::Sweep,
        Some("step") => TextReveal::Step,
        _ => return Err(Error::runtime("reveal must be sweep or step")),
    };
    let transition = match opts.get::<String>("transition")?.as_deref() {
        None => None,
        Some("numeric") => Some(ContentTransition::Numeric),
        Some("fade") => Some(ContentTransition::Fade),
        Some("none") => Some(ContentTransition::Instant),
        _ => return Err(Error::runtime("unknown text transition")),
    };
    let lines = opts
        .get("lines")?
        .map(options::number)
        .transpose()?
        .unwrap_or(1.);
    if lines.fract() != 0. || !(1. ..=255.).contains(&lines) {
        return Err(Error::runtime("lines must be an integer from 1 to 255"));
    }
    let scroll = opts.get::<Table>("scroll")?.map(text_scroll).transpose()?;
    if scroll.is_some() {
        if lines != 1. || content.contains(NEWLINES) {
            return Err(Error::runtime(
                "text scroll requires a single line without line breaks",
            ));
        }
        if transition == Some(ContentTransition::Numeric) {
            return Err(Error::runtime(
                "text scroll does not support numeric transition",
            ));
        }
    }
    leaf(
        lua,
        &opts,
        ViewKind::Text(Text {
            content: content.into(),
            spans: spans.into(),
            truncate,
            scroll,
            style,
            color: opts.color("color")?,
            fill_color: opts.color("fill_color")?,
            reveal,
            lines: lines as u8,
            transition,
        }),
    )
}

fn text_parts(parts: Table) -> Result<(String, Vec<TextSpan>)> {
    // 每段都可能需要独立的画刷和跨行命中测试，限制单个 View 的开销。
    if !(1..=64).contains(&parts.raw_len()) {
        return Err(Error::runtime("text requires 1–64 parts"));
    }
    let mut content = String::new();
    let mut offset = 0;
    let mut spans = read_array(parts, |part| {
        let (value, color, highlight, progress) = match part {
            Value::String(s) => (s, None, false, None),
            Value::Table(t) => {
                let Value::String(s) = t.raw_get("text")? else {
                    return Err(Error::runtime("text part requires a text string"));
                };
                let highlight = flag(&t, "highlight")?.unwrap_or(false);
                let opts = Options(Some(t));
                let progress = opts
                    .get("progress")?
                    .map(crate::clock::progress)
                    .transpose()?;
                (s, opts.color("color")?, highlight, progress)
            }
            _ => return Err(Error::runtime("expected a string or a text part")),
        };
        let s = value.to_str()?;
        let start = offset;
        offset += s.encode_utf16().count();
        let end = u32::try_from(offset).map_err(|_| Error::runtime("text is too long"))?;
        content.push_str(&s);
        Ok(TextSpan {
            range: start as u32..end,
            color,
            highlight,
            progress,
        })
    })?;
    // 无修饰的片段拼接后与普通字符串共享缓存和数字过渡。
    spans.retain(|s| {
        !s.range.is_empty() && (s.color.is_some() || s.highlight || s.progress.is_some())
    });
    Ok((content, spans))
}
