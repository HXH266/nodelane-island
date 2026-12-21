use super::{Item, Panel};
use crate::preferences::ui::*;
use gpui::{prelude::*, *};
use gpui_base::{Radio, RadioGroup};
use gpui_component::tooltip::Tooltip;

// 悬停提示与未声明分类时的匹配共用同一份关键词。
const CATEGORIES: &[(&str, &str)] = &[
    ("全部", "全部分类"),
    ("消息", "微信、QQ、邮件、消息通知"),
    ("效率", "便签、待办、剪贴板、快捷操作"),
    ("系统", "CPU、内存、电池、进程"),
    ("影音", "音乐、视频、歌词、媒体控制"),
    ("生活", "天气、日历、节假日"),
    ("开发", "GitHub、编译进度、代码托管"),
    ("AI", "大模型对话、额度、Token 用量"),
    ("网络", "网速、代理、IP、延迟"),
    ("设备", "蓝牙、耳机、外设、电量"),
    ("财经", "股票、基金、汇率、数字货币"),
    ("游戏", "战绩、游戏状态、Steam、帧率"),
    ("资讯", "新闻、热搜、RSS、行情快讯"),
];

fn contains(text: &str, term: &str) -> bool {
    // AI、IP 等按完整单词匹配，避免误中 Mail、Clipboard。
    if term.is_ascii() {
        text.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word.eq_ignore_ascii_case(term))
    } else {
        text.contains(term)
    }
}

pub(super) fn matches(item: &Item, category: usize) -> bool {
    if category == 0 {
        return true;
    }
    let (label, keywords) = CATEGORIES[category];
    let tagged = |name: &str| item.tags.iter().any(|tag| tag.eq_ignore_ascii_case(name));
    if CATEGORIES[1..].iter().any(|(name, _)| tagged(name)) {
        return tagged(label);
    }
    let description = item.description.as_deref().unwrap_or_default();
    std::iter::once(label)
        .chain(keywords.split('、'))
        .any(|term| tagged(term) || contains(&item.name, term) || contains(description, term))
}

impl Panel {
    pub(super) fn category_tags(&self, compact: bool, cx: &Context<Self>) -> Div {
        let c = self.colors;
        let tags = CATEGORIES.iter().enumerate().map(|(i, &(label, hint))| {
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
                .px(if compact { space::XS } else { space::INSET })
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
                        .hover(|s| s.bg(c.hover))
                        .active(|s| s.bg(c.pressed))
                })
                .focus_visible(|s| s.border_color(c.text))
                .tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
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
