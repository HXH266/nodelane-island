//! 主题按插件代次整份替换。字节码只由绘制设备解释。
use crate::{SpringPreset, geometry::Polygon, view::Color};
use std::{collections::HashMap, sync::Arc};

#[derive(Default)]
pub struct BlobMotion {
    pub hovered: bool,
    pub pressed: bool,
    pub dragging: bool,
    pub retiring: bool,
    pub scale: f32,
    pub outline: f32,
    pub reveal: f32,
    pub expansion_time: f32,
    pub velocity: [f32; 4],
}

mod layout;
pub mod palette;
pub use layout::{CapsuleMetrics, ExpandedMetrics, LayoutMetrics};

#[derive(Clone, Debug, Default)]
pub struct Theme {
    pub shader: Option<Arc<[u8]>>,
    pub uniforms: Arc<[[f32; 4]]>,
    // 参数滑块可能连续提交；更新时只克隆共享引用，不在邮箱锁内复制资源表。
    pub textures: Arc<[Arc<crate::view::DecodedImage>]>,
    pub passes: Arc<[Arc<[u8]>]>,
    pub history: bool,
    pub backdrop: bool,
    pub overlays: bool,
    pub editor_composite: bool,
    pub animated: bool,
    pub pointer: bool,
    pub ignore_reduced_motion: bool,
    pub appearance: palette::Appearance,
    pub palette: Option<Arc<palette::Palette>>,
    pub system_light: bool,
    pub high_contrast: bool,
    pub reduce_transparency: bool,
    pub system_accent: Option<Color>,
    pub colors: Arc<HashMap<Color, Color>>,
    pub font: Option<Arc<str>>,
    pub font_scale: Option<f32>,
    pub font_weight: Option<u16>,
    pub typography: Arc<HashMap<crate::view::TextStyle, Typography>>,
    pub button_height: Option<f32>,
    pub button_radius: Option<f32>,
    pub controls: Arc<controls::Controls>,
    pub control_scale: Option<f32>,
    pub divider: Option<Color>,
    pub divider_width: Option<f32>,
    pub layout: LayoutMetrics,
    pub radius: Option<f32>,
    pub expanded_radius: Option<f32>,
    pub exponent: Option<f32>,
    pub expanded_exponent: Option<f32>,
    pub shape: Option<Polygon>,
    pub expanded_shape: Option<Polygon>,
    pub hover_scale: Option<f32>,
    pub press_scale: Option<f32>,
    pub motion_scale: Option<f32>,
    pub springs: Springs,
    pub transitions: Transitions,
    pub micro: Option<SpringPreset>,
    pub press: Option<SpringPreset>,
}

pub use crate::{motion::Transitions, spring::Springs};

/// 每个字号角色逐字段覆盖；字号和行高以全局缩放前的 DIP 表示。
#[derive(Clone, Debug, Default)]
pub struct Typography {
    pub font: Option<Arc<str>>,
    pub font_size: Option<f32>,
    pub font_scale: Option<f32>,
    pub font_weight: Option<u16>,
    pub line_height: Option<f32>,
    pub tracking: Option<f32>,
}

impl Theme {
    pub fn has_custom_shape(&self) -> bool {
        self.shape.is_some() || self.expanded_shape.is_some()
    }

    // 环境变化也会复用字节码，但需要刷新内容缓存，不能走仅更新参数的路径。
    pub fn same_program(&self, other: &Self) -> bool {
        matches!((&self.shader, &other.shader), (Some(a), Some(b)) if Arc::ptr_eq(a, b))
            && self.uniforms.len() == other.uniforms.len()
            && self.appearance == other.appearance
            && self.system_light == other.system_light
            && self.high_contrast == other.high_contrast
            && self.reduce_transparency == other.reduce_transparency
            && self.system_accent == other.system_accent
    }
}

pub mod controls;
