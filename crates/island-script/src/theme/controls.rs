use super::{color, number, ui};
use island_core::theme::controls::*;
#[cfg(test)]
use island_core::view::Color;
use mlua::{Error, Result, Table, Value};

fn surface(t: &Table, key: &str) -> Result<Option<Surface>> {
    Ok(match t.raw_get(key)? {
        Value::Nil => None,
        Value::String(s) => Some(Surface::Color(ui::color(&s.to_str()?)?)),
        Value::UserData(view) => Some(Surface::Canvas(ui::theme_canvas(&view)?)),
        _ => return Err(Error::runtime(format!("{key} 需要颜色或 ui.canvas"))),
    })
}

fn states(t: &Table) -> Result<States> {
    Ok(States {
        background: surface(t, "background")?,
        hover: surface(t, "hover")?,
        pressed: surface(t, "pressed")?,
    })
}

fn button(t: &Table, base: Option<&ButtonAppearance>) -> Result<ButtonAppearance> {
    // 生成快照时逐项继承，整框只允许外观字段，不能通过主题改写覆盖范围。
    let mut style = base.cloned().unwrap_or_default();
    t.for_each(|key: Value, _: Value| {
        let name = key.as_string().and_then(|s| s.to_str().ok());
        let name = name.as_deref().unwrap_or_default();
        match name {
            "background" => style.states.background = surface(t, name)?,
            "hover" => style.states.hover = surface(t, name)?,
            "pressed" => style.states.pressed = surface(t, name)?,
            "selected" => style.selected = surface(t, name)?,
            "disabled" => style.disabled = surface(t, name)?,
            "loading" => style.loading = surface(t, name)?,
            "foreground" => style.foreground = color(t, name)?,
            "selected_foreground" => style.selected_foreground = color(t, name)?,
            "disabled_foreground" => style.disabled_foreground = color(t, name)?,
            "border" => style.border = color(t, name)?,
            "border_width" => style.border_width = number(t, name, 0.)?,
            "edge" if base.is_some() => style.edge = color(t, name)?,
            "edge" => return Err(Error::runtime("edge 仅用于 controls.button.bounds")),
            _ if base.is_some() => {
                return Err(Error::runtime(format!("button.bounds 不支持字段 {name}")));
            }
            _ => {}
        }
        Ok(())
    })?;
    Ok(style)
}

fn track(t: &Table) -> Result<TrackStyle> {
    Ok(TrackStyle {
        states: states(t)?,
        width: number(t, "width", f32::MIN_POSITIVE)?,
        height: number(t, "height", f32::MIN_POSITIVE)?,
        radius: number(t, "radius", 0.)?,
        fill: surface(t, "fill")?,
        thumb: surface(t, "thumb")?,
        thumb_size: number(t, "thumb_size", f32::MIN_POSITIVE)?,
        thumb_radius: number(t, "thumb_radius", 0.)?,
    })
}

fn ring(t: &Table) -> Result<RingStyle> {
    Ok(RingStyle {
        size: number(t, "size", f32::MIN_POSITIVE)?,
        stroke_width: number(t, "stroke_width", f32::MIN_POSITIVE)?,
        round: ui::flag(t, "round")?,
        background: surface(t, "background")?,
        fill: surface(t, "fill")?,
    })
}

pub(super) fn parse(spec: &Table) -> Result<Controls> {
    let mut c = Controls::default();
    let Some(groups) = spec.raw_get::<Option<Table>>("controls")? else {
        return Ok(c);
    };
    let group = |key: &str| groups.raw_get::<Option<Table>>(key);
    if let Some(t) = group("button")? {
        c.button.height = number(&t, "height", f32::MIN_POSITIVE)?;
        c.button.radius = number(&t, "radius", 0.)?;
        c.button.normal = button(&t, None)?;
        if let Some(bounds) = t.raw_get::<Option<Table>>("bounds")? {
            c.button.bounds = Some(Box::new(button(&bounds, Some(&c.button.normal))?));
        }
    }
    if let Some(t) = group("segmented")? {
        c.segmented = SegmentedStyle {
            states: states(&t)?,
            height: number(&t, "height", f32::MIN_POSITIVE)?,
            radius: number(&t, "radius", 0.)?,
            label_padding: number(&t, "label_padding", 0.)?,
            fill: surface(&t, "fill")?,
            disabled: surface(&t, "disabled")?,
            foreground: color(&t, "foreground")?,
            selected_foreground: color(&t, "selected_foreground")?,
            disabled_foreground: color(&t, "disabled_foreground")?,
        };
    }
    if let Some(t) = group("toggle")? {
        c.toggle = track(&t)?;
    }
    if let Some(t) = group("slider")? {
        c.slider = track(&t)?;
    }
    if let Some(t) = group("progress")? {
        c.progress = ProgressStyle {
            height: number(&t, "height", f32::MIN_POSITIVE)?,
            radius: number(&t, "radius", 0.)?,
            gap: number(&t, "gap", 0.)?,
            background: surface(&t, "background")?,
            buffer: surface(&t, "buffer")?,
            fill: surface(&t, "fill")?,
        };
    }
    if let Some(t) = group("ring")? {
        c.ring = ring(&t)?;
    }
    if let Some(t) = group("gauge")? {
        c.gauge = ring(&t)?;
    }
    if let Some(t) = group("spinner")? {
        c.spinner = ring(&t)?;
    }
    if let Some(t) = group("menu")? {
        c.menu = MenuStyle {
            background: color(&t, "background")?,
            foreground: color(&t, "foreground")?,
            hover: color(&t, "hover")?,
            pressed: color(&t, "pressed")?,
            border: color(&t, "border")?,
            border_width: number(&t, "border_width", 0.)?,
            radius: number(&t, "radius", 0.)?,
            padding: number(&t, "padding", 0.)?,
            row_height: number(&t, "row_height", f32::MIN_POSITIVE)?,
            width: number(&t, "width", f32::MIN_POSITIVE)?,
        };
    }
    if let Some(t) = group("focus")? {
        c.focus = FocusStyle {
            color: color(&t, "color")?,
            width: number(&t, "width", f32::MIN_POSITIVE)?,
            offset: number(&t, "offset", 0.)?,
        };
    }
    if let Some(t) = group("editor")? {
        c.editor = EditorStyle {
            background: color(&t, "background")?,
            foreground: color(&t, "foreground")?,
            placeholder: color(&t, "placeholder")?,
        };
    }
    Ok(c)
}

#[test]
fn controls_accept_recorded_surfaces_and_reject_invalid_snapshots() -> Result<()> {
    let lua = mlua::Lua::new();
    lua.globals()
        .set("ui", ui::install(&lua, std::path::Path::new("."), 1)?)?;
    let spec: Table = lua
        .load(
            r##"
            local count = 0
            local skin = ui.canvas(16, 8, function(g)
                count = count + 1
                g:rect(0, 0, 16, 8, { color = "#FEDCBA" })
            end)
            assert(count == 1)
            return { controls = {
                button = { background = skin, pressed = "#FF0000", height = 31,
                    selected_foreground = "#FFCC00", border_width = 2,
                    bounds = { pressed = skin, selected_foreground = "#ABCDEF",
                        border = "#334455", edge = "#12345680" } },
                segmented = { height = 25, selected_foreground = "#ABCDEF80" }, toggle = { thumb = skin },
                progress = { fill = skin }, slider = { thumb_size = 10 },
                ring = { stroke_width = 3 }, gauge = { round = false },
                spinner = { size = 17 }, menu = { padding = 0 },
                focus = { offset = 3, width = 65 }, editor = { background = "#223344" }
            } }
        "##,
        )
        .eval()?;
    let c = parse(&spec)?;
    for (value, expected) in [
        (None, None),
        (Some("#123456"), Some(Color::rgb(0x123456))),
        (Some("#12345600"), Some(Color::rgba(0x12345600))),
    ] {
        let bounds = lua.create_table()?;
        bounds.raw_set("edge", value)?;
        assert_eq!(button(&bounds, Some(&c.button.normal))?.edge, expected);
    }
    for body in [
        "button = { hover = function() end }",
        "button = { selected_foreground = '#123' }",
        "button = { edge = '#123456' }",
        "button = { bounds = true }",
        "button = { bounds = { height = 42 } }",
        "button = { bounds = { radius = 0 } }",
        "button = { bounds = { padding = 4 } }",
        "button = { bounds = { hover = ui.text('x') } }",
        "button = { bounds = { foreground = '#123' } }",
        "button = { bounds = { border_width = -1 } }",
        "button = { bounds = { edge = '#123' } }",
        "button = { bounds = { edge = ui.color.text.primary } }",
        "button = { bounds = { edge = ui.canvas(1, 1, function() end) } }",
        "segmented = { selected_foreground = false }",
        "slider = { thumb = ui.text('x') }",
        "ring = { fill = ui.canvas(0, 1, function() end) }",
        "toggle = { thumb = ui.canvas(1, 1, function() end, {on_hover=function() end}) }",
        "progress = { fill = ui.canvas(1, 1, function() end, {scroll={axis='x',period_ms=500}}) }",
        "spinner = { stroke_width = 0/0 }",
        "progress = { radius = -1 }",
        "focus = { width = -1 }",
        "editor = { background = '#FFFFFF0Z' }",
    ] {
        let t = lua
            .load(format!("return {{ controls = {{ {body} }} }}"))
            .eval()?;
        assert!(parse(&t).is_err(), "{body}");
    }
    drop(spec);
    drop(lua);
    // VM 退出后，宿主仍可读取同一次录制产生的共享指令。
    let (Some(Surface::Canvas(a)), Some(Surface::Canvas(b))) =
        (&c.button.normal.states.background, &c.toggle.thumb)
    else {
        panic!("两个控件都应保留画布");
    };
    assert_eq!(a.ops.len(), 1);
    assert!(std::sync::Arc::ptr_eq(&a.ops, &b.ops));
    assert_eq!(c.button.height, Some(31.));
    let normal = c.button.appearance(false);
    let bounds = c.button.appearance(true);
    assert_eq!(normal.selected_foreground, Some(Color::rgb(0xFFCC00)));
    assert_eq!(normal.edge, None);
    assert!(matches!(normal.states.pressed, Some(Surface::Color(_))));
    assert_eq!(bounds.selected_foreground, Some(Color::rgb(0xABCDEF)));
    assert_eq!(bounds.border, Some(Color::rgb(0x334455)));
    assert_eq!(bounds.border_width, Some(2.));
    assert_eq!(bounds.edge, Some(Color::rgba(0x12345680)));
    for layer in [&bounds.states.background, &bounds.states.pressed] {
        assert!(
            matches!(layer, Some(Surface::Canvas(c)) if std::sync::Arc::ptr_eq(&a.ops, &c.ops))
        );
    }
    assert_eq!(c.segmented.height, Some(25.));
    assert_eq!(
        c.segmented.selected_foreground,
        Some(Color::rgba(0xABCDEF80))
    );
    assert_eq!(c.gauge.round, Some(false));
    assert_eq!(c.editor.background, Some(Color::rgb(0x223344)));
    Ok(())
}

#[test]
fn editor_background_preserves_alpha_without_a_shader() -> Result<()> {
    let lua = mlua::Lua::new();
    for rgba in [0xFFFFFF00, 0x12345680] {
        let spec = lua
            .load(format!(
                "return {{ controls = {{ editor = {{ background = '#{rgba:08X}' }} }} }}"
            ))
            .eval()?;
        let theme = super::parse(spec)?;
        assert_eq!(theme.controls.editor.background, Some(Color::rgba(rgba)));
    }
    Ok(())
}
