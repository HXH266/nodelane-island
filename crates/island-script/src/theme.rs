use crate::{mailbox::Sender, ui};
use island_core::{SpringPreset, theme::Theme, view::Color};
use mlua::{Error, Lua, Result, Table, Value};
use std::{fmt::Write, path::Path, slice, sync::Arc};
use windows::{
    Win32::Graphics::Direct3D::{Fxc::D3DCompile, ID3DBlob},
    core::s,
};

mod layout;
mod palette;
mod shape;
mod typography;

fn bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: 编译器返回连续缓冲区，切片只在持有 blob 期间借用。
    unsafe { slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()) }
}

fn compile(
    theme: &Theme,
    material: Option<&str>,
    composite: Option<&str>,
    post: Option<(usize, &str)>,
) -> Result<Arc<[u8]>> {
    // 直接编译作者源码，不解析 HLSL。独立行号让 FXC 的错误指回对应的 Lua 字符串。
    let mut source = String::from("#define ISLAND_THEME 1\n");
    shape::append_hlsl(&mut source, theme);
    if material.is_some() {
        source.push_str("#define ISLAND_MATERIAL 1\n");
    }
    if !theme.uniforms.is_empty() {
        writeln!(
            source,
            "cbuffer Parameters : register(b1) {{ float4 theme_uniforms[{}]; }};",
            theme.uniforms.len()
        )
        .expect("写入 String");
    }
    for i in 0..theme.textures.len() {
        writeln!(
            source,
            "Texture2D<float4> theme_texture{i} : register(t{});",
            i + 4
        )
        .expect("写入 String");
    }
    source.push_str(include_str!("../../../sdk/hlsl/island.hlsl"));
    if let Some(body) = material {
        source.push_str("\n#line 1 \"material.hlsl\"\n");
        source.push_str(body);
    }
    if let Some(body) = composite {
        source.push_str("\n#line 1 \"composite.hlsl\"\n");
        source.push_str(body);
    }
    let entry = if let Some((index, body)) = post {
        writeln!(source, "\n#line 1 \"pass{index}.hlsl\"").expect("写入 String");
        source.push_str(body);
        s!("post")
    } else if composite.is_some() {
        s!("composite")
    } else {
        s!("pixel")
    };
    let (mut code, mut diagnostics) = (None, None);
    // SAFETY: 插件线程同步编译，源码和两个输出槽在调用期间有效，编译器不持有借用。
    let result = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            s!("island.hlsl"),
            None,
            None,
            entry,
            s!("ps_5_0"),
            0,
            0,
            &mut code,
            Some(&mut diagnostics),
        )
    };
    result.map_err(|error| match diagnostics {
        Some(log) => Error::runtime(String::from_utf8_lossy(bytes(&log)).trim_end_matches('\0')),
        None => Error::runtime(error.to_string()),
    })?;
    let code = code.ok_or_else(|| Error::runtime("HLSL 编译器未返回字节码"))?;
    Ok(Arc::from(bytes(&code)))
}

fn color(t: &Table, name: &str) -> Result<Option<Color>> {
    t.raw_get::<Option<mlua::LuaString>>(name)?
        .map(|s| ui::color(&s.to_str()?))
        .transpose()
}

fn number(t: &Table, name: &str, min: f32) -> Result<Option<f32>> {
    let Some(raw) = t.raw_get::<Option<Value>>(name)? else {
        return Ok(None);
    };
    let n = ui::finite_number(raw)? as f32;
    if !n.is_finite() || n < min {
        return Err(Error::runtime(format!(
            "{name} 必须是至少为 {min} 的有限数"
        )));
    }
    Ok(Some(n))
}

mod controls;

mod motion;

fn spring(t: &Table, name: &str) -> Result<Option<SpringPreset>> {
    let Some(spec) = t.raw_get::<Option<Table>>(name)? else {
        return Ok(None);
    };
    let field = |key| {
        number(&spec, key, f32::MIN_POSITIVE)?
            .map(f64::from)
            .ok_or_else(|| Error::runtime(format!("{name} 缺少 {key}")))
    };
    Ok(Some(SpringPreset {
        response: field("response")?,
        damping_fraction: field("damping")?,
    }))
}

fn uniforms(rows: Table) -> Result<Arc<[[f32; 4]]>> {
    // D3D11 单个常量缓冲最多容纳 4096 个 float4，按行上传，不对参数做颜色钳制。
    if rows.raw_len() > 4096 {
        return Err(Error::runtime("uniforms 超出 D3D11 常量缓冲容量"));
    }
    let values = ui::read_array(rows, |row: Table| {
        // 就地校验四个下标，避免大参数表每行再申请一块 Vec。
        let mut values = [0.; 4];
        let mut count = 0;
        row.for_each(|key: Value, raw: Value| {
            let Value::Integer(index @ 1..=4) = key else {
                return Err(Error::runtime("uniforms 的每一行需要 4 个数"));
            };
            let n = ui::finite_number(raw)? as f32;
            if !n.is_finite() {
                return Err(Error::runtime("uniforms 需要有限的 float"));
            }
            values[index as usize - 1] = n;
            count += 1;
            Ok(())
        })?;
        (count == 4)
            .then_some(values)
            .ok_or_else(|| Error::runtime("uniforms 的每一行需要 4 个数"))
    })?;
    Ok(values.into())
}

#[cfg(test)]
fn parse(t: Table) -> Result<Theme> {
    parse_at(t, Path::new("."))
}

fn parse_at(t: Table, source_dir: &Path) -> Result<Theme> {
    let material: Option<String> = t.raw_get("material")?;
    let composite: Option<String> = t.raw_get("composite")?;
    let passes = t
        .raw_get::<Option<Table>>("passes")?
        .map(|rows| ui::read_array::<String, _>(rows, Ok))
        .transpose()?
        .unwrap_or_default();
    let mut theme = Theme {
        uniforms: t
            .raw_get::<Option<Table>>("uniforms")?
            .map(uniforms)
            .transpose()?
            .unwrap_or_default(),
        textures: t
            .raw_get::<Option<Table>>("textures")?
            .map(|rows| ui::image::theme_textures(source_dir, rows))
            .transpose()?
            .unwrap_or_default()
            .into(),
        history: ui::flag(&t, "history")?.unwrap_or(false),
        backdrop: ui::flag(&t, "backdrop")?.unwrap_or(false),
        overlays: ui::flag(&t, "overlays")?.unwrap_or(false),
        editor_composite: ui::flag(&t, "editor_composite")?.unwrap_or(false),
        animated: ui::flag(&t, "animated")?.unwrap_or(false),
        pointer: ui::flag(&t, "pointer")?.unwrap_or(false),
        ignore_reduced_motion: ui::flag(&t, "ignore_reduced_motion")?.unwrap_or(false),
        font: ui::directwrite_font_name(&t)?,
        font_scale: number(&t, "font_scale", f32::MIN_POSITIVE)?,
        font_weight: typography::weight(&t)?,
        typography: typography::parse(&t)?.into(),
        button_height: number(&t, "button_height", 0.)?,
        button_radius: number(&t, "button_radius", 0.)?,
        controls: controls::parse(&t)?.into(),
        control_scale: number(&t, "control_scale", f32::MIN_POSITIVE)?,
        divider: color(&t, "divider")?,
        divider_width: number(&t, "divider_width", 0.)?,
        layout: layout::parse(&t)?,
        radius: number(&t, "radius", 0.)?,
        expanded_radius: number(&t, "expanded_radius", 0.)?,
        // 液桥净距按凸轮廓求交，L-n 从菱形（n = 1）起为凸集。
        exponent: number(&t, "exponent", 1.)?,
        expanded_exponent: number(&t, "expanded_exponent", 1.)?,
        shape: shape::parse(&t, "shape")?,
        expanded_shape: shape::parse(&t, "expanded_shape")?,
        hover_scale: number(&t, "hover_scale", f32::MIN_POSITIVE)?,
        press_scale: number(&t, "press_scale", f32::MIN_POSITIVE)?,
        motion_scale: number(&t, "motion_scale", f32::MIN_POSITIVE)?,
        springs: motion::springs(&t)?,
        transitions: motion::transitions(&t)?,
        micro: spring(&t, "micro")?,
        press: spring(&t, "press")?,
        ..Theme::default()
    };
    typography::validate(&theme)?;
    if let Some(map) = t.raw_get::<Option<Table>>("colors")? {
        for pair in map.pairs::<String, String>() {
            let (from, to) = pair?;
            Arc::make_mut(&mut theme.colors).insert(ui::color(&from)?, ui::color(&to)?);
        }
    }
    palette::parse(&t, &mut theme)?;
    if material.is_some() || composite.is_some() || !passes.is_empty() || theme.has_custom_shape() {
        theme.shader = Some(compile(
            &theme,
            material.as_deref(),
            composite.as_deref(),
            None,
        )?);
        theme.passes = passes
            .iter()
            .enumerate()
            .map(|(i, body)| {
                compile(
                    &theme,
                    material.as_deref(),
                    composite.as_deref(),
                    Some((i + 1, body)),
                )
            })
            .collect::<Result<_>>()?;
    } else if theme.animated
        || theme.pointer
        || theme.backdrop
        || theme.history
        || theme.overlays
        || theme.editor_composite
        || !theme.uniforms.is_empty()
        || !theme.textures.is_empty()
    {
        return Err(Error::runtime(
            "着色器输入需要 material、composite 或 passes",
        ));
    }
    Ok(theme)
}

#[test]
fn editor_composite_requires_shader_and_is_independent_of_overlays() -> Result<()> {
    let lua = Lua::new();
    let spec = lua.create_table()?;
    assert!(!parse(spec.clone())?.editor_composite);
    spec.set("editor_composite", true)?;
    assert!(parse(spec.clone()).is_err());
    spec.set(
        "composite",
        "float4 composite(float4 p : SV_Position) : SV_Target { return pixel(p); }",
    )?;
    let theme = parse(spec.clone())?;
    assert!(theme.editor_composite && !theme.overlays);
    spec.set("editor_composite", 1)?;
    assert!(parse(spec).is_err());
    Ok(())
}

pub(crate) fn install(lua: &Lua, island: &Table, sender: &Sender, source_dir: &Path) -> Result<()> {
    let api = lua.create_table()?;
    let apply = sender.clone();
    let source_dir = source_dir.to_owned();
    api.set(
        "apply",
        lua.create_function(move |_, t: Table| {
            Ok(apply.theme(Some(Arc::new(parse_at(t, &source_dir)?))))
        })?,
    )?;
    let update = sender.clone();
    api.set(
        "update",
        lua.create_function(move |_, rows: Table| Ok(update.theme_uniforms(uniforms(rows)?)))?,
    )?;
    let reset = sender.clone();
    api.set(
        "reset",
        lua.create_function(move |_, ()| Ok(reset.theme(None)))?,
    )?;
    island.set("theme", api)
}
