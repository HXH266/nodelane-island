use super::{Panel, Service, ui::*};
use crate::native::PreviewRenderer;
use gpui::{
    Context, Div, InteractiveElement, KeyDownEvent, ObjectFit, ParentElement, Pixels, RenderImage,
    Role, StatefulInteractiveElement, Styled, StyledImage, Window, img, px,
};
use island_core::{
    activity::{ActivityViews, ExpandedSize, InterruptionLevel, Presentation},
    prefs::PreviewResponse,
    stage::preview::Mode,
};
use std::{
    cell::Cell,
    collections::HashMap,
    rc::Rc,
    sync::{Arc, OnceLock},
};

// 离屏栅格化和窗口排版共用同一个可用高度，控件区不占用预览图。
fn image_height() -> Pixels {
    tile::PREVIEW_HEIGHT - tile::PREVIEW_CONTROLS
}

pub(super) fn stage_frame(c: Colors) -> Div {
    column()
        .gap_0()
        .w_full()
        .h(tile::PREVIEW_HEIGHT)
        .flex_none()
        .items_center()
        .justify_center()
        .bg(c.stage)
        .rounded(radius::CARD)
        .overflow_hidden()
}

pub(super) struct Tile {
    response: Arc<PreviewResponse>,
    level: Option<InterruptionLevel>,
    presentation: Mode,
    scale: f32,
    frame: OnceLock<Option<Arc<RenderImage>>>,
}

impl Tile {
    pub(super) fn draw(&self, renderer: &mut Option<PreviewRenderer>) {
        // 只有服务线程初始化；失败也封存结果，窗口用 get 读取，既不等待也不轮询。
        self.frame.get_or_init(|| {
            if renderer.is_none() {
                *renderer = PreviewRenderer::new().ok();
            }
            let pixels = renderer
                .as_mut()?
                .pixels(
                    &self.response,
                    self.presentation,
                    self.level,
                    self.scale,
                    image_height().into(),
                )
                .ok()?;
            super::render_image(pixels.width, pixels.height, pixels.bgra)
        });
    }
}

#[derive(Default)]
struct Stage {
    seen: bool,
    visible: Rc<Cell<bool>>,
    selected: Option<Mode>,
    tile: Option<Arc<Tile>>,
    pending: Option<Arc<Tile>>,
}

#[derive(Default)]
pub(super) struct Previews {
    scale: f32,
    stages: HashMap<u64, Stage>,
}

impl Previews {
    pub(super) fn begin(&mut self, window: &Window) {
        self.scale = window.scale_factor().clamp(1., 2.);
        for stage in self.stages.values_mut() {
            stage.seen = false;
        }
    }

    pub(super) fn finish(
        &mut self,
        service: &Service,
        window: &mut Window,
    ) -> Result<(), crate::Error> {
        let mut changed = false;
        self.stages.retain(|_, stage| {
            if !stage.seen || !stage.visible.get() || stage.pending.is_some() {
                let old = std::mem::replace(&mut stage.tile, stage.pending.take());
                changed |= old.is_some() || stage.tile.is_some();
                if let Some(Some(frame)) = old.as_ref().and_then(|tile| tile.frame.get()) {
                    let _ = window.drop_image(frame.clone());
                }
            }
            stage.seen
        });
        if !changed {
            return Ok(());
        }
        // 服务只保留最后一批；补齐仍在途的项，空批次让服务释放预览设备。
        let missing = self
            .stages
            .values()
            .filter_map(|stage| stage.tile.as_ref())
            .filter(|tile| tile.frame.get().is_none())
            .map(Arc::downgrade)
            .collect();
        service.rasterize(missing)
    }
}

fn presentations(
    views: &ActivityViews,
    level: Option<InterruptionLevel>,
    selected: Option<Mode>,
) -> impl Iterator<Item = Mode> + use<> {
    use Presentation::*;
    let e = &views.expanded;
    let mut order = match level {
        Some(InterruptionLevel::Peek) => [Some(Compact.into()), None, None, None],
        Some(_) => [Some(Expanded.into()), None, None, None],
        None => [
            (views.compact_leading.is_some() || views.compact_trailing.is_some())
                .then_some(Compact.into()),
            views.minimal.as_ref().map(|_| Minimal.into()),
            (e.leading.is_some()
                || e.center.is_some()
                || e.trailing.is_some()
                || (e.size != ExpandedSize::S && e.bottom.is_some()))
            .then_some(Expanded.into()),
            // 即使没有独立竖排或 Minimal，桌面也会显示插件图标。
            Some(Mode::Vertical),
        ],
    };
    // 选中项排到首位，跳过缺失的呈现；新快照缺少原选项时回到首个可用项。
    if selected.is_some()
        && let Some(index) = order.iter().position(|&p| p == selected)
    {
        order.rotate_left(index);
    }
    order.into_iter().flatten()
}

impl Panel {
    fn select_preview(&mut self, id: u64, presentation: Mode, cx: &mut Context<Self>) {
        if let Some(stage) = self.previews.stages.get_mut(&id) {
            stage.selected = Some(presentation);
            cx.notify();
        }
    }

    pub(super) fn stage(
        &mut self,
        id: u64,
        response: Arc<PreviewResponse>,
        level: Option<InterruptionLevel>,
        name: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let c = self.colors;
        let root = stage_frame(c);
        let scale = self.previews.scale;
        let stage = self.previews.stages.entry(id).or_default();
        let mut choices = presentations(&response.views, level, stage.selected);
        let Some(presentation) = choices.next() else {
            return root.child(caption(c, "暂无可用预览"));
        };
        stage.seen = true;
        stage.selected = Some(presentation);
        let label = match presentation {
            Mode::Standard(Presentation::Compact) => "常规",
            Mode::Standard(Presentation::Minimal) => "精简",
            Mode::Standard(Presentation::Expanded)
                if level == Some(InterruptionLevel::Prominent) =>
            {
                "大幅展开"
            }
            Mode::Standard(Presentation::Expanded) => "展开",
            Mode::Vertical => "侧边竖排",
        };
        let mut controls = row().h(tile::PREVIEW_CONTROLS).justify_center();
        if let Some(next) = choices.next() {
            let previous = choices.last().unwrap_or(next);
            let button = |glyph: &'static str, title: &str, target| {
                icon_button(key((id, glyph)), glyph, format!("{name}：{title}")).on_click(
                    cx.listener(move |panel, _, _, cx| panel.select_preview(id, target, cx)),
                )
            };
            controls = controls
                .child(button("\u{e76b}", "上一形态", previous))
                .child(caption(c, label).w(tile::PREVIEW_LABEL).text_center())
                .child(button("\u{e76c}", "下一形态", next))
                .on_key_down(cx.listener(move |panel, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.modifiers.modified() {
                        return;
                    }
                    let target = match event.keystroke.key.as_str() {
                        "left" => previous,
                        "right" => next,
                        _ => return,
                    };
                    cx.stop_propagation();
                    panel.select_preview(id, target, cx);
                }));
        } else {
            controls = controls.child(caption(c, label));
        }

        let visible = stage.visible.clone();
        let cached = stage.tile.as_ref().filter(|tile| {
            visible.get()
                && Arc::ptr_eq(&tile.response, &response)
                && tile.level == level
                && tile.presentation == presentation
                && tile.scale == scale
        });
        if visible.get() && cached.is_none() {
            stage.pending = Some(Arc::new(Tile {
                response,
                level,
                presentation,
                scale,
                frame: OnceLock::new(),
            }));
        }
        let mut content = row()
            .w_full()
            .h(image_height())
            .px(space::SM)
            .items_center()
            .justify_center();
        match cached.and_then(|tile| tile.frame.get()) {
            Some(Some(frame)) => {
                // 帧尺寸是物理像素；恢复到 DIP 后只允许等比缩小，避免放大 Minimal。
                let size = frame.size(0);
                content = content.child(
                    img(frame.clone())
                        .w(px(size.width.0 as f32 / scale))
                        .h(px(size.height.0 as f32 / scale))
                        .max_w_full()
                        .max_h_full()
                        .object_fit(ObjectFit::Contain)
                        .id(("preview", id))
                        .role(Role::Image)
                        .aria_label(format!("{name}：{label} 预览")),
                );
            }
            Some(None) => content = content.child(caption(c, "预览暂不可用")),
            None => content = content.child(caption(c, "正在加载预览…")),
        }

        // 排版后裁剪区已经是舞台与各层滚动视口的交集。只在进出视口时补一帧。
        let panel = cx.entity_id();
        root.child(content)
            .child(controls)
            .on_children_prepainted(move |_, window, _| {
                let now = window.is_visible() && !window.content_mask().bounds.is_empty();
                if visible.replace(now) != now {
                    window.on_next_frame(move |_, cx| cx.notify(panel));
                }
            })
    }
}

#[cfg(test)]
#[test]
fn only_cycle_usable_slots_and_respect_alert_level() {
    use Presentation::*;
    use island_core::view::View;

    let mut views = ActivityViews::default();
    let text = View::text("42", Default::default());
    views.compact_trailing = Some(text.clone());
    views.minimal = Some(text.clone());
    views.expanded.bottom = Some(text);
    views.expanded.size = ExpandedSize::S;
    let (minimal, compact, expanded) = (
        Mode::Standard(Minimal),
        Mode::Standard(Compact),
        Mode::Standard(Expanded),
    );
    assert!(presentations(&views, None, Some(minimal)).eq([minimal, Mode::Vertical, compact]));
    views.expanded.size = ExpandedSize::M;
    assert!(presentations(&views, None, Some(minimal)).eq([
        minimal,
        expanded,
        Mode::Vertical,
        compact
    ]));
    assert!(presentations(&views, Some(InterruptionLevel::Peek), Some(minimal)).eq([compact]));
    assert!(presentations(&views, Some(InterruptionLevel::Banner), None).eq([expanded]));
}
