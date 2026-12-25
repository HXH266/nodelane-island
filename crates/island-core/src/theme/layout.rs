use crate::{activity::ExpandedSize, geometry::MIN_COMPACT, view::Size};
use std::sync::LazyLock;

#[derive(Clone, Debug, Default)]
pub struct LayoutMetrics {
    pub capsule: CapsuleMetrics,
    pub s: ExpandedMetrics,
    pub m: ExpandedMetrics,
    pub l: ExpandedMetrics,
    pub xl: ExpandedMetrics,
}

impl LayoutMetrics {
    pub(crate) fn get(theme: Option<&super::Theme>) -> &Self {
        static DEFAULT: LazyLock<LayoutMetrics> = LazyLock::new(LayoutMetrics::default);
        match theme {
            Some(t) => &t.layout,
            None => &DEFAULT,
        }
    }

    pub(crate) fn tier(&self, tier: ExpandedSize) -> ExpandedMetrics {
        match tier {
            ExpandedSize::S => self.s,
            ExpandedSize::M => self.m,
            ExpandedSize::L => self.l,
            ExpandedSize::Xl => self.xl,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ExpandedMetrics {
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub padding_x: Option<f32>,
    pub padding_y: Option<f32>,
    pub header_height: Option<f32>,
    pub column_gap: Option<f32>,
    pub row_gap: Option<f32>,
    pub leading_width: Option<f32>,
    pub trailing_min_width: Option<f32>,
    pub trailing_max_width: Option<f32>,
}

#[derive(Clone, Copy, Debug)]
pub struct CapsuleMetrics {
    pub idle_width: f32,
    pub idle_height: f32,
    pub dock_reserve: Option<f32>,
    pub detached_reserve: Option<f32>,
    pub compact_min_width: f32,
    pub compact_max_width: f32,
    pub compact_empty_width: f32,
    pub compact_height: f32,
    // 缺省时按端部元素做光学补偿，显式值（包括零）直接生效。
    pub compact_padding_x: Option<f32>,
    pub compact_padding_y: f32,
    pub compact_gap: f32,
    pub slot_max_width: f32,
    pub segment_inset: f32,
    pub segment_gap: f32,
    pub segment_min_width: f32,
    pub segment_padding_x: Option<f32>,
    pub segment_padding_y: f32,
    pub segment_slot_gap: f32,
    pub minimal_width: f32,
    pub minimal_height: f32,
    pub minimal_padding_x: f32,
    pub minimal_padding_y: f32,
    pub vertical_min_height: f32,
    pub vertical_segment_min_height: f32,
    pub vertical_segment_max_height: f32,
    pub vertical_padding_x: f32,
    pub vertical_padding_y: f32,
    pub attachment_gap: f32,
    pub transient_gap: f32,
}

impl Default for CapsuleMetrics {
    fn default() -> Self {
        Self {
            idle_width: 96.,
            idle_height: 24.,
            dock_reserve: None,
            detached_reserve: None,
            compact_min_width: MIN_COMPACT.width,
            compact_max_width: 320.,
            compact_empty_width: 216.,
            compact_height: MIN_COMPACT.height,
            compact_padding_x: None,
            compact_padding_y: 5.,
            compact_gap: 20.,
            slot_max_width: 132.,
            segment_inset: 4.,
            segment_gap: 4.,
            segment_min_width: 26.,
            segment_padding_x: None,
            segment_padding_y: 1.,
            segment_slot_gap: 6.,
            minimal_width: 26.,
            minimal_height: 26.,
            minimal_padding_x: 2.,
            minimal_padding_y: 2.,
            vertical_min_height: 52.,
            vertical_segment_min_height: 26.,
            vertical_segment_max_height: 132.,
            vertical_padding_x: 2.,
            vertical_padding_y: 2.,
            attachment_gap: 6.,
            transient_gap: 12.,
        }
    }
}

impl CapsuleMetrics {
    // 每个锚点按本屏独立取交集，停放试排和真正排版使用同一组边界。
    pub(crate) fn constrained(mut self, main: f32, cross: f32, vertical: bool) -> Self {
        self.idle_width = self.idle_width.min(main);
        self.idle_height = self.idle_height.min(cross);
        self.compact_height = self.compact_height.min(cross);
        self.compact_max_width = self.compact_max_width.min(main);
        self.vertical_min_height = self.vertical_min_height.min(main);
        // 只有内缩会吃掉整个热区时才回退，保留仍然可用的亚像素间距。
        let span = main.min(self.compact_height);
        if 2. * self.segment_inset >= span {
            self.segment_inset = (span - 1.).max(0.) * 0.5;
        }
        self.segment_gap = self.segment_gap.min(main);
        let room = (main - 2. * self.segment_inset).max(0.);
        let span = self.segment_cross();
        self.minimal_width = self.minimal_width.min(if vertical { span } else { room });
        self.minimal_height = self.minimal_height.min(if vertical { room } else { span });
        self
    }

    pub(crate) fn segment_cross(self) -> f32 {
        (self.compact_height - 2. * self.segment_inset).max(0.)
    }

    pub(crate) fn minimum(self) -> Size {
        Size::new(
            self.compact_min_width.min(self.compact_max_width),
            self.compact_height,
        )
    }
}
