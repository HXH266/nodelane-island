use super::{number, ui};
use island_core::{theme::controls::*, view::Color};
use mlua::{Error, Result, Table, Value};

fn surface(t: &Table, key: &str) -> Result<Option<Surface>> {
    Ok(match t.raw_get(key)? {
        Value::Nil => None,
        Value::String(s) => Some(Surface::Color(ui::color(&s.to_str()?)?)),
        Value::UserData(view) => Some(Surface::Canvas(ui::theme_canvas(&view)?)),
        _ => return Err(Error::runtime(format!("{key} 需要颜色或 ui.canvas"))),
    })
}

fn color(t: &Table, key: &str) -> Result<Option<Color>> {
    t.raw_get::<Option<String>>(key)?
        .as_deref()
        .map(ui::color)
        .transpose()
}

fn states(t: &Table) -> Result<States> {
    Ok(States {
        background: surface(t, "background")?,
        hover: surface(t, "hover")?,
        pressed: surface(t, "pressed")?,
    })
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
        c.button = ButtonStyle {
            states: states(&t)?,
            height: number(&t, "height", f32::MIN_POSITIVE)?,
            radius: number(&t, "radius", 0.)?,
            selected: surface(&t, "selected")?,
            disabled: surface(&t, "disabled")?,
            loading: surface(&t, "loading")?,
            foreground: color(&t, "foreground")?,
            disabled_foreground: color(&t, "disabled_foreground")?,
            border: color(&t, "border")?,
            border_width: number(&t, "border_width", 0.)?,
        };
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
                button = { background = skin, pressed = "#FF0000", height = 31 },
                segmented = { height = 25 }, toggle = { thumb = skin },
                progress = { fill = skin }, slider = { thumb_size = 10 },
                ring = { stroke_width = 3 }, gauge = { round = false },
                spinner = { size = 17 }, menu = { padding = 0 },
                focus = { offset = 3, width = 65 }, editor = { background = "#223344" }
            } }
        "##,
        )
        .eval()?;
    let c = parse(&spec)?;
    for body in [
        "button = { hover = function() end }",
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
        (&c.button.states.background, &c.toggle.thumb)
    else {
        panic!("两个控件都应保留画布");
    };
    assert_eq!(a.ops.len(), 1);
    assert!(std::sync::Arc::ptr_eq(&a.ops, &b.ops));
    assert_eq!(c.button.height, Some(31.));
    assert_eq!(c.segmented.height, Some(25.));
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
