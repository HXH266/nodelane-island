//! Immutable plugin-owned business pages. The host appends its own Channel and diagnostic pages.
use super::{SelectOption, SelectValue, SettingValue};
use crate::{
    activity::{ActivityViews, InterruptionLevel},
    view::{Color, SymbolId},
};
use std::{fmt, sync::Arc, time::Duration};

pub const PREVIEW_TIMEOUT: Duration = Duration::from_millis(300);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewRequest {
    Activity {
        channel: String,
    },
    Alert {
        channel: String,
        level: InterruptionLevel,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct PreviewResponse {
    pub views: ActivityViews,
    pub accent: Option<Color>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewUnavailable {
    NotRunning,
    NotImplemented,
    TimedOut,
    Failed(String),
}

pub type PreviewOutcome = Result<PreviewResponse, PreviewUnavailable>;

#[derive(Clone, Debug, PartialEq)]
pub struct PrefsPage {
    pub tabs: Vec<Subpage>,
    pub subview: Option<Subview>,
}

/// Changes delivered to the preference window for its current selection.
#[derive(Clone, Debug, PartialEq)]
pub enum PrefsUpdate {
    /// Replaces the displayed page and clears its inline error.
    Page(Arc<PrefsPage>),
    NotImplemented,
    /// Display the error alongside the last valid page, or alongside Layer 1 before the first page.
    Failed(String),
    /// 输入失效后保留页面，窗口必须撤销仍在路上的后续动作。
    InputFailed(String),
    Closed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Subpage {
    pub id: String,
    pub title: String,
    pub actions: Vec<Action>,
    pub children: Vec<PrefsNode>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Subview {
    /// 同一会话内连续编辑的草稿标识。标题和内联动作的投递标识都可能在重建时变化。
    pub draft_id: u64,
    pub title: String,
    pub on_close: ActionId,
    pub children: Vec<PrefsNode>,
    pub footer_actions: Vec<Action>,
}

/// Named actions can survive a rebuild. An inline callback belongs to one rendered page.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ActionId {
    Named(String),
    Inline(u64),
    // 命名文件字段连续可用时保留身份。路径每次变化都换投递版本，合并快照不能复活旧选择。
    File {
        field: u64,
        revision: u64,
    },
    // 仅用于投递：再次选择时，窗口显示的上一次选择可能尚未得到插件确认。
    FileAfter {
        field: u64,
        revision: u64,
        pending: Box<str>,
    },
    // 凭据属性随页面快照和动作一起投递，重建后不能把旧输入转交给同名普通控件。
    SecretNamed(String),
    SecretInline(u64),
    // 清除没有载荷，但仍是凭据输入；不能与替换凭据或同名按钮互相转投。
    ClearNamed(String),
    ClearInline(u64),
}

/// Missing payload denotes a button/reset or credential clear. Inputs carry plain values, including collections
/// (ordered entity ids) and range pairs (a table with low and high).
pub type ActionPayload = Option<SettingValue>;

#[derive(Clone, PartialEq)]
pub struct PrefsActionEvent {
    pub id: ActionId,
    pub payload: ActionPayload,
}

impl fmt::Debug for PrefsActionEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A change from SecretInput carries the credential only as a transient action payload.
        let mut event = f.debug_struct("PrefsActionEvent");
        // 在途路径和输入载荷一样不进入日志。
        match &self.id {
            ActionId::FileAfter {
                field, revision, ..
            } => event.field("field", field).field("revision", revision),
            id => event.field("id", id),
        }
        .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PrefsTone {
    #[default]
    Neutral,
    Accent,
    Positive,
    Warning,
    Destructive,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActionStyle {
    Primary,
    #[default]
    Secondary,
    Subtle,
    Destructive,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub id: Option<String>,
    pub label: String,
    pub icon: Option<SymbolId>,
    pub style: ActionStyle,
    pub loading: bool,
    pub disabled: bool,
    pub on_click: ActionId,
}

// None 沿用容器设置；显式 true 可在不可选的容器内单独开启复制。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrefsTextStyle {
    pub font: Option<Arc<str>>,
    pub font_size: Option<f32>,
    pub selectable: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Badge {
    pub style: PrefsTextStyle,
    pub text: String,
    pub tone: PrefsTone,
    pub icon: Option<SymbolId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SummaryMetric {
    pub style: PrefsTextStyle,
    pub label: String,
    pub value: String,
    pub sub: Option<String>,
    pub tone: PrefsTone,
    pub icon: Option<SymbolId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Meter {
    pub style: PrefsTextStyle,
    pub value: f64,
    pub max: f64,
    pub text: Option<String>,
    pub sub: Option<String>,
    pub tone: PrefsTone,
    pub markers: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Empty {
    pub style: PrefsTextStyle,
    pub icon: SymbolId,
    pub title: String,
    pub description: String,
    pub primary_action: Option<Action>,
    pub quick_picks: Vec<Action>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EntityItem {
    pub style: PrefsTextStyle,
    pub id: String,
    pub disabled: bool,
    pub icon: Option<SymbolId>,
    pub title: String,
    pub subtitle: Option<String>,
    pub badges: Vec<Badge>,
    pub meter: Option<Meter>,
    pub status_tone: PrefsTone,
    pub enabled: Option<bool>,
    pub on_toggle: Option<ActionId>,
    pub on_edit: Option<ActionId>,
    pub on_delete: Option<ActionId>,
    pub quick_actions: Vec<Action>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrefsTemplate {
    pub style: PrefsTextStyle,
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub icon: Option<SymbolId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrefsAxis {
    Vertical,
    Horizontal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrefsGap {
    Xs,
    Sm,
    Md,
    Lg,
}

#[derive(Clone, PartialEq)]
pub struct PrefsImage {
    pub source: Arc<crate::view::DecodedImage>,
    pub alt: String,
}

impl fmt::Debug for PrefsImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // 二维码像素可还原原文，诊断只记录尺寸。
        f.debug_struct("PrefsImage")
            .field("size", &self.source.natural)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrefsChartKind {
    Sparkline,
    Line,
    Bar,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrefsChart {
    pub kind: PrefsChartKind,
    pub label: String,
    // 偏好图表保留原始量程和精度，读屏与显示共用同一份读数。
    pub values: Vec<f64>,
    pub labels: Option<Vec<String>>,
    pub unit: Option<String>,
    pub tone: PrefsTone,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PrefsNode {
    // 只为显式指定公共属性的节点保留一层元数据，不改变原有节点形状或增加布局层级。
    With {
        id: Option<String>,
        disabled: bool,
        style: PrefsTextStyle,
        node: Box<Self>,
    },
    Stack {
        axis: PrefsAxis,
        gap: PrefsGap,
        children: Vec<Self>,
    },
    Grid {
        columns: u16,
        gap: PrefsGap,
        children: Vec<Self>,
    },
    Card {
        title: Option<String>,
        gap: PrefsGap,
        children: Vec<Self>,
    },
    Tree {
        title: String,
        children: Vec<Self>,
    },
    Divider,
    Link {
        label: String,
        url: String,
    },
    ActionGroup(Vec<Action>),
    Menu {
        label: String,
        actions: Vec<Action>,
    },
    Dialog {
        label: String,
        title: String,
        message: String,
        actions: Vec<Action>,
    },
    Section {
        title: String,
        description: Option<String>,
        collapsible: bool,
        actions: Vec<Action>,
        children: Vec<Self>,
    },
    Row {
        title: String,
        description: Option<String>,
        icon: Option<SymbolId>,
        badge: Option<Badge>,
        modified: bool,
        on_reset: Option<ActionId>,
        trailing: Option<Box<Self>>,
    },
    Empty(Empty),
    SummaryStrip(Vec<SummaryMetric>),
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Chart(PrefsChart),
    Meter(Meter),
    Badge(Badge),
    Callout {
        tone: PrefsTone,
        title: String,
        message: Option<String>,
        action: Option<Action>,
    },
    IslandPreview(Arc<PreviewResponse>),
    Image(PrefsImage),
    Avatar(PrefsImage),
    QrCode(PrefsImage),
    Collection {
        items: Vec<EntityItem>,
        empty: Option<Empty>,
        reorderable: bool,
        on_reorder: Option<ActionId>,
    },
    EntityItem(Box<EntityItem>),
    TemplatePicker {
        items: Vec<PrefsTemplate>,
        on_select: ActionId,
    },
    ManagedSetting {
        key: String,
    },
    ManagedSettingsSection {
        keys: Option<Vec<String>>,
        title: Option<String>,
    },
    Action(Action),
    SecretInput {
        label: String,
        has_value: bool,
        masked_hint: Option<String>,
        placeholder: Option<String>,
        on_change: ActionId,
        on_clear: ActionId,
    },
    RangePair {
        low: f64,
        high: f64,
        bounds: NumberBounds,
        on_change: ActionId,
        on_reset: Option<ActionId>,
    },
    Input {
        label: Option<String>,
        field: PrefsInput,
        on_change: ActionId,
    },
    Markdown(Arc<str>),
    Text(Arc<str>),
}

impl PrefsNode {
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::With { id, .. } => id.as_deref(),
            Self::EntityItem(item) => Some(&item.id),
            Self::Action(action) => action.id.as_deref(),
            _ => None,
        }
    }

    pub fn disabled(&self) -> bool {
        match self {
            Self::With { disabled, .. } => *disabled,
            Self::EntityItem(item) => item.disabled,
            Self::Action(action) => action.disabled,
            _ => false,
        }
    }

    pub fn content(&self) -> &Self {
        match self {
            Self::With { node, .. } => node,
            _ => self,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NumberBounds {
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    pub unit: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PrefsTag {
    String(String),
    Integer(i64),
    Float(f64),
}

#[derive(Clone, Debug, PartialEq)]
pub enum PrefsInput {
    Toggle(bool),
    Slider {
        value: f64,
        bounds: NumberBounds,
    },
    Number {
        value: f64,
        bounds: NumberBounds,
    },
    Select {
        value: SelectValue,
        options: Vec<SelectOption>,
    },
    SearchSelect {
        value: Option<SelectValue>,
        options: Arc<[SelectOption]>,
        searchable: bool,
    },
    MultiSelect {
        value: Vec<SelectValue>,
        options: Arc<[SelectOption]>,
        searchable: bool,
    },
    Text {
        value: String,
        placeholder: Option<String>,
        validation_error: Option<String>,
    },
    Tags(Vec<PrefsTag>),
    Color {
        value: Color,
        presets: Vec<Color>,
    },
    Textarea {
        value: String,
        placeholder: Option<String>,
    },
    TimePicker {
        value: String,
        placeholder: Option<String>,
    },
    FilePicker {
        value: String,
        placeholder: Option<String>,
        directory: bool,
    },
}
