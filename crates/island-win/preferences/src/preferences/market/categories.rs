use super::{Item, Panel};
use crate::preferences::ui::*;
use gpui::{prelude::*, *};
use gpui_base::{Radio, RadioGroup};

pub const THEME: &str = "主题";
const CATEGORIES: &[&str] = &[
    "全部", THEME, "消息", "效率", "系统", "影音", "生活", "开发", "AI", "网络", "设备", "财经",
    "游戏", "资讯",
];

pub(super) fn matches(item: &Item, category: usize) -> bool {
    category == 0 || has_tag(item, CATEGORIES[category])
}

pub(super) fn has_tag(item: &Item, name: &str) -> bool {
    item.tags.iter().any(|tag| tag.eq_ignore_ascii_case(name))
}

fn theme_icon() -> Div {
    icon("\u{e790}")
        .text_size(typography::ICON_SMALL)
        .line_height(typography::CAPTION_LINE)
}

pub fn theme_tag(c: Colors) -> Div {
    row()
        .flex_shrink_0()
        .gap(space::XS)
        .px(space::COMPACT)
        .py(space::XXS)
        .rounded(radius::CONTROL)
        .bg(tint(c.accent))
        .text_color(c.accent)
        .map(typography::caption)
        .font_weight(typography::EMPHASIS)
        .child(theme_icon())
        .child(THEME)
}

impl Panel {
    pub(super) fn category_tags(&self, compact: bool, cx: &Context<Self>) -> Div {
        let c = self.colors;
        let tags = CATEGORIES.iter().enumerate().map(|(i, &label)| {
            let selected = i == self.market.category;
            let choose = cx.listener(move |p, _: &ClickEvent, _, cx| {
                p.market.category = i;
                p.scroll.set_offset(Default::default());
                cx.notify();
            });
            Radio::new(i)
                .checked(selected)
                .set_position(i + 1, CATEGORIES.len())
                .accessibility_label(label)
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .px(if compact { space::XS } else { space::SM })
                .when(compact, |r| {
                    r.map(typography::caption).min_w(control::HEIGHT)
                })
                .h(control::HEIGHT)
                .rounded_full()
                .border(stroke::LINE)
                .border_color(c.line)
                .cursor_pointer()
                .when(selected, |r| {
                    r.bg(c.accent)
                        .text_color(c.on_accent)
                        .font_weight(typography::EMPHASIS)
                })
                .when(!selected, |r| {
                    r.bg(c.section)
                        .when(label == THEME, |r| {
                            r.bg(tint(c.accent)).text_color(c.accent)
                        })
                        .hover(|s| s.bg(c.hover))
                        .active(|s| s.bg(c.pressed))
                })
                .focus_visible(|s| s.border_color(c.text))
                .when(label == THEME, |r| {
                    r.gap(space::XS)
                        .font_weight(typography::EMPHASIS)
                        .child(theme_icon())
                })
                .child(label)
                .on_change(move |_, e, w, cx| choose(e, w, cx))
        });
        let group = RadioGroup::new("store-categories")
            .aria_label("插件分类")
            .axis(Axis::Horizontal)
            .flex()
            .flex_wrap()
            .gap(if compact { space::XS } else { space::COMPACT })
            .children(tags);
        focus_target(div().flex_1().min_w_0()).child(group)
    }
}
