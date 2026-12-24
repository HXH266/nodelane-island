use super::{flag, list};
use crate::prefs::rgb;
use island_core::prefs::{NumberBounds, PrefsInput, PrefsTag, SelectOption, SelectValue};
use mlua::{Error, Result, Table, Value};

pub(super) fn finite(v: Value) -> Result<f64> {
    match v {
        Value::Integer(i) => Ok(i as f64),
        Value::Number(n) if n.is_finite() => Ok(n),
        _ => Err(Error::runtime("expected a finite number")),
    }
}

pub(super) fn number(t: &Table, k: &str) -> Result<f64> {
    finite(t.raw_get(k)?)
}

pub(super) fn bounds(t: &Table, low: f64, high: f64) -> Result<NumberBounds> {
    let optional = |key| t.raw_get::<Option<Value>>(key)?.map(finite).transpose();
    let bounds = NumberBounds {
        min: optional("min")?,
        max: optional("max")?,
        step: optional("step")?,
        unit: t.raw_get("unit")?,
    };
    if bounds.min.is_some_and(|n| n > low)
        || bounds.max.is_some_and(|n| n < high)
        || bounds.step.is_some_and(|n| n <= 0.)
    {
        return Err(Error::runtime("invalid preference input bounds or step"));
    }
    Ok(bounds)
}

fn choice(v: Value) -> Result<SelectValue> {
    match v {
        Value::String(s) => Ok(SelectValue::String(s.to_str()?.to_owned())),
        Value::Integer(i) => Ok(SelectValue::Integer(i)),
        _ => Err(Error::runtime("select value must be a string or integer")),
    }
}

fn select(kind: &str, t: &Table) -> Result<PrefsInput> {
    let options = super::read_array(t.raw_get("options")?, |option: Table| {
        Ok(SelectOption {
            value: choice(option.raw_get("value")?)?,
            label: option.raw_get("label")?,
        })
    })?;
    if kind == "select" {
        let value = choice(t.raw_get("value")?)?;
        if !options.iter().any(|o| o.value == value) {
            return Err(Error::runtime("select value is missing from options"));
        }
        return Ok(PrefsInput::Select { value, options });
    }

    let searchable = flag(t, "searchable")?.unwrap_or(true);
    // 允许重名标签和混合类型；仅用原始值定位选项，字符串 "1" 和整数 1 不等价。
    let mut available: std::collections::BTreeSet<_> = options.iter().map(|o| &o.value).collect();
    if available.len() != options.len() {
        return Err(Error::runtime("duplicate select option value"));
    }
    if kind == "multiselect" {
        let value = super::read_array(t.raw_get("value")?, choice)?;
        if value.iter().any(|v| !available.remove(v)) {
            return Err(Error::runtime("duplicate or unknown multiselect value"));
        }
        Ok(PrefsInput::MultiSelect {
            value,
            options: options.into(),
            searchable,
        })
    } else {
        let value = t
            .raw_get::<Option<Value>>("value")?
            .map(choice)
            .transpose()?;
        if value.as_ref().is_some_and(|v| !available.contains(v)) {
            return Err(Error::runtime(
                "search_select value is missing from options",
            ));
        }
        Ok(PrefsInput::SearchSelect {
            value,
            options: options.into(),
            searchable,
        })
    }
}

fn valid_time(value: &str) -> bool {
    // 空串表示尚未选择；只接受固定两位 ASCII 数字，避免把带符号的数当成时间。
    let part =
        |s: &str, max: &str| s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit()) && s <= max;
    value.is_empty()
        || value
            .split_once(':')
            .is_some_and(|(h, m)| part(h, "23") && part(m, "59"))
}

pub(super) fn parse(kind: &str, t: &Table) -> Result<PrefsInput> {
    Ok(match kind {
        "toggle" => PrefsInput::Toggle(
            flag(t, "value")?.ok_or_else(|| Error::runtime("missing toggle value"))?,
        ),
        "slider" | "number" => {
            let value = number(t, "value")?;
            let bounds = bounds(t, value, value)?;
            if kind == "slider" {
                PrefsInput::Slider { value, bounds }
            } else {
                PrefsInput::Number { value, bounds }
            }
        }
        "select" | "search_select" | "multiselect" => select(kind, t)?,
        "text" => PrefsInput::Text {
            value: t.raw_get("value")?,
            placeholder: t.raw_get("placeholder")?,
            validation_error: t.raw_get("validation_error")?,
        },
        "textarea" | "time_picker" | "file_picker" => {
            // mlua 的 String 转换也接受数字，路径和用户原文不能隐式改写。
            let string = |v| match v {
                Value::String(s) => Ok(s.to_str()?.to_owned()),
                _ => Err(Error::runtime(format!("p.{kind} expects a string"))),
            };
            let value = string(t.raw_get("value")?)?;
            let placeholder = t
                .raw_get::<Option<Value>>("placeholder")?
                .map(string)
                .transpose()?;
            match kind {
                "textarea" => PrefsInput::Textarea { value, placeholder },
                "file_picker" => PrefsInput::FilePicker {
                    value,
                    placeholder,
                    directory: flag(t, "directory")?.unwrap_or(false),
                },
                _ if valid_time(&value) => PrefsInput::TimePicker { value, placeholder },
                _ => {
                    return Err(Error::runtime(
                        "p.time_picker requires HH:MM or an empty string",
                    ));
                }
            }
        }
        "tags" => PrefsInput::Tags(super::read_array(t.raw_get("value")?, |v| match v {
            Value::String(s) => Ok(PrefsTag::String(s.to_str()?.to_owned())),
            Value::Integer(i) => Ok(PrefsTag::Integer(i)),
            Value::Number(n) if n.is_finite() => Ok(PrefsTag::Float(n)),
            _ => Err(Error::runtime("tags require strings or finite numbers")),
        })?),
        "color" => PrefsInput::Color {
            value: rgb(&t.raw_get::<String>("value")?)?,
            presets: list(t, "presets", |s: String| rgb(&s))?,
        },
        _ => unreachable!("island.prefs only installs known constructors"),
    })
}

#[cfg(test)]
mod tests {
    use super::{PrefsInput, parse};
    use mlua::Lua;

    #[test]
    fn searchable_choices_distinguish_typed_values_and_reject_invalid_arrays() -> mlua::Result<()> {
        let lua = Lua::new();
        let t = lua
            .load(r#"{ options = {{value=1,label="同名"}, {value="1",label="同名"}} }"#)
            .eval::<mlua::Table>()?;
        assert!(matches!(
            parse("search_select", &t)?,
            PrefsInput::SearchSelect {
                value: None,
                searchable: true,
                ..
            }
        ));
        assert!(parse("select", &t).is_err());
        assert!(parse("multiselect", &t).is_err());
        t.raw_set("searchable", false)?;
        for values in ["{}", r#"{"1", 1}"#] {
            t.raw_set("value", lua.load(values).eval::<mlua::Table>()?)?;
            assert!(matches!(
                parse("multiselect", &t)?,
                PrefsInput::MultiSelect {
                    searchable: false,
                    ..
                }
            ));
        }
        for values in ["{1, 1}", "{2}", "{1.5}", "{false}", "{[2]=1}"] {
            t.raw_set("value", lua.load(values).eval::<mlua::Table>()?)?;
            assert!(parse("multiselect", &t).is_err(), "{values}");
        }
        t.raw_set("value", 2)?;
        assert!(parse("search_select", &t).is_err());
        t.raw_set("value", 1)?;
        t.raw_set("searchable", 0)?;
        assert!(parse("search_select", &t).is_err());
        t.raw_set("searchable", true)?;
        let options: mlua::Table = t.raw_get("options")?;
        options.raw_set(2, options.raw_get::<mlua::Table>(1)?)?;
        assert!(parse("search_select", &t).is_err());
        Ok(())
    }

    #[test]
    fn string_inputs_preserve_text_and_validate_clock_boundaries() -> mlua::Result<()> {
        let lua = Lua::new();
        let t = lua.create_table()?;
        for kind in ["textarea", "time_picker", "file_picker"] {
            t.raw_remove("value")?;
            assert!(parse(kind, &t).is_err());
            t.raw_set("value", 123)?;
            assert!(parse(kind, &t).is_err());
            t.raw_set("value", "")?;
            t.raw_set("placeholder", 0)?;
            assert!(parse(kind, &t).is_err());
            t.raw_set("placeholder", "提示")?;
            assert!(parse(kind, &t).is_ok());
        }
        t.raw_set("value", " 第一行\n第二行\n")?;
        assert_eq!(
            parse("textarea", &t)?,
            PrefsInput::Textarea {
                value: " 第一行\n第二行\n".into(),
                placeholder: Some("提示".into()),
            }
        );
        t.raw_set("value", r"C:\用户\a b.txt")?;
        assert!(
            matches!(parse("file_picker", &t)?, PrefsInput::FilePicker { value, directory: false, .. }
                if value == r"C:\用户\a b.txt")
        );
        t.raw_set("directory", true)?;
        assert!(
            matches!(parse("file_picker", &t)?, PrefsInput::FilePicker { value, directory: true, .. }
                if value == r"C:\用户\a b.txt")
        );
        t.raw_set("directory", "yes")?;
        assert!(parse("file_picker", &t).is_err());
        for value in ["00:00", "09:05", "23:59"] {
            t.raw_set("value", value)?;
            assert!(
                matches!(parse("time_picker", &t)?, PrefsInput::TimePicker { value: time, .. } if time == value)
            );
        }
        for value in [
            "24:00", "23:60", "1:02", "12:3", "+1:02", "０:00", "00:00:00",
        ] {
            t.raw_set("value", value)?;
            assert!(parse("time_picker", &t).is_err(), "{value}");
        }
        Ok(())
    }
}
