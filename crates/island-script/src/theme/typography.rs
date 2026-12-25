use super::{Theme, number, ui};
use island_core::{
    theme::Typography,
    view::{ScrollStyle, TextStyle},
};
use mlua::{Error, Result, Table, Value};
use std::collections::HashMap;

const ROLES: [(&str, TextStyle); 6] = [
    ("label", TextStyle::Label),
    ("metric", TextStyle::Metric),
    ("title", TextStyle::Title),
    ("subtitle", TextStyle::Subtitle),
    ("kpi", TextStyle::Kpi),
    ("caption", TextStyle::Caption),
];

pub(super) fn weight(t: &Table) -> Result<Option<u16>> {
    match t.raw_get("font_weight")? {
        Value::Nil => Ok(None),
        Value::Integer(n @ 1..=1000) => Ok(Some(n as u16)),
        _ => Err(Error::runtime("font_weight 必须是 1..1000 的整数")),
    }
}

pub(super) fn parse(t: &Table) -> Result<HashMap<TextStyle, Typography>> {
    let mut roles = HashMap::new();
    let Some(table) = t.raw_get::<Option<Table>>("typography")? else {
        return Ok(roles);
    };
    for pair in table.pairs::<String, Table>() {
        let (name, spec) = pair?;
        let Some((_, role)) = ROLES.into_iter().find(|(key, _)| *key == name.as_str()) else {
            return Err(Error::runtime(format!("未知字号角色 typography.{name}")));
        };
        let style = Typography {
            font: ui::directwrite_font_name(&spec)?,
            font_size: number(&spec, "font_size", f32::MIN_POSITIVE)?,
            font_scale: number(&spec, "font_scale", f32::MIN_POSITIVE)?,
            font_weight: weight(&spec)?,
            line_height: number(&spec, "line_height", f32::MIN_POSITIVE)?,
            tracking: number(&spec, "tracking", f32::MIN)?,
        };
        if style.font_size.is_some() && style.font_scale.is_some() {
            return Err(Error::runtime(format!(
                "typography.{name} 的 font_size 与 font_scale 不能同时指定"
            )));
        }
        roles.insert(role, style);
    }
    Ok(roles)
}

pub(super) fn validate(theme: &Theme) -> Result<()> {
    // 单项有限仍可能在叠乘后溢出或归零。编辑框允许的两端字号覆盖全部内置角色。
    for (name, role) in ROLES {
        for size in [8., 48.] {
            let mut style = ScrollStyle {
                size,
                ..role.into()
            };
            style.apply_theme(theme);
            let m = style.metrics();
            if m.size <= 0.
                || m.line_height <= 0.
                || !(m.size * (4. + m.tracking.abs())).is_finite()
                || !(m.line_height * f32::from(u8::MAX)).is_finite()
            {
                return Err(Error::runtime(format!(
                    "主题缩放后的 {name} 字号、字距或行高越界"
                )));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlua::Lua;

    #[test]
    fn roles_inherit_and_scale_once() -> Result<()> {
        let lua = Lua::new();
        let theme = super::super::parse(
            lua.load(
                r#"return {
                    font="Segoe UI", font_scale=1.25, font_weight=500,
                    typography={
                        title={font="Consolas", font_size=20, line_height=26, font_weight=650},
                        metric={font_scale=1.5, tracking=-0.03},
                    }
                }"#,
            )
            .eval()?,
        )?;
        let title = TextStyle::Title.themed(Some(&theme));
        assert_eq!(
            (title.size, title.line_height, title.weight),
            (25., 32.5, 650)
        );
        let metric = TextStyle::Metric.themed(Some(&theme));
        assert_eq!((metric.size, metric.line_height), (24.375, 30.));
        assert_eq!(
            (metric.tracking, metric.weight, metric.tabular),
            (-0.03, 500, true)
        );
        assert_eq!(TextStyle::Label.themed(Some(&theme)).line_height, 20.);
        let mut editor = ScrollStyle {
            size: 16.,
            ..TextStyle::Metric.into()
        };
        editor.apply_theme(&theme);
        assert_eq!(editor.font.as_deref(), Some("Segoe UI"));
        assert_eq!(editor.size, 30.);
        Ok(())
    }

    #[test]
    fn directwrite_keeps_long_global_and_role_families() -> Result<()> {
        let lua = Lua::new();
        let family = format!("{}😀", "A".repeat(30));
        let spec = lua
            .load("local f = ...; return {font=f, typography={title={font=f}}}")
            .call(family.as_str())?;
        let theme = super::super::parse(spec)?;
        assert_eq!(theme.font.as_deref(), Some(family.as_str()));
        assert_eq!(
            theme.typography[&TextStyle::Title].font.as_deref(),
            Some(family.as_str())
        );
        Ok(())
    }

    #[test]
    fn invalid_typography_rejects_the_snapshot() -> Result<()> {
        let lua = Lua::new();
        for fields in [
            "font_weight=500.5",
            "font='A'..string.char(0)..'B'",
            "typography={body={}}",
            "typography={title={font=''}}",
            "typography={caption={font='A\\nB'}}",
            "typography={label={font_size=12,font_scale=1}}",
            "typography={caption={font_weight=1001}}",
            "typography={kpi={tracking=0/0}}",
            "typography={metric={line_height=0}}",
            "font_scale=1e25,typography={subtitle={font_scale=1e25}}",
        ] {
            let t = lua.load(format!("return {{{fields}}}")).eval()?;
            assert!(super::super::parse(t).is_err(), "{fields}");
        }
        Ok(())
    }
}
