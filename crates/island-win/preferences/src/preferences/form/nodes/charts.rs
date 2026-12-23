use super::*;
use gpui_component::{
    chart::{BarChart, LineChart},
    plot::label::{TEXT_SIZE, truncate_text_to_width},
};
use island_core::prefs::{PrefsChart, PrefsChartKind as Kind};
use std::fmt::Write as _;

// GPUI 的柱图按横轴键去重。序号参与身份，原文或省略后的文字可以重名。
#[derive(Clone, PartialEq, Eq, Hash)]
struct Tick(usize, SharedString);

impl From<Tick> for SharedString {
    fn from(tick: Tick) -> Self {
        tick.1
    }
}

fn scale(min: f64, max: f64) -> (f64, [f64; 2]) {
    // 柱图内部用 f32 算范围；先等比缩放，保留零点，也避免异号极值相减溢出。
    let peak = min.abs().max(max.abs());
    let divisor = if peak == 0. { 1. } else { peak };
    let (lo, hi) = (min / divisor, max / divisor);
    // 只有折线固定纵轴。单点和常量居中，柱图仍由组件按实际正负值纳入零基线。
    let line = if lo == hi {
        [lo - 1., hi + 1.]
    } else {
        [lo, hi]
    };
    (divisor, line)
}

fn reading(value: f64) -> String {
    // 极小值在窄列里截成「0.000…」会误读为零，改用科学计数法保留量级。
    if value != 0. && !(1e-4..1e10).contains(&value.abs()) {
        format!("{value:e}")
    } else {
        value.to_string()
    }
}

fn description(chart: &PrefsChart) -> String {
    let kind = match chart.kind {
        Kind::Sparkline => "趋势线",
        Kind::Line => "折线图",
        Kind::Bar => "柱状图",
    };
    let mut text = format!("{}，{kind}", chart.label);
    if let Some(unit) = chart.unit.as_deref().filter(|unit| !unit.is_empty()) {
        let _ = write!(text, "，单位：{unit}");
    }
    for (i, value) in chart.values.iter().enumerate() {
        if let Some(label) = chart.labels.as_ref().and_then(|l| l.get(i)) {
            let _ = write!(text, "；{label}：{value}");
        } else {
            let _ = write!(text, "；{value}");
        }
    }
    text
}

impl Form<'_, '_> {
    pub(super) fn chart(&mut self, id: u64, data: &PrefsChart) -> Div {
        let c = self.panel.colors;
        let ink = if self.disabled {
            c.disabled
        } else {
            c.tone(data.tone)
        };
        let header = row().flex_wrap().justify_between().child(
            self.display
                .heading(("chart", id), &data.label)
                .max_w_full(),
        );
        let Some(&last) = data.values.last() else {
            // 空序列没有 GPUI 图表节点，改由空态提供可访问名称。
            return self.surface().child(
                header
                    .id(("prefs-chart", id))
                    .role(Role::Group)
                    .aria_label(format!("{}，暂无数据", data.label))
                    .child(self.display.caption(c, ("no-data", id), "暂无数据")),
            );
        };
        let (min, max) = data
            .values
            .iter()
            .fold((last, last), |(lo, hi), &v| (lo.min(v), hi.max(v)));
        let (divisor, [lo, hi]) = scale(min, max);
        let count = data.values.len();
        let spark = data.kind == Kind::Sparkline;
        let zero_bars = data.kind == Kind::Bar && min == 0. && max == 0.;
        let unit = data.unit.as_deref().unwrap_or_default();
        let last = reading(last);
        let value = if !spark && count > 1 && min == max {
            format!("{count} 项均为 {last}{unit}")
        } else {
            format!("{last}{unit}")
        };
        let mut body = self.surface().child(
            header
                .when(!spark && min != max, |el| {
                    let range = format!("最低 {} · 最高 {}", reading(min), reading(max));
                    el.child(self.display.caption(c, ("range", id), range).max_w_full())
                })
                .child(
                    self.display
                        .heading(("reading", id), value)
                        .text_color(ink)
                        .max_w_full(),
                ),
        );
        // 紧凑图和窄列只列首尾刻度，读屏始终使用未经裁切的完整数据。
        let width = if self.in_card {
            self.width
        } else {
            self.width - (space::CARD_X + stroke::LINE) * 2.
        };
        let width = width - space::XS * 2.;
        let compact = spark || width < chart::TICK_MIN * count;
        let labels = data.labels.as_deref().filter(|_| !compact);
        let alt = self.window.is_a11y_active().then(|| description(data));
        let budget = (width / count as f32 / 2.).as_f32();
        let samples = data.values.iter().enumerate().map(|(i, value)| {
            let text = labels
                .and_then(|l| l.get(i))
                .map_or_else(SharedString::default, |s| {
                    // GPUI 刻度的 shape_line 只接受单行；完整文案留给读屏。
                    let line = s.lines().next().unwrap_or_default();
                    truncate_text_to_width(&line.into(), px(TEXT_SIZE), budget, self.window)
                });
            (Tick(i, text), value / divisor)
        });
        let height = if spark || zero_bars {
            chart::SPARKLINE_HEIGHT
        } else {
            chart::HEIGHT
        };
        let plot = div()
            .w_full()
            .min_w_0()
            .h(height)
            .p(space::XS)
            .overflow_hidden();
        // 快照直接替换；关闭组件的入场和悬停动效，降低动态时也无需额外帧。
        let plot = if data.kind == Kind::Bar {
            plot.child(
                BarChart::new(samples)
                    .id(("prefs-chart", id))
                    .band(|(tick, _)| tick.clone())
                    .value(|(_, value)| *value)
                    .fill(move |_, _, _, _| ink)
                    .max_band_width(chart::BAR_MAX)
                    // 不画文字时保留横轴；它由组件放在数值 0 处而非图底。
                    .band_tick_count(if labels.is_some() { count } else { 0 })
                    .grid(!zero_bars)
                    .appear(false)
                    .interactive(false)
                    .when_some(alt, |el, text| el.accessibility_label(text)),
            )
        } else {
            plot.child(
                LineChart::new(samples)
                    .id(("prefs-chart", id))
                    .x(|(tick, _)| tick.clone())
                    .y(|(_, value)| *value)
                    .y_domain(lo, hi)
                    .y_padding(space::XS.as_f32(), space::XS.as_f32())
                    .linear()
                    .stroke(ink)
                    .when(count == 1 || !compact, |el| el.dot())
                    .x_axis(labels.is_some())
                    .grid(!spark)
                    .appear(false)
                    .interactive(false)
                    .when_some(alt, |el, text| el.accessibility_label(text)),
            )
        };
        body = body.child(plot);
        if compact && let Some(labels) = &data.labels {
            body = body.child(
                row()
                    .justify_between()
                    .children(
                        labels
                            .first()
                            .map(|s| self.display.caption(c, ("first", id), s)),
                    )
                    .when(count > 1, |el| {
                        el.children(
                            labels
                                .last()
                                .map(|s| self.display.caption(c, ("last", id), s)),
                        )
                    }),
            );
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::{Tick, scale};
    use gpui_component::plot::scale::{Scale, ScaleBand, ScaleLinear};

    #[test]
    fn flat_lines_are_centered_and_bars_keep_their_sign_and_zero() {
        for v in [0., -7., f64::MAX, f64::from_bits(1)] {
            let (divisor, domain) = scale(v, v);
            let line = ScaleLinear::new(domain, [100., 0.]);
            assert_eq!(line.tick(&(v / divisor)), Some(50.));
        }
        let (divisor, _) = scale(-f64::MAX, f64::MAX / 2.);
        let bars = [-f64::MAX, 0., f64::MAX / 2.].map(|v| (v / divisor) as f32);
        assert_eq!(bars, [-1., 0., 0.5]);

        let ticks = [Tick(0, "周一".into()), Tick(1, "周一".into())];
        let bands = ScaleBand::new(ticks.clone(), [0., 100.]);
        assert!(bands.tick(&ticks[0]).unwrap() < bands.tick(&ticks[1]).unwrap());
    }
}
