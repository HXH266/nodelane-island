use island_core::view::{Color, Common, Frame, Insets, Key, Size, Width};
use mlua::{Error, FromLua, Lua, Result, Table, Value};

pub(super) const LIST_KEY_PREFIX: &str = "\0list\0";

// 保留 Lua 数值精度供范围校验，也避免将数字字符串隐式转成数值。
pub(super) fn number(value: Value) -> Result<f64> {
    match value {
        Value::Number(n) => Ok(n),
        Value::Integer(n) => Ok(n as f64),
        _ => Err(Error::runtime("expected a number")),
    }
}

// Lua 的长度运算和顺序迭代都可能漏掉空洞后的元素，先校验整张表。
pub(crate) fn read_array<T: FromLua, R>(
    array: Table,
    mut read: impl FnMut(T) -> Result<R>,
) -> Result<Vec<R>> {
    let len = array.raw_len();
    let mut count = 0;
    array.for_each(|k: Value, _: Value| {
        if !matches!(k, Value::Integer(i) if i > 0 && i as usize <= len) {
            return Err(Error::runtime("expected a dense array"));
        }
        count += 1;
        Ok(())
    })?;
    if count != len {
        return Err(Error::runtime("expected a dense array"));
    }
    (1..=len).map(|i| read(array.raw_get(i)?)).collect()
}

pub(crate) fn flag(t: &Table, key: &str) -> Result<Option<bool>> {
    match t.raw_get::<Value>(key)? {
        Value::Boolean(b) => Ok(Some(b)),
        Value::Nil => Ok(None),
        _ => Err(Error::runtime(format!("{key} must be boolean"))),
    }
}

/// Lua numbers also represent infinities and NaN, which have no corresponding DIP coordinate.
#[derive(Clone, Copy)]
pub(super) struct Finite(pub f32);

impl Finite {
    pub(super) fn parse(value: Value) -> Result<Self> {
        let n = number(value)? as f32;
        if n.is_finite() {
            Ok(Self(n))
        } else {
            Err(Error::runtime("expected a finite number"))
        }
    }
}

impl FromLua for Finite {
    fn from_lua(value: Value, _: &Lua) -> Result<Self> {
        Self::parse(value)
    }
}

/// Named axes take precedence over the corresponding positional coordinate.
pub(super) fn axis(table: &Table, name: &str, index: usize) -> Result<Option<f32>> {
    let value: Option<Finite> = match table.get(name)? {
        value @ Some(_) => value,
        None => table.raw_get(index)?,
    };
    Ok(value.map(|n| n.0))
}

pub(super) struct Options(pub Option<Table>);

impl FromLua for Options {
    fn from_lua(value: Value, lua: &Lua) -> Result<Self> {
        Option::<Table>::from_lua(value, lua).map(Self)
    }
}

impl Options {
    pub(super) fn get<T: FromLua>(&self, key: &str) -> Result<Option<T>> {
        match &self.0 {
            Some(table) => table.get(key),
            None => Ok(None),
        }
    }

    pub(super) fn number(&self, key: &str) -> Result<Option<f32>> {
        Ok(self.get::<Finite>(key)?.map(|n| n.0))
    }

    pub(super) fn color(&self, key: &str) -> Result<Option<Color>> {
        self.get::<String>(key)?.as_deref().map(color).transpose()
    }

    pub(super) fn instant_chart(&self) -> Result<bool> {
        match self.get("transition")? {
            None => Ok(false),
            Some(Value::String(s)) if s == "none" => Ok(true),
            _ => Err(Error::runtime("chart transition must be none")),
        }
    }

    pub(super) fn limits(&self, lower: &str, upper: &str) -> Result<(f32, f32)> {
        let min = self.number(lower)?.unwrap_or(0.);
        let max = self.number(upper)?.unwrap_or(f32::MAX);
        if min < 0. || min > max {
            return Err(Error::runtime(format!(
                "frame requires 0 <= {lower} <= {upper}"
            )));
        }
        Ok((min, max))
    }

    pub(super) fn common(&self) -> Result<Common> {
        let padding = match self.get::<Value>("padding")? {
            None => Insets::default(),
            Some(Value::Table(t)) => {
                let x = axis(&t, "x", 1)?.unwrap_or_default();
                let y = axis(&t, "y", 2)?.unwrap_or_default();
                let p = Options(Some(t));
                Insets {
                    left: p.number("left")?.unwrap_or(x),
                    top: p.number("top")?.unwrap_or(y),
                    right: p.number("right")?.unwrap_or(x),
                    bottom: p.number("bottom")?.unwrap_or(y),
                }
            }
            Some(v) => Insets::all(Finite::parse(v)?.0),
        };
        let frame = Options(self.get("frame")?);
        // 普通 View 抢占列表项 Key 会让该项退回按路径路由，换行后旧点击可能误投。
        let key = self.get::<String>("key")?;
        if key
            .as_deref()
            .is_some_and(|s| s.starts_with(LIST_KEY_PREFIX))
        {
            return Err(Error::runtime("View key prefix reserved for ui.list"));
        }
        let (min_w, max_w) = frame.limits("min_w", "max_w")?;
        let (min_h, max_h) = frame.limits("min_h", "max_h")?;
        Ok(Common {
            key: key.map(|s| Key(s.into())),
            padding,
            layout_priority: self.number("layout_priority")?.unwrap_or(0.),
            shrink: match self.get("shrink")? {
                Some(Value::Boolean(shrink)) => shrink,
                None => true,
                _ => return Err(Error::runtime("shrink must be a boolean")),
            },
            frame: Frame {
                width: match frame.get("w")? {
                    Some(Value::String(s)) if s == "fill" => Width::Fill,
                    Some(Value::String(s)) if s == "fit" => Width::Fit,
                    Some(v) => Width::Fixed(Finite::parse(v)?.0),
                    None => Width::Intrinsic,
                },
                height: frame.number("h")?,
                min: Size::new(min_w, min_h),
                max: Size::new(max_w, max_h),
            },
            opacity: self.number("opacity")?.unwrap_or(1.).clamp(0., 1.),
        })
    }
}

pub(crate) fn color(s: &str) -> Result<Color> {
    let invalid = || Error::runtime("expected a color in #RRGGBB or #RRGGBBAA format");
    let hex = s.strip_prefix('#').ok_or_else(invalid)?;
    if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    let value = u32::from_str_radix(hex, 16).map_err(|_| invalid())?;
    Ok(if hex.len() == 6 {
        Color::rgb(value)
    } else {
        Color::rgba(value)
    })
}
