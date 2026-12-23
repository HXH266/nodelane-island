//! Offline plugin preferences. Settings contain plain values, including credential slot names.
mod health;
mod page;
mod priority;
pub mod store;
mod validation;
pub mod window;

pub use crate::view::SymbolId;
pub use health::*;
pub use page::*;
pub use priority::{PriorityError, PriorityItem, reorder_priorities};
pub use validation::ValidationError;

use std::{
    cmp::Ordering,
    collections::BTreeMap,
    fmt,
    path::{Component, Path},
    sync::Arc,
};

pub type SettingValues = BTreeMap<String, SettingValue>;

#[derive(Clone, Debug, PartialEq)]
pub enum SettingValue {
    Bool(bool),
    Integer(i64),
    Float(f64),
    String(String),
    /// Canonical TOML spelling, distinct from a quoted string with the same contents.
    Datetime(String),
    Array(Vec<SettingValue>),
    Table(SettingValues),
}

impl SettingValue {
    pub fn as_number(&self) -> Option<Number> {
        match self {
            Self::Integer(i) => Some(Number::Integer(*i)),
            Self::Float(f) => Some(Number::Float(*f)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Number {
    Integer(i64),
    Float(f64),
}

impl Number {
    pub fn as_f64(self) -> f64 {
        match self {
            Self::Integer(i) => i as f64,
            Self::Float(f) => f,
        }
    }
}

impl PartialEq for Number {
    fn eq(&self, other: &Self) -> bool {
        self.partial_cmp(other) == Some(Ordering::Equal)
    }
}

impl PartialOrd for Number {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        match (*self, *other) {
            (Self::Integer(a), Self::Integer(b)) => a.partial_cmp(&b),
            (Self::Float(a), Self::Float(b)) => a.partial_cmp(&b),
            (Self::Float(_), Self::Integer(_)) => other.partial_cmp(self).map(Ordering::reverse),
            (Self::Integer(a), Self::Float(b)) => {
                // Widen the integer instead of rounding it to a 53-bit mantissa.
                if b.is_nan() {
                    return None;
                }
                match i128::from(a).cmp(&(b as i128)) {
                    Ordering::Equal => 0.0_f64.partial_cmp(&b.fract()),
                    order => Some(order),
                }
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NumericConstraints<B = Option<Number>> {
    pub min: B,
    pub max: B,
    pub step: Option<Number>,
    pub unit: Option<String>,
    pub lte: Option<String>,
    pub gte: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SelectValue {
    String(String),
    Integer(i64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectOption {
    pub value: SelectValue,
    pub label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectStyle {
    Segmented,
    Dropdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagItemType {
    Int,
    Float,
    String,
}

/// A compiled text constraint. The Header reader supplies the regex implementation.
pub trait TextPattern: fmt::Debug + Send + Sync {
    fn as_str(&self) -> &str;
    fn is_match(&self, text: &str) -> bool;
}

impl PartialEq for dyn TextPattern {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SettingType {
    Toggle,
    Number(NumericConstraints),
    Slider(NumericConstraints<Number>),
    Select {
        options: Vec<SelectOption>,
        style: SelectStyle,
    },
    Color {
        presets: Vec<String>,
    },
    Text {
        placeholder: Option<String>,
        max_length: Option<usize>,
        pattern: Option<Arc<dyn TextPattern>>,
    },
    Tags {
        item_type: TagItemType,
        unit: Option<String>,
        unique: bool,
        min: Option<Number>,
        max: Option<Number>,
        max_items: Option<usize>,
    },
    SecretRef {
        placeholder: Option<String>,
    },
    Custom,
}

pub type SettingKind = SettingType;

#[derive(Clone, Debug, PartialEq)]
pub struct SettingSpec {
    pub label: String,
    pub description: Option<String>,
    pub group: Option<String>,
    pub default: SettingValue,
    pub kind: SettingKind,
}

impl SettingSpec {
    /// Resolve an effective secret_ref to a slot in this plugin's credential namespace.
    pub fn secret_slot<'a>(&self, key: &'a str, value: &'a SettingValue) -> Option<&'a str> {
        match (&self.kind, value) {
            (SettingKind::SecretRef { .. }, SettingValue::String(slot)) => {
                let name = if slot.is_empty() { key } else { slot.as_str() };
                (!name.is_empty() && !name.contains('\0')).then_some(name)
            }
            _ => None,
        }
    }
}

/// Declarations retain Header order for groups, adjacent controls and offline display.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SettingsSchema(Vec<(String, SettingSpec)>);

impl SettingsSchema {
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&str, &SettingSpec)> {
        self.0.iter().map(|(key, spec)| (key.as_str(), spec))
    }

    pub fn get(&self, key: &str) -> Option<&SettingSpec> {
        self.iter().find(|(k, _)| *k == key).map(|(_, spec)| spec)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn defaults(&self) -> SettingValues {
        self.iter()
            .map(|(key, spec)| (key.to_owned(), spec.default.clone()))
            .collect()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChannelMeta {
    /// Display the Channel id when its Header omits a label.
    pub label: Option<Arc<str>>,
    pub description: Option<Arc<str>>,
    pub sound: Option<Arc<str>>,
    pub loop_sound: bool,
}

pub const BUILTIN_SOUNDS: [(&str, &str); 5] = [
    ("builtin:clear", "清脆"),
    ("builtin:soft", "轻柔"),
    ("builtin:drop", "水滴"),
    ("builtin:bell", "钟声"),
    ("builtin:radar", "雷达"),
];

/// 本地副本按内容去重；文件名只用于展示，不参与路径拼接。
pub fn local_sound(key: &str) -> Option<(&str, &str)> {
    let (hash, name) = key.strip_prefix("local:")?.split_once(':')?;
    (hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit())).then_some((hash, name))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlertSound {
    pub enabled: bool,
    pub volume: u8,
    pub default: String,
}

impl Default for AlertSound {
    fn default() -> Self {
        Self {
            enabled: true,
            volume: 70,
            default: BUILTIN_SOUNDS[0].0.into(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct PluginSound {
    pub label: String,
    pub file: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginIcon {
    Symbol(SymbolId),
    Asset(Arc<str>),
}

impl PluginIcon {
    pub fn parse(value: &str) -> Option<Self> {
        if value.trim().is_empty() || value.chars().any(char::is_control) {
            return None;
        }
        if let Some(symbol) = SymbolId::parse(value) {
            return Some(Self::Symbol(symbol));
        }
        let path = Path::new(value);
        if path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
            && !value.contains([':', '*', '?', '"', '<', '>', '|'])
            && !value.ends_with(['/', '\\'])
            && (path.extension().is_some() || path.components().count() > 1)
        {
            Some(Self::Asset(value.into()))
        } else {
            None
        }
    }
}
