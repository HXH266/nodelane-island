use super::{Theme, color, ui};
use island_core::theme::palette::{Appearance, Pair, Palette, Rule, Scheme, SurfaceId, Usage};
use mlua::{Error, Function, LuaString, Result, Table, Value};
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

fn fields(t: &Table, group: &str, allowed: &[&str]) -> Result<()> {
    t.for_each(|key: LuaString, _: Value| {
        let key = key.to_str()?;
        if !allowed.contains(&key.as_ref()) {
            return Err(Error::runtime(format!("未知字段 {group}.{key}")));
        }
        Ok(())
    })
}

fn pair(t: &Table, name: &str) -> Result<Option<Pair>> {
    let Some(t) = t.raw_get::<Option<Table>>(name)? else {
        return Ok(None);
    };
    fields(&t, name, &["fill", "on_fill"])?;
    let (Some(fill), Some(on_fill)) = (color(&t, "fill")?, color(&t, "on_fill")?) else {
        return Err(Error::runtime(format!("{name} 需同时提供 fill 和 on_fill")));
    };
    Ok(Some(Pair { fill, on_fill }))
}

fn scheme(palette: &Table, mode: &str, required: bool) -> Result<Option<Scheme>> {
    let Some(t) = palette.raw_get::<Option<Table>>(mode)? else {
        if required {
            return Err(Error::runtime(format!("缺少 palette.{mode}")));
        }
        return Ok(None);
    };
    fields(
        &t,
        mode,
        &[
            "surface",
            "neutral",
            "accent",
            "positive",
            "warning",
            "destructive",
            "text",
            "icon",
            "divider",
            "focus",
        ],
    )?;
    let surface = pair(&t, "surface")?
        .ok_or_else(|| Error::runtime(format!("缺少 palette.{mode}.surface")))?;
    // 材质失效时直接画根底色，不能露出桌面。局部底面仍允许透明。
    if surface.fill.a != 255 {
        return Err(Error::runtime(format!(
            "palette.{mode}.surface.fill 必须不透明"
        )));
    }
    let mut scheme = Scheme {
        surface,
        neutral: pair(&t, "neutral")?,
        accent: pair(&t, "accent")?,
        positive: pair(&t, "positive")?,
        warning: pair(&t, "warning")?,
        destructive: pair(&t, "destructive")?,
        icon: color(&t, "icon")?,
        divider: color(&t, "divider")?,
        focus: color(&t, "focus")?,
        ..Default::default()
    };
    if let Some(text) = t.raw_get::<Option<Table>>("text")? {
        fields(&text, "text", &["secondary", "tertiary", "disabled"])?;
        scheme.secondary = color(&text, "secondary")?;
        scheme.tertiary = color(&text, "tertiary")?;
        scheme.disabled = color(&text, "disabled")?;
    }
    Ok(Some(scheme))
}

fn rule(t: &Table) -> Result<Rule> {
    fields(
        t,
        "adapt",
        &["opaque", "min_contrast", "saturation", "brightness"],
    )?;
    // 在 Lua 的原始精度下校验，避免先舍入到 f32 吞掉微小越界值。
    let number = |name: &str, min: f64, max: f64| -> Result<Option<f32>> {
        let Some(raw) = t.raw_get::<Option<Value>>(name)? else {
            return Ok(None);
        };
        let n = ui::finite_number(raw)?;
        if !(min..=max).contains(&n) {
            return Err(Error::runtime(format!("adapt.{name} 超出范围")));
        }
        Ok(Some(n as f32))
    };
    Ok(Rule {
        opaque: ui::flag(t, "opaque")?.unwrap_or(false),
        min_contrast: number("min_contrast", 1., 21.)?,
        saturation: number("saturation", 0., f32::MAX.into())?.unwrap_or(1.),
        brightness: number("brightness", 0., f32::MAX.into())?.unwrap_or(1.),
    })
}

fn rules(scheme: &mut Scheme, mode: &str, adapt: &Function) -> Result<()> {
    // 每个有效模式只在提交时调用 6 × 6 次。上下文相互独立，快照只留数值。
    for (surface, id) in [
        ("surface", SurfaceId::Root),
        ("neutral", SurfaceId::Neutral),
        ("accent", SurfaceId::Accent),
        ("positive", SurfaceId::Positive),
        ("warning", SurfaceId::Warning),
        ("destructive", SurfaceId::Destructive),
    ] {
        for (name, usage) in [
            ("text", Usage::Text),
            ("icon", Usage::Icon),
            ("series", Usage::Series),
            ("fill", Usage::Fill),
            ("stroke", Usage::Stroke),
            ("decoration", Usage::Decoration),
        ] {
            let ctx = BTreeMap::from([("mode", mode), ("usage", name), ("surface", surface)]);
            if let Some(t) = adapt.call::<Option<Table>>(ctx)? {
                scheme.rules[id as usize][usage as usize] = rule(&t)?;
            }
        }
    }
    Ok(())
}

pub(super) fn parse(spec: &Table, theme: &mut Theme) -> Result<()> {
    theme.appearance = match spec.raw_get::<Option<String>>("appearance")?.as_deref() {
        None | Some("system") => Appearance::System,
        Some("light") => Appearance::Light,
        Some("dark") => Appearance::Dark,
        _ => return Err(Error::runtime("appearance 只接受 system、light 或 dark")),
    };
    let adapt = spec.raw_get::<Option<Function>>("adapt")?;
    let Some(t) = spec.raw_get::<Option<Table>>("palette")? else {
        if adapt.is_some() {
            return Err(Error::runtime("adapt 需要 palette"));
        }
        return Ok(());
    };
    fields(&t, "palette", &["light", "dark"])?;
    let light = theme.appearance != Appearance::Dark;
    let dark = theme.appearance != Appearance::Light;
    let mut palette = Palette {
        light: scheme(&t, "light", light)?,
        dark: scheme(&t, "dark", dark)?,
    };
    if let Some(adapt) = adapt {
        if let Some(s) = palette.light.as_mut().filter(|_| light) {
            rules(s, "light", &adapt)?;
        }
        if let Some(s) = palette.dark.as_mut().filter(|_| dark) {
            rules(s, "dark", &adapt)?;
        }
    }
    theme.palette = Some(palette.into());
    Ok(())
}
