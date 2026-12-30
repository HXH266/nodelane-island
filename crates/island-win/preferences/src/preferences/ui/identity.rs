use super::*;
use island_core::prefs::PluginIcon;
use std::sync::Arc;

pub fn tile_icon(
    c: Colors,
    id: &str,
    symbol: Option<&PluginIcon>,
    image: Option<&Arc<RenderImage>>,
    size: Pixels,
) -> Div {
    let tile = row()
        .size(size)
        .justify_center()
        .rounded(size * tile::ICON_RADIUS)
        .flex_shrink_0()
        .overflow_hidden();
    if let Some(image) = image {
        return tile.child(
            img(image.clone())
                .size_full()
                .object_fit(ObjectFit::Contain),
        );
    }
    let glyph = match symbol {
        Some(PluginIcon::Symbol(s)) => s.glyph(),
        _ => '\u{eca5}',
    };
    let (ink, background) = c.tile_colors(id);
    tile.bg(background).text_color(ink).child(
        icon(glyph.to_string())
            .text_size(size * tile::GLYPH_SIZE)
            .line_height(size * tile::GLYPH_LINE),
    )
}

pub fn byte_size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KiB", bytes as f64 / 1024.),
        _ => format!("{:.1} MiB", bytes as f64 / 1_048_576.),
    }
}

pub fn plugin_updated(published: Option<&str>) -> Option<String> {
    let timestamp = published?.parse::<jiff::Timestamp>().ok()?;
    updated_at(timestamp, &jiff::Zoned::now())
}

fn updated_at(timestamp: jiff::Timestamp, now: &jiff::Zoned) -> Option<String> {
    // 相对时间按实际经过的时长计算；满一周按本地时区显示日期，不为文案单独唤醒窗口。
    if timestamp > now.timestamp() {
        return None;
    }
    let seconds = now.timestamp().duration_since(timestamp).as_secs();
    Some(match seconds {
        ..60 => "刚刚更新".into(),
        60..3600 => format!("{} 分钟前更新", seconds / 60),
        3600..86400 => format!("{} 小时前更新", seconds / 3600),
        86400..604800 => format!("{} 天前更新", seconds / 86400),
        _ => {
            let date = timestamp.to_zoned(now.time_zone().clone()).date();
            format!("{}年{}月{}日更新", date.year(), date.month(), date.day())
        }
    })
}

pub fn author(c: Colors, name: &str) -> Div {
    row()
        .gap(space::XS)
        .font_weight(typography::EMPHASIS)
        .child(
            icon("\u{e77b}")
                .text_size(typography::ICON_SMALL)
                .text_color(c.accent),
        )
        .child(div().min_w_0().child(name.to_owned()))
}

pub fn version(c: Colors, installed: Option<&str>, target: &str) -> Div {
    let from = installed.filter(|v| !v.is_empty() && *v != target);
    row()
        .gap(tile::VERSION_GAP)
        .text_color(c.secondary)
        // 长版本号可收缩，卡片末尾的插件大小和单位始终一起显示。
        .when_some(from, |r, v| {
            r.child(div().min_w_0().child(v.to_owned())).child("→")
        })
        .child(
            div()
                .min_w_0()
                .when(from.is_some(), |d| {
                    d.text_color(c.accent).font_weight(typography::EMPHASIS)
                })
                .child(target.to_owned()),
        )
}

pub fn tile_link(
    c: Colors,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> gpui_base::Button {
    // 卡片的打开区域和尾部动作是同级焦点，开关、安装按钮不会同时打开详情。
    focus_target(gpui_base::Button::new(id))
        .accessibility_label(label)
        .w_full()
        .flex_col()
        .flex_grow(1.)
        .items_start()
        .justify_start()
        .rounded(radius::CARD - stroke::LINE)
        .border(stroke::STRONG)
        .border_color(transparent_black())
        .hover(move |d| d.bg(c.hover))
        .active(move |d| d.bg(c.pressed))
        .focus_visible(move |d| d.border_color(c.accent))
        .p(tile::link_inset())
        .gap(space::MD)
        .line_height(typography::BODY_LINE)
}

#[cfg(test)]
mod tests {
    use super::{plugin_updated, updated_at};

    #[test]
    fn update_time_uses_elapsed_hours_and_local_calendar_dates() {
        let now = "2026-12-15T01:00:00+08:00[+08:00]".parse().unwrap();
        for (time, label) in [
            ("2026-12-14T17:00:00.1Z", None),
            ("2026-12-14T17:00:00Z", Some("刚刚更新")),
            ("2026-12-14T16:00:00.123456Z", Some("59 分钟前更新")),
            ("2026-12-14T16:00:00Z", Some("1 小时前更新")),
            ("2026-12-13T17:00:00Z", Some("1 天前更新")),
            ("2026-12-07T17:00:01Z", Some("6 天前更新")),
            ("2026-12-07T17:00:00Z", Some("2026年12月8日更新")),
        ] {
            assert_eq!(updated_at(time.parse().unwrap(), &now).as_deref(), label);
        }
        assert_eq!(plugin_updated(Some("不是时间")), None);
    }
}
