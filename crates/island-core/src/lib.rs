//! Island geometry, input, Activity model and View trees, in device-independent pixels.

#![forbid(unsafe_code)]

pub mod activity;
pub mod arbiter;
pub mod clock;
mod content;
mod digits;
pub mod geometry;
pub mod hotkey;
pub mod layout;
mod motion;
pub mod placement;
pub mod prefs;
pub mod scene;
mod spring;
pub mod stage;
pub mod theme;
pub mod view;

pub use content::DrawCommand;
pub use geometry::{Blob, DockEdge, DockPosition, TOP_MARGIN};
pub use hotkey::{Hotkey, HotkeyConfig};
pub use layout::TextMeasurer;
pub use spring::{Limits as SpringLimits, Spring, SpringPreset};
pub use stage::{
    AutoHideDelay, IslandScale, MinimalThreshold, MonitorPolicy, ReducedMotionPolicy, Stage,
};

use std::time::Duration;

const LEAVE_MARGIN: f32 = 12.0;
const HOVER_DELAY: Duration = Duration::from_millis(80);
const COLLAPSE_DELAY: Duration = Duration::from_millis(450);
