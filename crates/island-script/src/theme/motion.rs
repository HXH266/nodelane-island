use crate::ui;
use island_core::{
    SpringPreset,
    theme::{Springs, Transitions},
};
use mlua::{Error, Result, Table, Value};

fn number(raw: Value, name: &str, allow_zero: bool) -> Result<f64> {
    let value = ui::finite_number(raw)?;
    // 帧状态用 f32；正数下溢为零会误关限速或使周期失效。弹簧求解仍保留原始精度。
    let n = value as f32;
    if !(n.is_finite() && n > 0. || allow_zero && value == 0.) {
        let range = if allow_zero { "非负数" } else { "正数" };
        return Err(Error::runtime(format!(
            "{name} 必须是 float 可表示的{range}"
        )));
    }
    Ok(value)
}

pub(super) fn springs(theme: &Table) -> Result<Springs> {
    let mut result = Springs::default();
    let Some(rows) = theme.raw_get::<Option<Table>>("springs")? else {
        return Ok(result);
    };
    for pair in rows.pairs::<String, Table>() {
        let (name, row) = pair?;
        let preset = result
            .named_mut(&name)
            .ok_or_else(|| Error::runtime(format!("未知弹簧 springs.{name}")))?;
        if matches!(name.as_str(), "micro" | "press")
            && !theme.raw_get::<Value>(name.as_str())?.is_nil()
        {
            return Err(Error::runtime(format!("重复设置 {name} 和 springs.{name}")));
        }
        *preset = SpringPreset {
            response: number(row.raw_get("response")?, "response", false)?,
            damping_fraction: number(row.raw_get("damping")?, "damping", false)?,
        };
    }
    Ok(result)
}

pub(super) fn transitions(theme: &Table) -> Result<Transitions> {
    let mut t = Transitions::default();
    let Some(values) = theme.raw_get::<Option<Table>>("transitions")? else {
        return Ok(t);
    };
    for pair in values.pairs::<String, Value>() {
        let (name, raw) = pair?;
        let (field, allow_zero) = match name.as_str() {
            "expand_tail_start" => {
                t.expand_tail_start = ui::normalized(raw)?;
                continue;
            }
            "max_speed_dip" => (&mut t.max_speed_dip, true),
            "max_speed_normalized" => (&mut t.max_speed_normalized, true),
            "expand_tail" => (&mut t.expand_tail, true),
            "collapse_speed" => (&mut t.collapse_speed, false),
            "expanded_delay_ms" => (&mut t.expanded_delay_ms, true),
            "activity_delay_ms" => (&mut t.activity_delay_ms, true),
            "blur_delay_ms" => (&mut t.blur_delay_ms, true),
            "idle_delay_ms" => (&mut t.idle_delay_ms, true),
            "spinner_period_ms" => (&mut t.spinner_period_ms, false),
            "sweep_period_ms" => (&mut t.sweep_period_ms, false),
            "expanded_scale" => (&mut t.expanded_scale, false),
            "activity_scale" => (&mut t.activity_scale, false),
            "activity_exit_scale" => (&mut t.activity_exit_scale, false),
            "fade_scale" => (&mut t.fade_scale, false),
            "blur_scale" => (&mut t.blur_scale, false),
            "activity_blur" => (&mut t.activity_blur, true),
            "activity_exit_blur" => (&mut t.activity_exit_blur, true),
            "blur" => (&mut t.blur, true),
            _ => return Err(Error::runtime(format!("未知过渡参数 transitions.{name}"))),
        };
        *field = number(raw, &name, allow_zero)? as f32;
    }
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlua::Lua;

    #[test]
    fn validates_motion_before_publishing_the_snapshot() {
        let lua = Lua::new();
        let parse = |src: &str| super::super::parse(lua.load(src).eval::<Table>()?);
        let t = parse(
            "return { springs={morph_expand={response=.62,damping=.83}, \
             menu={response=.14,damping=1}}, transitions={expanded_delay_ms=25,blur=0} }",
        )
        .unwrap();
        assert_eq!(t.springs.morph_expand.response, 0.62);
        assert_eq!(t.springs.menu.response, 0.14);
        assert_eq!(t.springs.morph_merge, SpringPreset::MORPH_MERGE);
        assert_eq!(t.transitions.expanded_delay_ms, 25.);
        assert_eq!(t.transitions.blur, 0.);
        assert_eq!(t.transitions.max_speed_dip, 4000.);
        assert_eq!(t.transitions.max_speed_normalized, 15.);
        let t = parse(
            "return { micro={response=.002,damping=5},press={response=20,damping=.01}, \
             springs={reduced_micro={response=.001,damping=.02},content={response=12,damping=6}}, \
             transitions={max_speed_dip=0,max_speed_normalized=70,expanded_delay_ms=25000, \
             expand_tail=2000,collapse_speed=150,spinner_period_ms=.5,sweep_period_ms=90000, \
             expanded_scale=3,fade_scale=.001,blur=12} }",
        )
        .unwrap();
        assert_eq!(t.micro.unwrap().damping_fraction, 5.);
        assert_eq!(t.press.unwrap().response, 20.);
        assert_eq!(t.springs.reduced_micro.damping_fraction, 0.02);
        assert_eq!(t.springs.content.response, 12.);
        assert_eq!(t.transitions.max_speed_dip, 0.);
        assert_eq!(t.transitions.max_speed_normalized, 70.);
        assert_eq!(t.transitions.expanded_delay_ms, 25000.);
        assert_eq!(t.transitions.blur, 12.);
        for entry in [
            "springs={morph_expnd={response=.2,damping=1}}",
            "springs={content={response=.2}}",
            "springs={focus={response=.2,damping=0}}",
            "springs={reduced_micro={response=0,damping=.99}}",
            "springs={content={response=.1,damping=math.huge}}",
            "springs={press={response=.2,damping=1}},press={response=.3,damping=1}",
            "transitions={expanded_delay_ms=-1}",
            "transitions={max_speed_dip=-1}",
            "transitions={max_speed_normalized=math.huge}",
            "transitions={max_speed_normalized=1e-60}",
            "transitions={expand_tail_start=1.000000001}",
            "transitions={expand_tail_start=0/0}",
            "transitions={collapse_speed=0}",
            "transitions={sweep_period_ms=0}",
            "transitions={blur=-1}",
            "transitions={fade_scale=0}",
            "transitions={typo=0}",
        ] {
            assert!(parse(&format!("return {{ {entry} }}")).is_err(), "{entry}");
        }
    }
}
