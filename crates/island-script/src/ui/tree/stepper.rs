use super::{Action, Callback, Element, Kind, Options, Snapshot, Target};
use island_core::{
    layout::{Identity, Slot, ViewPath},
    view::{
        Align, Button, ButtonHold, Color, ContentTransition, Key, TextStyle, View, ViewKind, Width,
    },
};
use mlua::{AnyUserData, Error, Function, Lua, Result, Table, Value};
use std::num::NonZeroU16;

// 隔离同 Key、同子路径的普通按钮，防止迟到点击互投。
// shortcut: VM 句柄只使用低 53 位，扩宽到最高位时须独立存放动作类型。
const TAG: u64 = 1 << 63;
pub(super) const GAP: f32 = 10.;

pub(super) struct Stepper {
    label: String,
    color: Option<Color>,
    lower: Option<f64>,
    higher: Option<f64>,
    generation: u64,
}

pub(in crate::ui) fn stepper(
    lua: &Lua,
    (value, change, opts): (Value, Function, Table),
    generation: u64,
) -> Result<AnyUserData> {
    if !matches!(opts.get("key")?, Value::String(s) if !s.to_str()?.trim().is_empty()) {
        return Err(Error::runtime("stepper requires a non-empty key"));
    }
    // 读数不是 DIP，保留 Lua number 的精度，也不接受可强转成数字的字符串。
    let number = |v| match v {
        Value::Integer(n) => Ok(n as f64),
        Value::Number(n) if n.is_finite() => Ok(n),
        _ => Err(Error::runtime("stepper requires finite numbers")),
    };
    let value = number(value)?;
    let min = number(opts.get("min")?)?;
    let max = number(opts.get("max")?)?;
    let step = number(opts.get("step")?)?;
    if min >= max || step <= 0. || !(min..=max).contains(&value) {
        return Err(Error::runtime("invalid stepper range or step"));
    }

    // 等于最粗浮点间隔时，错位的半格可能同时舍入到同一个偶数格。
    let magnitude = min.abs().max(max.abs());
    let gap = magnitude - magnitude.next_down();
    if step < gap || (step == gap && min % gap != 0.) {
        return Err(Error::runtime("stepper step below numeric precision"));
    }
    // 浮点间隔大于步进容差时，短十进制可能放大量程（如 1e14 + 0.125 显示为 .13）。
    let tolerance = step * 1e-7;
    let coarse = gap > tolerance;
    let range = max - min;
    // 用声明的最短十进制按共同小数位计数，避免 0.3 - 0.1 舍入，也不让大基数吞掉末步。
    let [start, stop, stride] = [min, max, step].map(|n| {
        if n.fract() == 0. {
            format!("{n:.0}")
        } else {
            n.to_string()
        }
    });
    let places = |s: &str| s.split_once('.').map_or(0, |(_, f)| f.len());
    // Lua 直接传 max - min 时，须能加回真实上限，才可忽略减法带来的尾数。
    let single = step == range && min + step == max;
    let digits = places(&start).max(places(&stop)).max(if single && !coarse {
        0
    } else {
        places(&stride)
    });
    let precision = || Error::runtime("stepper range exceeds numeric precision");
    let units = |s: &str| {
        let (whole, fraction) = s.split_once('.').unwrap_or((s, ""));
        format!("{whole}{fraction:0<digits$}")
            .parse::<i128>()
            .map_err(|_| precision())
    };
    // 大基数按共同精度直接格式化原始端点，避免给已舍入的尾数补零而凭空多出一格。
    let (base, limit) = if coarse {
        (
            units(&format!("{min:.digits$}"))?,
            units(&format!("{max:.digits$}"))?,
        )
    } else {
        (units(&start)?, units(&stop)?)
    };
    let span = limit.checked_sub(base).ok_or_else(precision)?;
    let stride = if single { span } else { units(&stride)? };
    if stride > span || (coarse && step > range) {
        return Err(Error::runtime("stepper step exceeds range"));
    }
    // 上限独立成格；只有最后一步可以短于步长，反向仍回到上一整格。
    let end = (span - 1) / stride + 1;
    let label = |i: i128| {
        let n = if i == end { limit } else { base + i * stride };
        let width = digits + 1 + usize::from(n < 0);
        let mut text = format!("{n:0width$}");
        if digits > 0 {
            text.insert(text.len() - digits, '.');
        }
        text
    };
    let at = |i| label(i).parse::<f64>().expect("十进制刻度");
    // 末步不受整步精度检查保护，入口就要排除与上限重合的末格。
    if at(end - 1) >= max {
        return Err(precision());
    }
    let index = if value == max {
        end
    } else if value == min {
        0
    } else {
        // 大基数的回传值再按小数位舍入可能恰好落在中点，按实际可回传的数值选格。
        let offset = units(&format!("{value:.digits$}"))?
            .checked_sub(base)
            .ok_or_else(precision)?;
        let i = (offset / stride).clamp(0, end - 1);
        if (value - at(i)).abs() > (at(i + 1) - value).abs() {
            i + 1
        } else {
            i
        }
    };
    // 只给读数自身的 Lua 算术留舍入余量，不按整个量程放大容差。
    let current = at(index);
    if (current - value).abs() > (value.abs() * f64::EPSILON * 4.).min(tolerance) {
        return Err(Error::runtime("stepper value off step"));
    }
    let lower = (index > 0).then(|| at(index - 1));
    let higher = (index < end).then(|| at(index + 1));
    if lower.is_some_and(|n| n >= value) || higher.is_some_and(|n| n <= value) {
        return Err(precision());
    }
    let opts = Options(Some(opts));
    let element = lua.create_any_userdata(Element {
        common: opts.common(Target::View)?,
        placed: true,
        kind: Kind::Stepper(Stepper {
            label: label(index),
            color: opts.color("color")?,
            lower,
            higher,
            generation: generation | TAG,
        }),
    })?;
    element.set_nth_user_value(2, change)?;
    Ok(element)
}

impl Snapshot {
    pub(super) fn stepper(
        &mut self,
        s: &Stepper,
        key: Option<&Key>,
        slot: Slot,
        element: &AnyUserData,
    ) -> Result<ViewKind> {
        let label = View::text_with(
            &s.label,
            if key.is_some() {
                TextStyle::Kpi
            } else {
                TextStyle::Metric
            },
            s.color,
            Some(ContentTransition::Numeric),
        );
        let mut center = View::zstack(Align::Center, vec![label]);
        let Some(key) = key else {
            // 只读时仍保留读数的相对子路径 [1, 0]，让同 Key 的读数跨呈现迁移。
            return Ok(View::hstack(0., vec![View::spacer(0.).frame(Some(0.), None), center]).kind);
        };
        center.common.frame.width = Width::Fill;
        let change: Function = element.nth_user_value(2)?;
        let mut side = |index, glyph, target: Option<f64>| -> Result<View> {
            let icon = View::symbol_with(
                glyph,
                None,
                target.is_none().then_some(Color::ICON_DISABLED),
            );
            let mut cell = if let Some(target) = target {
                // 连发与短按都按最新快照取相邻刻度；到边界后该方向不再有动作。
                let hold = ButtonHold {
                    long_press: false,
                    repeat_ms: NonZeroU16::new(100),
                };
                self.path.push(index);
                let callback = Callback {
                    identity: Some(Identity::Child(key.clone(), [index].into())),
                    path: ViewPath {
                        slot,
                        children: self.path.as_slice().into(),
                        generation: s.generation,
                    },
                    action: Action::Button,
                    function: change.bind(target)?,
                };
                self.path.pop();
                self.actions.callbacks.push(Callback {
                    action: Action::Hold(hold),
                    ..callback.clone()
                });
                self.actions.callbacks.push(callback);
                View::new(ViewKind::Button {
                    child: Box::new(icon),
                    options: Button {
                        hold: Some(hold),
                        accessible_name: Some(if index == 0 { "减少" } else { "增加" }.into()),
                        ..Default::default()
                    },
                    generation: s.generation,
                })
            } else {
                // 保留列宽，边界侧不产生按钮、键盘焦点或回调。
                View::zstack(Align::Center, vec![icon])
            };
            cell.common.frame.width = Width::Fill;
            cell.common.frame.height = Some(38.);
            Ok(cell)
        };
        let minus = side(0, "\u{E738}", s.lower)?;
        let plus = side(2, "\u{E710}", s.higher)?;
        Ok(View::hstack(GAP, vec![minus, center, plus]).kind)
    }
}
