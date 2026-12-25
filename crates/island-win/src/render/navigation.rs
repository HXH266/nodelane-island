use super::{
    Projection, Renderer, finish_draw,
    surface::{Constants, Pass, raster_anchor},
};
use island_core::{
    geometry::{Point, bucket_pixels},
    scene::{FocusRing, Frame, MenuSnapshot},
    view::Rect,
};
use std::sync::Arc;
use windows::core::Result;

pub(super) enum Overlay<'a> {
    Ring(FocusRing),
    Menu(MenuSnapshot<'a>),
}

impl Overlay<'_> {
    pub fn focus(mut ring: FocusRing, frame: &Frame, dpi: f32) -> Self {
        if let Some(id) = ring.outline_of
            && let Some(blob) = frame
                .clusters
                .iter()
                .filter(|c| c.raster_stable)
                .flat_map(|c| c.blobs())
                .map(|&i| &frame.blobs[i])
                .find(|b| b.id == id)
        {
            let (x, top) = raster_anchor(blob, dpi, true);
            ring.contour.center = Point::new(x / dpi, top / dpi + blob.contour.blob.height * 0.5);
        }
        Self::Ring(ring)
    }

    pub fn pass(&self) -> Pass {
        match self {
            Self::Ring(_) => Pass::FocusRing,
            Self::Menu(_) => Pass::Menu,
        }
    }

    pub fn bounds(&self) -> Rect {
        match self {
            Self::Ring(ring) => {
                // 焦点环只为当前屏可见部分申请交换链，着色器仍使用完整轮廓。
                let r = ring.contour.rect().outset(ring.width * 0.5);
                r.intersection(ring.monitor)
            }
            Self::Menu(menu) => menu.bounds,
        }
    }

    fn origin(&self, scale: f32) -> (f32, f32) {
        let r = self.bounds();
        ((r.x * scale).floor(), (r.y * scale).floor())
    }

    pub fn bucket(&self, scale: f32) -> (u32, u32) {
        let r = self.bounds();
        let (x, y) = self.origin(scale);
        // Include the fractional distance from the integer visual origin to the contour.
        (
            bucket_pixels((r.right() * scale - x).max(1.), 1.),
            bucket_pixels((r.bottom() * scale - y).max(1.), 1.),
        )
    }
}

#[derive(PartialEq)]
struct MenuLayout {
    bounds: Rect,
    radius: f32,
    padding: f32,
    row_height: f32,
    scale: f32,
    selected: Option<usize>,
    pressed: Option<usize>,
}

#[derive(Default)]
pub(super) struct MenuCache {
    layout: Option<MenuLayout>,
    labels: Vec<Arc<str>>,
}

impl MenuCache {
    fn update(&mut self, menu: &MenuSnapshot<'_>) -> bool {
        let layout = MenuLayout {
            bounds: menu.bounds,
            radius: menu.radius,
            padding: menu.padding,
            row_height: menu.row_height,
            scale: menu.scale,
            selected: menu.selected,
            pressed: menu.pressed,
        };
        if self.labels == menu.labels {
            if self.layout.as_ref() == Some(&layout) {
                return false;
            }
        } else {
            self.labels.clear();
            self.labels.extend_from_slice(menu.labels);
        }
        self.layout = Some(layout);
        true
    }
}

impl Renderer {
    /// Returns whether the visual moved and whether its swap chain presented.
    pub(super) fn draw_overlay(
        &mut self,
        i: usize,
        overlay: &Overlay<'_>,
        projection: Projection,
        stage: &island_core::Stage<impl island_core::TextMeasurer>,
    ) -> Result<(bool, bool)> {
        let scale = projection.scale;
        let origin = overlay.origin(scale);
        let s = &mut self.pool[i];
        let size = s.target_size(projection, overlay.bucket(scale), stage.is_settled());
        let moved = s.place(projection, origin)? | s.restore_chain()?;
        let pipeline = &self.pipeline;
        s.resize(&pipeline.context, size)?;
        let mut constants = match overlay {
            Overlay::Ring(ring) => Constants::focus(ring, scale, origin),
            Overlay::Menu(menu) => Constants::menu(menu.opacity),
        };
        if pipeline.program(constants.pass).is_some() {
            constants.theme = super::surface::ThemeInputs::new(stage, scale, origin);
            constants.theme.finish(s, pipeline.uniform_revision);
        }
        let paint_menu = match overlay {
            Overlay::Ring(_) => false,
            Overlay::Menu(menu) => {
                self.menu_cache.update(menu) || s.last.as_ref().is_none_or(|c| c.pass != Pass::Menu)
            }
        };
        let slot = match overlay {
            Overlay::Ring(ring) => ring.taskbar_slot,
            Overlay::Menu(_) => None,
        };
        let taskbar = super::surface::TaskbarClip::new(
            stage
                .monitor_at(overlay.bounds().midpoint())
                .1
                .taskbar_top(),
            std::iter::once(slot),
            scale,
            origin,
            size,
            &mut constants.theme,
        );
        if !paint_menu && s.taskbar == taskbar && s.last.as_ref() == Some(&constants) {
            return Ok((moved, false));
        }
        s.taskbar = taskbar;
        s.last = None;
        s.members.clear();
        s.has_overlay = false;
        let buffers = s.prepare(
            &pipeline.device,
            &pipeline.painter.dc,
            constants.layers,
            scale,
            #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
            self.capture,
        )?;
        if let Overlay::Menu(menu) = overlay
            && paint_menu
        {
            let layers = buffers.content_layers();
            // SAFETY: Draw the complete premultiplied menu before the shader reads it.
            // EndDraw and target release also run on a DirectWrite layout error.
            unsafe {
                let painter = &pipeline.painter;
                painter.dc.SetTarget(layers.target(0));
                painter.dc.BeginDraw();
                painter.dc.Clear(None);
                let draw = painter.menu(menu, origin, scale);
                let end = painter.dc.EndDraw(None, None);
                painter.dc.SetTarget(None);
                finish_draw(draw, end)?;
            }
        }
        self.present_surface(i, &constants)?;
        self.pool[i].last = Some(constants);
        Ok((moved, true))
    }
}
