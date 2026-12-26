//! 普通事件和编辑通知分别有界合并，Alert 结局按在途版本留存，共用投递顺序。
//! A plugin producing many distinct snapshots can wait for outbox space. Revoking
//! its generation releases that wait even if the UI never consumes another command.
use crate::{
    GenerationState, PluginEvent,
    prefs::{PageSlot, PrefsCapabilities, PrefsSessionId, PrefsUpdate, PreviewSlot},
};
use island_core::{
    activity::{
        ActivityId, ActivityViews, AlertEndReason, AlertId, AlertSnapshot, ExpandedViews,
        HOST_ALERT_CHANNEL, HostCommand, PREVIEW_ALERT_PREFIX, PublicationLifetime,
    },
    arbiter::Owner,
    hotkey::CommandTargets,
    layout::{Identity, NodeId},
    prefs::{
        PreviewResponse, PreviewUnavailable,
        window::{ThemeChoice, ThemeStatus},
    },
    stage::{Input, TextEdit},
    theme::Theme,
    view::{EditorEvent, Key, Size, TextStyle, View, ViewKind, Width},
};
use std::{
    collections::{HashMap, VecDeque, hash_map},
    ops::Range,
    os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle},
    sync::{
        Arc, Condvar, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForSingleObject},
};

pub(crate) const CAPACITY: usize = 256;
pub(crate) const INBOX_FULL: &str = "plugin inbox is full";
pub(crate) const TRANSIENT_PREFIX: &str = "\0island/transient/";

/// A Stage reply can arrive after an id has been reused, even in a successor VM.
pub(crate) fn next_revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .expect("exhausted all publication revisions")
}

/// 宿主专用 Channel。同一 id 更新原 Alert；按钮的 Key 独立标识动作。
pub fn host_alert(id: &str, expanded: ExpandedViews) -> HostCommand {
    let mut snapshot = banner_snapshot(id, expanded);
    snapshot.revision = next_revision();
    HostCommand::Alert(snapshot)
}

pub fn host_banner(id: &str, message: &str) -> HostCommand {
    host_alert(
        id,
        ExpandedViews {
            center: Some(View::text(message, TextStyle::Label)),
            ..Default::default()
        },
    )
}

/// 宿主诊断动作的目标独立于 Alert id；空目标表示打开宿主诊断入口。
pub fn diagnostic_banner(id: &str, plugin: &str, message: &str) -> HostCommand {
    host_alert(id, diagnostic_views(plugin, message))
}

/// 试发沿用插件的 Channel 和 Arbiter 策略，不复用业务 Alert 的身份或回调。
pub fn preview_alert(plugin: &str, channel: &str, response: PreviewResponse) -> HostCommand {
    let revision = next_revision();
    let id = AlertId::new(plugin, &format!("{PREVIEW_ALERT_PREFIX}{revision}"));
    let mut snapshot = AlertSnapshot::new(id, response.views);
    snapshot.channel = channel.into();
    snapshot.revision = revision;
    snapshot.accent = response.accent;
    HostCommand::Alert(Box::new(snapshot))
}

fn diagnostic_views(plugin: &str, message: &str) -> ExpandedViews {
    let mut button = View::button(View::text("查看与处理", TextStyle::Label)).key(plugin);
    button.common.frame.width = Width::Fill;
    ExpandedViews {
        center: Some(View::text(message, TextStyle::Label)),
        bottom: Some(button),
        ..Default::default()
    }
}

fn banner_snapshot(id: &str, expanded: ExpandedViews) -> Box<AlertSnapshot> {
    let views = ActivityViews {
        expanded,
        ..Default::default()
    };
    let mut snapshot = AlertSnapshot::new(AlertId::new(HOST_ALERT_CHANNEL, id), views);
    snapshot.channel = HOST_ALERT_CHANNEL.into();
    Box::new(snapshot)
}

pub(crate) fn event(manual: bool) -> windows::core::Result<OwnedHandle> {
    // SAFETY: The event is unnamed and returned owned. OwnedHandle closes it exactly once.
    unsafe {
        Ok(OwnedHandle::from_raw_handle(
            CreateEventW(None, manual, false, None)?.0,
        ))
    }
}

pub(crate) fn signal(event: &OwnedHandle) {
    // SAFETY: The borrowed event is live for the duration of SetEvent.
    unsafe { SetEvent(HANDLE(event.as_raw_handle())) }.expect("owned event is valid");
}

/// Round up so that a sub-millisecond timer does not spin. INFINITE is reserved for idle.
pub(crate) fn wait_ms(duration: Duration) -> u32 {
    duration
        .as_nanos()
        .div_ceil(1_000_000)
        .min(u128::from(INFINITE - 1)) as u32
}

// 每代每个在途 Alert 只有一个槽。只有插件发布才能建槽，回执只能把当前版本转为终态。
enum AlertSlot {
    Live { revision: u64 },
    Ended { order: u64 },
}

struct EditorSlot {
    document: (Key, u64),
    missed_step: Option<Arc<str>>,
}

#[derive(Default)]
struct Incoming {
    queue: VecDeque<(u64, PluginEvent)>,
    // 正文与偏好输入互不挤占。历史提交有上限，每个在途编辑框仍能交付最后一份全文。
    editors: HashMap<ActivityId, EditorSlot>,
    edits: VecDeque<(u64, TextEdit)>,
    next_order: u64,
    alerts: HashMap<AlertId, AlertSlot>,
    ended: VecDeque<(u64, AlertId, u64, AlertEndReason)>,
    // 直达候选与旧发布可同时在途，但只有当前可见的一个需要展开和布局通知。
    transients: Vec<ActivityId>,
    transient_ends: VecDeque<(ActivityId, bool)>,
    transient_expand: Option<(u64, ActivityId)>,
    transient_layout: Option<(u64, ActivityId, Size)>,
    positioning: Option<(u64, Arc<[island_core::stage::PositionTarget]>)>,
    executing_preview: Weak<PreviewSlot>,
    closed: bool,
    selected: Option<Arc<PageSlot>>,
    capabilities: PrefsCapabilities,
    initialized: bool,
}

impl Incoming {
    fn is_empty(&self) -> bool {
        self.queue.is_empty()
            && self.edits.is_empty()
            && self.ended.is_empty()
            && self.transient_ends.is_empty()
            && self.transient_expand.is_none()
            && self.transient_layout.is_none()
            && self.positioning.is_none()
    }

    fn forget_transient(&mut self, id: &ActivityId) -> bool {
        self.transient_expand.take_if(|(_, a)| a == id);
        self.transient_layout.take_if(|(_, a, _)| a == id);
        let Some(i) = self.transients.iter().position(|a| a == id) else {
            return false;
        };
        self.transients.swap_remove(i);
        self.forget_editor(id);
        true
    }

    fn forget_editor(&mut self, id: &ActivityId) {
        // 切换文档或撤回时一并清掉待处理的草稿和确认。
        if self.editors.remove(id).is_some() {
            self.edits.retain(|(_, edit)| &edit.id != id);
        }
    }

    // 迟到或已被覆盖的通知不入队，也不唤醒插件。
    fn enqueue_edit(&mut self, edit: TextEdit) -> bool {
        use EditorEvent::*;

        let Some(slot) = self.editors.get_mut(&edit.id) else {
            return false;
        };
        if !matches!(&edit.node, NodeId::Stable(Identity::Key(node)) if *node == slot.document.0)
            || edit.path.generation != slot.document.1
        {
            return false;
        }
        // 上下键缺一步就不能确认旧选项。Change 和 Blur 可不订阅，须按实际草稿核对。
        if edit.kind == Submit && slot.missed_step.take().as_ref() == Some(&edit.text) {
            return false;
        }
        if matches!(edit.kind, Change | Focus | Cancel | Blur) {
            slot.missed_step = None;
        }
        // 只合并相邻的同类快照，不能跨过按钮、焦点交接或显式确认。
        if matches!(edit.kind, Change | SelectionChange | Commit)
            && self.edits.back().is_some_and(|(last, old)| {
                *last + 1 == self.next_order && old.id == edit.id && old.kind == edit.kind
            })
        {
            self.edits.pop_back();
        } else if self.edits.len() >= CAPACITY {
            let transient = |kind| matches!(kind, SelectionChange | Focus);
            if let Some(i) = self.edits.iter().position(|(_, e)| transient(e.kind)) {
                self.edits.remove(i);
            } else if matches!(edit.kind, Previous | Next) {
                slot.missed_step = Some(edit.text);
                return false;
            } else if transient(edit.kind) {
                return false;
            } else if let Some(group) = self.superseded_edit(&edit.id, edit.kind) {
                // 同一序号区间中只撤销依赖该文档旧版本的动作，不影响后续版本。
                self.edits
                    .retain(|(at, old)| !group.contains(at) || old.id != edit.id);
                self.queue.retain(|(at, event)| match event {
                    PluginEvent::Click { owner, .. }
                    | PluginEvent::ButtonHold { owner, .. }
                    | PluginEvent::SliderCommit { owner, .. } => {
                        !group.contains(at)
                            || !matches!(owner, Owner::Activity(id) if id == &edit.id)
                    }
                    _ => true,
                });
            }
        }
        self.edits.push_back((self.next_order, edit));
        true
    }

    // 聚焦和选区已优先淘汰。按结束编辑时的通知顺序倒查，缺少订阅时仍视作同一组。
    // 只有整组各自都有更新值才能淘汰，不能让确认越过它所依赖的提交。
    fn superseded_edit(&self, id: &ActivityId, mut next: EditorEvent) -> Option<Range<u64>> {
        use EditorEvent::*;

        let mut group = self.next_order..self.next_order;
        let mut kinds = next.bit();
        let mut newer = 0;
        for (at, old) in self.edits.iter().rev() {
            if &old.id != id {
                continue;
            }
            // 不淘汰已接收的步进及其前置草稿。步进本身受 CAPACITY 限制。
            if matches!(old.kind, Previous | Next) {
                break;
            }
            if !matches!(
                (old.kind, next),
                (Change, Commit | Submit | Cancel | Blur)
                    | (Commit, Submit | Blur)
                    | (Submit | Cancel, Blur)
            ) {
                if kinds & !newer == 0 {
                    return Some(group);
                }
                newer |= kinds;
                kinds = 0;
                group.end = group.start;
            }
            group.start = *at;
            kinds |= old.kind.bit();
            next = old.kind;
        }
        (kinds & !newer == 0).then_some(group)
    }

    fn pop(&mut self) -> Option<PluginEvent> {
        if let Some((revision, context)) = self.positioning.take() {
            return Some(PluginEvent::PositionContext(revision, context));
        }
        // 空队列用尚未分配的下一序号，排在所有待处理事件之后。
        let ordinary = self.queue.front().map_or(self.next_order, |e| e.0);
        let edit = self.edits.front().map_or(self.next_order, |e| e.0);
        let ended = self.ended.front().map_or(self.next_order, |e| e.0);
        let layout = self
            .transient_layout
            .as_ref()
            .map_or(self.next_order, |e| e.0);
        // 先撤销已关闭的 Transient，避免积压的异步结果继续发送用户内容。
        if let Some((id, replaced)) = self.transient_ends.pop_front() {
            return Some(if replaced {
                PluginEvent::TransientReplaced(id)
            } else {
                PluginEvent::TransientEnded(id)
            });
        }
        if let Some((_, id)) = self
            .transient_expand
            .take_if(|(first, _)| *first < ordinary.min(edit).min(ended).min(layout))
        {
            return Some(PluginEvent::TransientExpanded(id));
        }
        if layout < ordinary.min(edit).min(ended) {
            return self
                .transient_layout
                .take()
                .map(|(_, id, size)| PluginEvent::TransientLayout(id, size));
        }
        // 共用投递序号，确保按钮点击先于同一次操作产生的 Alert 结局。
        if ended < ordinary.min(edit) {
            let (_, id, revision, reason) = self.ended.pop_front().expect("已检查队首");
            self.alerts.remove(&id);
            return Some(PluginEvent::AlertEnded(id, revision, reason));
        }
        if edit < ordinary {
            return self
                .edits
                .pop_front()
                .map(|(_, e)| PluginEvent::TextEditor(e));
        }
        self.queue.pop_front().map(|(_, event)| event)
    }
}

pub(crate) struct Inbox {
    pending: Mutex<Incoming>,
    wake: OwnedHandle,
}

impl Inbox {
    pub fn new() -> windows::core::Result<Self> {
        Ok(Self {
            pending: Mutex::default(),
            wake: event(false)?,
        })
    }

    pub fn handle(&self) -> HANDLE {
        HANDLE(self.wake.as_raw_handle())
    }

    fn track_alert(&self, id: &AlertId, revision: Option<u64>) {
        let mut inbox = self.pending.lock().expect("inbox lock");
        if inbox.closed {
            return;
        }
        // 同名重发、更新或主动 dismiss 都撤销旧版本尚未消费的结局。
        let previous = match revision {
            Some(revision) => inbox
                .alerts
                .insert(id.clone(), AlertSlot::Live { revision }),
            None => inbox.alerts.remove(id),
        };
        if let Some(AlertSlot::Ended { order }) = previous {
            let index = inbox
                .ended
                .binary_search_by_key(&order, |e| e.0)
                .expect("终态与队列一一对应");
            inbox.ended.remove(index);
        }
        // 在发布线程按在途数量预留空间；桌面投递结局只追加，不分配树节点或扩容。
        if inbox.alerts.len() > inbox.ended.capacity() {
            let additional = inbox.alerts.len() - inbox.ended.len();
            inbox.ended.reserve(additional);
        }
    }

    fn track_transient(&self, id: &ActivityId, publish: bool) {
        let mut inbox = self.pending.lock().expect("inbox lock");
        if inbox.closed {
            return;
        }
        if publish {
            inbox.transients.push(id.clone());
            // 每个在途请求至多一个结局，在发布线程预留回执空间。
            let count = inbox.transients.len();
            inbox.transient_ends.reserve(count);
        } else {
            inbox.forget_transient(id);
            inbox.transient_ends.retain(|(a, _)| a != id);
        }
    }

    fn track_editor(&self, id: &ActivityId, document: Option<(Key, u64)>) {
        let mut inbox = self.pending.lock().expect("inbox lock");
        if inbox.closed || inbox.editors.get(id).map(|s| &s.document) == document.as_ref()
            // 关闭回执可能在异步更新前抵达，不能重新登记已结束的输入框。
            || id.id.starts_with(TRANSIENT_PREFIX) && !inbox.transients.contains(id)
        {
            return;
        }
        inbox.forget_editor(id);
        if let Some(document) = document {
            inbox.editors.insert(
                id.clone(),
                EditorSlot {
                    document,
                    missed_step: None,
                },
            );
        }
    }

    pub fn push(&self, event: PluginEvent) -> bool {
        // Lifecycle changes must revoke the corresponding output slot atomically.
        if let PluginEvent::PrefsClose(id) = event {
            return self.close_prefs(id);
        }
        if let PluginEvent::PrefsOpen(id) = event {
            // open_prefs already queued the open for this opaque session id.
            return self.selected(id).is_some();
        }
        if let PluginEvent::PrefsAction(id, action) = event {
            return self.prefs_action(id, action);
        }
        let mut inbox = self.pending.lock().expect("inbox lock");
        self.enqueue(&mut inbox, event)
    }

    pub fn capabilities(&self) -> PrefsCapabilities {
        self.pending.lock().expect("inbox lock").capabilities
    }

    pub fn initialized(&self) {
        self.pending.lock().expect("inbox lock").initialized = true;
    }

    pub fn lacks_preview(&self) -> bool {
        let inbox = self.pending.lock().expect("inbox lock");
        inbox.initialized && !inbox.capabilities.preview
    }

    pub fn register_prefs(&self, preferences: bool, preview: bool) {
        let mut inbox = self.pending.lock().expect("inbox lock");
        inbox.capabilities.preferences |= preferences;
        inbox.capabilities.preview |= preview;
    }

    pub fn open_prefs(&self, slot: Arc<PageSlot>) -> bool {
        let mut inbox = self.pending.lock().expect("inbox lock");
        if inbox.closed {
            return false;
        }
        let id = slot.id;
        if let Some(old) = inbox.selected.replace(slot) {
            old.publish(PrefsUpdate::Closed);
        }
        self.enqueue(&mut inbox, PluginEvent::PrefsOpen(id))
    }

    pub fn selected(&self, id: PrefsSessionId) -> Option<Arc<PageSlot>> {
        self.pending
            .lock()
            .expect("inbox lock")
            .selected
            .as_ref()
            .filter(|slot| slot.id == id)
            .cloned()
    }

    pub fn close_prefs(&self, id: PrefsSessionId) -> bool {
        let mut inbox = self.pending.lock().expect("inbox lock");
        self.revoke(&mut inbox, id)
    }

    fn revoke(&self, inbox: &mut Incoming, id: PrefsSessionId) -> bool {
        if let Some(slot) = inbox.selected.take_if(|slot| slot.id == id) {
            slot.publish(PrefsUpdate::Closed);
            return self.enqueue(inbox, PluginEvent::PrefsClose(id));
        }
        false
    }

    pub fn reject_input(&self, id: PrefsSessionId, reason: String) {
        let mut inbox = self.pending.lock().expect("inbox lock");
        // 与入队共用锁。保留有效页面和其他事件，撤销可能用旧草稿保存的后续动作。
        let before = inbox.queue.len();
        inbox
            .queue
            .retain(|(_, e)| !matches!(e, PluginEvent::PrefsAction(s, _) if *s == id));
        if let Some(slot) = inbox.selected.as_ref().filter(|s| s.id == id) {
            // 仅结算被移除的动作；当前动作要等错误发布后才能结束。
            slot.finish_actions(before - inbox.queue.len());
            slot.publish(PrefsUpdate::InputFailed(reason));
        }
    }

    pub fn prefs_action(
        &self,
        id: PrefsSessionId,
        action: island_core::prefs::PrefsActionEvent,
    ) -> bool {
        let mut inbox = self.pending.lock().expect("inbox lock");
        // 分别给 Settings、通知变化、HTTP 回执、会话切换和一个可替换的普通事件留位。
        // 连偏好动作本身也积压到上限时撤销整份草稿，禁止保存越过被拒绝的输入。
        const MAX_ACTIONS: usize = CAPACITY - 5;
        if inbox.queue.len() >= MAX_ACTIONS
            && inbox
                .queue
                .iter()
                .filter(|(_, e)| matches!(e, PluginEvent::PrefsAction(..)))
                .count()
                >= MAX_ACTIONS
        {
            self.revoke(&mut inbox, id);
            return false;
        }
        // 持锁期间 selected 保证收件箱未关闭，计数成功后入队不会再被拒绝。
        inbox
            .selected
            .as_ref()
            .is_some_and(|slot| slot.id == id && slot.begin_action())
            && self.enqueue(&mut inbox, PluginEvent::PrefsAction(id, action))
    }

    fn enqueue(&self, inbox: &mut Incoming, event: PluginEvent) -> bool {
        if inbox.closed {
            return false;
        }
        let empty = inbox.is_empty();
        let order = inbox.next_order;
        if let PluginEvent::AlertEnded(id, revision, reason) = event {
            if let Some(slot) = inbox.alerts.get_mut(&id)
                && matches!(slot, AlertSlot::Live { revision: current } if *current == revision)
            {
                *slot = AlertSlot::Ended { order };
                debug_assert!(inbox.ended.len() < inbox.ended.capacity());
                inbox.ended.push_back((order, id, revision, reason));
            } else {
                // 路由仍有效，迟到或重复的回执不入队，也不唤醒插件。
                return true;
            }
        } else if let PluginEvent::PositionContext(revision, context) = event {
            // 全桌面只保留一份快照，独立槽保证最后的解锁通知不会被普通事件挤掉。
            inbox.positioning = Some((revision, context));
        } else if let PluginEvent::TransientLayout(id, size) = event {
            if !inbox.transients.contains(&id) {
                return true;
            }
            // 只更新尺寸，保留首次布局在展开回调之前的投递顺序。
            if let Some((_, current, pending)) = &mut inbox.transient_layout
                && *current == id
            {
                *pending = size;
                return true;
            }
            inbox.transient_layout = Some((order, id, size));
        } else if let PluginEvent::TransientExpanded(id) = event {
            if !inbox.transients.contains(&id) || inbox.transient_expand.is_some() {
                return true;
            }
            inbox.transient_expand = Some((order, id));
        } else if let PluginEvent::TransientEnded(id) | PluginEvent::TransientReplaced(id) = &event
        {
            if !inbox.forget_transient(id) {
                return true;
            }
            inbox.transient_ends.push_back((
                id.clone(),
                matches!(event, PluginEvent::TransientReplaced(_)),
            ));
        } else if let PluginEvent::TextEditor(edit) = event {
            if !inbox.enqueue_edit(edit) {
                return true;
            }
        } else {
            Self::enqueue_ordinary(&mut inbox.queue, order, event);
        }
        inbox.next_order = order.checked_add(1).expect("exhausted all inbox positions");
        if empty {
            signal(&self.wake);
        }
        true
    }

    fn enqueue_ordinary(queue: &mut VecDeque<(u64, PluginEvent)>, order: u64, event: PluginEvent) {
        if matches!(
            event,
            PluginEvent::PrefsOpen(_) | PluginEvent::PrefsClose(_)
        ) {
            // Only the final selection can mount. Release payloads targeting a revoked page,
            // keeping a single non-evictable lifecycle event even under a stalled VM.
            queue.retain(|(_, event)| {
                !matches!(
                    event,
                    PluginEvent::PrefsOpen(_)
                        | PluginEvent::PrefsClose(_)
                        | PluginEvent::PrefsAction(..)
                )
            });
        }
        let previous = match &event {
            // 每次按压只保留一条待处理连发，不合并首次长按，也不借用上次按压的投递位置。
            PluginEvent::ButtonHold { repeat: Some(token), .. } => queue.iter().position(|(_, e)| {
                matches!(e, PluginEvent::ButtonHold { repeat: Some(other), .. } if other == token)
            }),
            // 快速翻页只保留同一发布、同一代分页器的最新目标页。
            PluginEvent::PageChanged(page) => queue.iter().position(|(_, e)| {
                matches!(e, PluginEvent::PageChanged(old)
                    if old.id == page.id && old.node == page.node && old.path == page.path)
            }),
            // 慢插件只保留同一画布的最新悬停坐标（含移出 nil）。
            PluginEvent::CanvasHover(hover) => queue.iter().position(|(_, e)| {
                matches!(e, PluginEvent::CanvasHover(old)
                    if old.owner == hover.owner
                        && old.node == hover.node
                        && match &hover.node {
                            NodeId::Path(_) => old.path == hover.path,
                            NodeId::Stable(_) => old.path.same_scope(&hover.path),
                        })
            }),
            PluginEvent::Presentation(id, _) => queue
                .iter()
                .position(|(_, e)| matches!(e, PluginEvent::Presentation(other, _) if other == id)),
            PluginEvent::Settings(_) => queue
                .iter()
                .position(|(_, e)| matches!(e, PluginEvent::Settings(_))),
            PluginEvent::Notifications => queue
                .iter()
                .position(|(_, e)| matches!(e, PluginEvent::Notifications)),
            PluginEvent::HttpReady => queue
                .iter()
                .position(|(_, e)| matches!(e, PluginEvent::HttpReady)),
            _ => None,
        };
        if let Some(index) = previous {
            // 合并保留最新投递序号，不能借被覆盖事件的位置越过 Alert 结束回执。
            queue.remove(index);
        } else if queue.len() == CAPACITY {
            // 呈现只在变化时通知。优先淘汰其他普通事件，避免插件隐藏后仍按展开状态采样。
            // 若可替换槽全部是呈现通知，仍淘汰最早的一条，保持容量和偏好动作的留位。
            let index = queue
                .iter()
                .position(|(_, e)| {
                    !matches!(
                        e,
                        PluginEvent::Settings(_)
                            | PluginEvent::Presentation(..)
                            | PluginEvent::Notifications
                            | PluginEvent::HttpReady
                            | PluginEvent::PrefsOpen(_)
                            | PluginEvent::PrefsClose(_)
                            | PluginEvent::PrefsAction(..)
                    )
                })
                .or_else(|| {
                    queue
                        .iter()
                        .position(|(_, e)| matches!(e, PluginEvent::Presentation(..)))
                })
                .expect("队列为可替换事件保留了一个位置");
            if let Some((_, PluginEvent::Preview(job))) = queue.remove(index) {
                job.complete(Err(PreviewUnavailable::Failed(INBOX_FULL.into())));
            }
        }
        queue.push_back((order, event));
    }

    pub fn unload(&self) {
        let mut inbox = self.pending.lock().expect("inbox lock");
        if inbox.closed {
            return;
        }
        inbox.closed = true;
        inbox.editors.clear();
        inbox.edits.clear();
        inbox.transients.clear();
        inbox.transient_ends.clear();
        inbox.transient_expand = None;
        inbox.transient_layout = None;
        inbox.positioning = None;
        if let Some(slot) = inbox.selected.take() {
            slot.publish(PrefsUpdate::Closed);
        }
        let queued = std::mem::replace(&mut inbox.queue, [(0, PluginEvent::Unload)].into());
        let alerts = std::mem::take(&mut inbox.alerts);
        let ended = std::mem::take(&mut inbox.ended);
        let executing = std::mem::take(&mut inbox.executing_preview);
        signal(&self.wake);
        drop(inbox);
        drop((alerts, ended));

        if let Some(reply) = executing.upgrade() {
            reply.complete(Err(PreviewUnavailable::NotRunning));
        }
        for (_, event) in queued {
            if let PluginEvent::Preview(job) = event {
                job.complete(Err(PreviewUnavailable::NotRunning));
            }
        }
    }

    pub fn pop(&self) -> Option<PluginEvent> {
        let mut inbox = self.pending.lock().expect("inbox lock");
        let event = inbox.pop()?;
        // The single VM thread can still be inside this callback when the generation retires.
        inbox.executing_preview = match &event {
            PluginEvent::Preview(job) => job.reply.clone(),
            _ => Weak::new(),
        };
        Some(event)
    }

    pub fn batch_len(&self) -> usize {
        // 终态也计入每轮预算，剩余工作由 finish_batch 继续唤醒。
        let inbox = self.pending.lock().expect("inbox lock");
        (inbox.queue.len()
            + usize::from(inbox.positioning.is_some())
            + inbox.edits.len()
            + inbox.ended.len()
            + inbox.transient_ends.len()
            + usize::from(inbox.transient_expand.is_some())
            + usize::from(inbox.transient_layout.is_some()))
        .min(CAPACITY)
    }

    pub fn finish_batch(&self) {
        let mut inbox = self.pending.lock().expect("inbox lock");
        inbox.executing_preview = Weak::new();
        if inbox.is_empty() {
            // SAFETY: A different ready handle can win the wait while the inbox event
            // is also signaled. Clear that consumed signal under the producers' lock.
            unsafe { ResetEvent(self.handle()) }.expect("owned event is valid");
        } else {
            signal(&self.wake);
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Subject {
    Activity(ActivityId),
    Transient(ActivityId),
    Alert(AlertId),
}

impl Subject {
    fn of(command: &HostCommand) -> Self {
        match command {
            HostCommand::Upsert(s) => Self::Activity(s.id.clone()),
            HostCommand::Transient(s) | HostCommand::UpdateTransient(s) => {
                Self::Transient(s.id.clone())
            }
            HostCommand::End(id) if id.id.starts_with(TRANSIENT_PREFIX) => {
                Self::Transient(id.clone())
            }
            HostCommand::End(id) => Self::Activity(id.clone()),
            HostCommand::Alert(s) => Self::Alert(s.id.clone()),
            HostCommand::Dismiss(id) => Self::Alert(id.clone()),
        }
    }

    fn is_host(&self) -> bool {
        matches!(self, Self::Alert(id) if &*id.plugin == HOST_ALERT_CHANNEL)
    }

    fn end(self) -> HostCommand {
        match self {
            Self::Activity(id) | Self::Transient(id) => HostCommand::End(id),
            Self::Alert(id) => HostCommand::Dismiss(id),
        }
    }
}

struct WatchdogBanners {
    generation: u64,
    episodes: Range<u64>,
    // Identical snapshots apart from the Alert id. Keep the last one ready to move.
    last: Box<AlertSnapshot>,
}

fn watchdog_id(generation: u64, episode: u64) -> String {
    format!("watchdog/{generation}/{episode}")
}

struct Pending {
    generation: u64,
    command: HostCommand,
    dismiss_first: bool,
}

struct Expansion {
    id: ActivityId,
    generation: u64,
    serial: u64,
    lifetime: PublicationLifetime,
    command: bool,
}

struct ThemeCandidate {
    state: Arc<GenerationState>,
    epoch: u64,
    order: u64,
    theme: Arc<Theme>,
}

impl ThemeCandidate {
    fn current(&self) -> bool {
        // 看门狗的撤销可能还在排队；切换选择也不能复用已超时的快照。
        self.state.is_active() && self.state.theme_epoch() == Some(self.epoch)
    }
}

#[derive(Default)]
struct Outgoing {
    closed: bool,
    // 每个插件只保留最新的代次声明；全岛只有最后一次操作可请求展开。
    commands: VecDeque<Input>,
    position_owner: Option<u64>,
    theme_choice: ThemeChoice,
    theme_owner: Option<u64>,
    themes: HashMap<u64, ThemeCandidate>,
    command_batch: Option<usize>,
    expansion: Option<Expansion>,
    // Only the lifecycle coordinator writes here. Policies and retirement must
    // reach the Stage before the first snapshot from a successor.
    controls: VecDeque<Input>,
    // One diagnostic slot per live generation, revoked on retirement. A stalled UI
    // can fill all snapshot slots without blocking the shared watchdog or losing a banner.
    watchdog: VecDeque<WatchdogBanners>,
    order: VecDeque<Subject>,
    pending: HashMap<Subject, Pending>,
    // Track only delivered snapshots, with the last revision for Alerts.
    published: HashMap<u64, HashMap<Subject, u64>>,
    retiring: VecDeque<hash_map::IntoKeys<Subject, u64>>,
}

impl Outgoing {
    fn accepts_theme(&self, plugin: &str) -> bool {
        match &self.theme_choice {
            ThemeChoice::Auto => true,
            ThemeChoice::Builtin => false,
            ThemeChoice::Plugin(id) => id.as_ref() == plugin,
        }
    }

    fn apply_theme(&mut self, state: &Arc<GenerationState>, epoch: u64, theme: Arc<Theme>) {
        let generation = state.handle;
        let previous = self.themes.insert(
            generation,
            ThemeCandidate {
                state: state.clone(),
                epoch,
                order: next_revision(),
                theme,
            },
        );
        let owner = self.theme_owner;
        if self.accepts_theme(&state.plugin) {
            self.publish_theme(Some(generation));
        }
        // 偏好窗口只需要候选列表和当前提供者，不随同一插件刷新材质。
        if owner != self.theme_owner || previous.is_none_or(|p| p.epoch != epoch) {
            state.diagnostics.changed();
        }
    }

    fn withdraw_theme(&mut self, generation: u64, epoch: u64) -> bool {
        // 看门狗异步投递，旧超时不能清掉同代回到消息泵后新提交的主题。
        let hash_map::Entry::Occupied(entry) = self.themes.entry(generation) else {
            return false;
        };
        if entry.get().epoch > epoch {
            return false;
        }
        let candidate = entry.remove();
        if self.theme_owner == Some(generation) {
            // 当前提供者失效时恢复内置，旧候选只供用户主动切换。
            self.publish_theme(None);
        }
        candidate.state.diagnostics.changed();
        true
    }

    fn publish_theme(&mut self, owner: Option<u64>) {
        self.theme_owner = owner;
        let theme = owner.map(|g| self.themes[&g].theme.clone());
        if let Some(slot) = self
            .commands
            .iter_mut()
            .find(|i| matches!(i, Input::Theme(_)))
        {
            *slot = Input::Theme(theme);
        } else {
            self.commands.push_back(Input::Theme(theme));
        }
    }

    fn release_positions(&mut self, generation: u64) {
        if self.position_owner == Some(generation) {
            self.position_owner = None;
            self.commands.retain(|i| {
                !matches!(
                    i,
                    Input::PositionProvider(_) | Input::TemporaryPositions { .. }
                )
            });
            self.command_batch = None;
            self.commands.push_back(Input::PositionProvider(None));
        }
    }

    fn is_empty(&self) -> bool {
        self.controls.is_empty()
            && self.commands.is_empty()
            && self.expansion.is_none()
            && self.order.is_empty()
            && self.retiring.is_empty()
            && self.watchdog.is_empty()
    }

    fn discard_generation(&mut self, generation: u64, keep_host_alert: bool) {
        self.withdraw_theme(generation, u64::MAX);
        self.release_positions(generation);
        self.expansion.take_if(|e| e.generation == generation);
        self.watchdog.retain(|b| b.generation != generation);
        self.order.retain(|key| {
            if !(keep_host_alert && key.is_host())
                && self
                    .pending
                    .get(key)
                    .is_some_and(|p| p.generation == generation)
            {
                self.pending.remove(key);
                false
            } else {
                true
            }
        });
    }

    fn expansion(&mut self) -> Option<Input> {
        let id = &self.expansion.as_ref()?.id;
        // 同一次回调可能刚刚创建或更新目标，先送达它的快照。
        if self.pending.contains_key(&Subject::Activity(id.clone())) {
            return None;
        }
        let e = self.expansion.take()?;
        Some(if e.command {
            Input::ExpandCommand(e.id, e.generation, e.serial, e.lifetime)
        } else {
            Input::ExpandActivity(e.id, e.serial, e.lifetime)
        })
    }

    fn queue_commands(&mut self, plugin: &str, generation: u64, targets: Arc<CommandTargets>) {
        // 原位合并，不能让反复增删活动的插件凭 ID 排序一直抢在其他插件之前。
        for input in &mut self.commands {
            if let Input::Commands(id, g, commands) = input
                && id.as_ref() == plugin
            {
                *g = generation;
                *commands = targets;
                return;
            }
        }
        self.commands
            .push_back(Input::Commands(plugin.into(), generation, targets));
    }

    fn queue_snapshot(
        &mut self,
        key: Subject,
        generation: u64,
        command: HostCommand,
    ) -> Option<Pending> {
        // 同 ID 撤回后立即重发仍只占一格，但不能把新提醒合并成旧提醒的更新。
        let dismiss_first = matches!(command, HostCommand::Alert(_))
            && self
                .pending
                .get(&key)
                .is_some_and(|p| p.dismiss_first || matches!(p.command, HostCommand::Dismiss(_)));
        let previous = self.pending.insert(
            key.clone(),
            Pending {
                generation,
                command,
                dismiss_first,
            },
        );
        if previous.is_none() {
            self.order.push_back(key);
        }
        previous
    }

    fn next_input(&mut self) -> Option<Input> {
        if let Some(control) = self.controls.pop_front() {
            // 换代后，先同步已排队的撤销，再投递新代快照。
            self.command_batch = None;
            return Some(control);
        }
        // 每轮只处理开始时已有的目录，期间新增的排到快照、撤回和看门狗之后。
        let remaining = self.command_batch.get_or_insert(self.commands.len());
        if *remaining > 0 {
            *remaining -= 1;
            return self.commands.pop_front();
        }
        self.command_batch = None;
        self.expansion()
            .or_else(|| self.pop().map(Input::Command))
            .or_else(|| self.commands.pop_front())
    }

    fn pop(&mut self) -> Option<HostCommand> {
        if let Some(mut banners) = self.watchdog.pop_front() {
            let episode = banners.episodes.next().expect("nonempty watchdog slot");
            let mut snapshot = if banners.episodes.is_empty() {
                banners.last
            } else {
                let mut snapshot = banners.last.clone();
                snapshot.id.id = watchdog_id(banners.generation, episode).into();
                self.watchdog.push_back(banners);
                snapshot
            };
            snapshot.revision = next_revision();
            return Some(HostCommand::Alert(snapshot));
        }
        if let Some(owners) = self.retiring.front_mut() {
            let command = owners.next().expect("nonempty retirement").end();
            if owners.len() == 0 {
                self.retiring.pop_front();
            }
            return Some(command);
        }
        let key = self.order.pop_front()?;
        let mut pending = self
            .pending
            .remove(&key)
            .expect("one command per queued id");
        if !key.is_host() {
            let ids = self.published.entry(pending.generation).or_default();
            // 仅已送达的旧提醒需要先停播、撤回；新快照仍留在队首。
            if pending.dismiss_first && ids.remove(&key).is_some() {
                pending.dismiss_first = false;
                self.order.push_front(key.clone());
                self.pending.insert(key.clone(), pending);
                return Some(key.end());
            }
            match &pending.command {
                HostCommand::Upsert(_) | HostCommand::Transient(_) => {
                    ids.insert(key, 0);
                }
                HostCommand::UpdateTransient(_) => {}
                HostCommand::Alert(snapshot) => {
                    ids.insert(key, snapshot.revision);
                }
                _ => {
                    ids.remove(&key);
                }
            }
        }
        Some(pending.command)
    }
}

pub(crate) struct Outbox {
    queue: Mutex<Outgoing>,
    space: Condvar,
    ready: OwnedHandle,
}

impl Outbox {
    pub fn new() -> windows::core::Result<Self> {
        Ok(Self {
            queue: Mutex::default(),
            space: Condvar::new(),
            ready: event(true)?,
        })
    }

    pub fn sender(self: &Arc<Self>, state: Arc<GenerationState>) -> Sender {
        Sender {
            out: Arc::downgrade(self),
            state,
            commands: false,
            retired: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn handle(&self) -> BorrowedHandle<'_> {
        self.ready.as_handle()
    }

    pub fn close(&self) {
        self.queue.lock().expect("outbox lock").closed = true;
        signal(&self.ready);
        self.space.notify_all();
    }

    pub(crate) fn select_theme(&self, choice: &ThemeChoice) {
        let mut q = self.queue.lock().expect("outbox lock");
        // 普通重扫不重新选主，保留自动模式撤销后恢复内置的语义。
        if q.closed || q.theme_choice == *choice {
            return;
        }
        q.theme_choice = choice.clone();
        let owner = q
            .themes
            .values()
            .filter(|c| q.accepts_theme(&c.state.plugin) && c.current())
            .max_by_key(|c| c.order)
            .map(|c| c.state.handle);
        if owner != q.theme_owner {
            q.publish_theme(owner);
            signal(&self.ready);
        }
    }

    pub fn control(&self, input: Input) {
        let q = self.queue.lock().expect("outbox lock");
        let mut q = self
            .space
            .wait_while(q, |q| !q.closed && q.controls.len() == CAPACITY)
            .expect("outbox lock");
        if !q.closed {
            let empty = q.is_empty();
            q.controls.push_back(input);
            if empty {
                signal(&self.ready);
            }
        }
    }

    pub fn forward(&self, mut send: impl FnMut(Input) -> bool) {
        loop {
            let mut q = self.queue.lock().expect("outbox lock");
            if q.closed {
                break;
            }
            if let Some(input) = q.next_input() {
                self.consumed(&q);
                drop(q);
                if !send(input) {
                    self.close();
                    break;
                }
            } else {
                drop(q);
                // SAFETY: Producers and close signal this owned manual-reset event.
                let result =
                    unsafe { WaitForSingleObject(HANDLE(self.ready.as_raw_handle()), INFINITE) };
                assert_eq!(result, WAIT_OBJECT_0, "owned outbox event");
            }
        }
    }

    fn consumed(&self, q: &Outgoing) {
        if q.is_empty() && !q.closed {
            // SAFETY: The queue lock serializes this reset with every empty-to-ready transition.
            unsafe { ResetEvent(HANDLE(self.ready.as_raw_handle())) }
                .expect("owned event is valid");
        }
        self.space.notify_all();
    }

    pub fn try_recv(&self) -> Option<HostCommand> {
        let mut q = self.queue.lock().expect("outbox lock");
        let command = q.pop()?;
        self.consumed(&q);
        Some(command)
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Option<HostCommand> {
        let start = Instant::now();
        loop {
            if let Some(command) = self.try_recv() {
                return Some(command);
            }
            let left = timeout.checked_sub(start.elapsed())?;
            // SAFETY: ready remains open and signaled while any output is available.
            match unsafe { WaitForSingleObject(HANDLE(self.ready.as_raw_handle()), wait_ms(left)) }
            {
                WAIT_OBJECT_0 | WAIT_TIMEOUT => (),
                _ => unreachable!("waiting on the owned outbox event"),
            }
        }
    }

    pub fn drain(&self) -> Vec<HostCommand> {
        let mut q = self.queue.lock().expect("outbox lock");
        let commands = std::iter::from_fn(|| q.pop()).collect();
        self.consumed(&q);
        commands
    }

    fn ended(&self, generation: u64, key: Subject, revision: u64) {
        if let Some(ids) = self
            .queue
            .lock()
            .expect("outbox lock")
            .published
            .get_mut(&generation)
            && let hash_map::Entry::Occupied(entry) = ids.entry(key)
            && *entry.get() == revision
        {
            entry.remove();
        }
    }
}

#[derive(Clone)]
pub(crate) struct Sender {
    out: Weak<Outbox>,
    pub(crate) state: Arc<GenerationState>,
    pub(crate) commands: bool,
    retired: Arc<AtomicBool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Retirement {
    Unload,
    /// The Stage owns the one-second Activity grace period during generation replacement.
    Reload,
}

impl Sender {
    pub(crate) fn theme_status(&self) -> ThemeStatus {
        let Some(out) = self.out.upgrade() else {
            return ThemeStatus::Unavailable;
        };
        let q = out.queue.lock().expect("outbox lock");
        let generation = self.state.handle;
        let candidate = q.themes.get(&generation);
        if q.closed || !candidate.is_some_and(ThemeCandidate::current) {
            ThemeStatus::Unavailable
        } else if q.theme_owner == Some(generation) {
            ThemeStatus::Active
        } else {
            ThemeStatus::Candidate
        }
    }

    fn edit_theme(&self, edit: impl FnOnce(&mut Outgoing, u64) -> bool) -> bool {
        let Some(out) = self.out.upgrade() else {
            return false;
        };
        let mut q = out.queue.lock().expect("outbox lock");
        let Some(epoch) = self.state.theme_epoch() else {
            return false;
        };
        if !self.commands
            || q.closed
            || self.retired.load(Ordering::Acquire)
            || self.state.abandoned.load(Ordering::Acquire)
        {
            return false;
        }
        let empty = q.is_empty();
        let accepted = edit(&mut q, epoch);
        if empty && !q.is_empty() {
            signal(&out.ready);
        }
        accepted
    }

    pub(crate) fn theme(&self, theme: Option<Arc<Theme>>) -> bool {
        self.edit_theme(|q, epoch| {
            if let Some(theme) = theme {
                q.apply_theme(&self.state, epoch, theme);
                return true;
            }
            // 自动模式沿用原契约：被其他插件替换后，reset 不再拥有撤销权。
            let generation = self.state.handle;
            if q.theme_choice == ThemeChoice::Auto && q.theme_owner != Some(generation) {
                return false;
            }
            q.withdraw_theme(generation, epoch)
        })
    }

    pub(crate) fn theme_uniforms(&self, uniforms: Arc<[[f32; 4]]>) -> bool {
        self.edit_theme(|q, epoch| {
            let generation = self.state.handle;
            let Some(candidate) = q.themes.get_mut(&generation) else {
                return false;
            };
            if candidate.epoch != epoch || candidate.theme.uniforms.len() != uniforms.len() {
                return false;
            }
            if candidate.theme.uniforms == uniforms {
                return true;
            }
            // 保留同一次 apply 的着色器和提交顺序；已送达的快照保持不可变。
            Arc::make_mut(&mut candidate.theme).uniforms = uniforms;
            if q.theme_owner == Some(generation) {
                q.publish_theme(Some(generation));
            }
            true
        })
    }

    pub(crate) fn claim_positions(&self) -> bool {
        let Some(out) = self.out.upgrade() else {
            return false;
        };
        let mut q = out.queue.lock().expect("outbox lock");
        if !self.commands
            || q.closed
            || self.retired.load(Ordering::Acquire)
            || q.position_owner.is_some()
        {
            return false;
        }
        // 复用有界的代次声明批次。新代接管会同时清空旧位置，不必再交付中间的撤销。
        q.position_owner = Some(self.state.handle);
        let provider =
            Input::PositionProvider(Some((self.state.plugin.as_str().into(), self.state.handle)));
        if let Some(slot) = q
            .commands
            .iter_mut()
            .find(|i| matches!(i, Input::PositionProvider(_)))
        {
            *slot = provider;
        } else {
            q.commands.push_back(provider);
        }
        signal(&out.ready);
        true
    }

    pub(crate) fn place_targets(
        &self,
        revision: u64,
        points: Vec<(u64, island_core::geometry::Point)>,
    ) -> bool {
        let Some(out) = self.out.upgrade() else {
            return false;
        };
        let mut q = out.queue.lock().expect("outbox lock");
        let generation = self.state.handle;
        if q.closed || q.position_owner != Some(generation) {
            return false;
        }
        let input = Input::TemporaryPositions {
            generation,
            revision,
            points,
        };
        if let Some(slot) = q
            .commands
            .iter_mut()
            .find(|i| matches!(i, Input::TemporaryPositions { .. }))
        {
            *slot = input;
        } else {
            q.commands.push_back(input);
            signal(&out.ready);
        }
        true
    }

    pub(crate) fn enable_commands(&self, prefix: String, actions: &[crate::PluginCommand]) {
        if self.commands
            && let Some(out) = self.out.upgrade()
        {
            let mut q = out.queue.lock().expect("outbox lock");
            if !q.closed && !self.retired.load(Ordering::Acquire) {
                let mut published = self.state.observations.published();
                published.enable_commands(prefix, actions);
                if !published.commands.is_empty() {
                    q.queue_commands(
                        &self.state.plugin,
                        self.state.handle,
                        published.commands.clone(),
                    );
                    signal(&out.ready);
                    self.state.diagnostics.changed();
                }
            }
        }
    }

    pub(crate) fn lifetime(
        &self,
        target: Weak<()>,
        source: Option<Weak<()>>,
    ) -> PublicationLifetime {
        PublicationLifetime::new(self.retired.clone(), target, source)
    }

    pub(crate) fn expand(&self, id: ActivityId, serial: u64, target: Weak<()>, command: bool) {
        if self.commands
            && let Some(out) = self.out.upgrade()
        {
            let mut q = out.queue.lock().expect("outbox lock");
            if !q.closed
                && !self.retired.load(Ordering::Acquire)
                && q.expansion.as_ref().is_none_or(|last| last.serial < serial)
            {
                q.expansion = Some(Expansion {
                    id,
                    generation: self.state.handle,
                    serial,
                    lifetime: self.lifetime(target, None),
                    command,
                });
                signal(&out.ready);
            }
        }
    }

    pub(crate) fn state(&self) -> Arc<GenerationState> {
        self.state.clone()
    }

    pub(crate) fn post(&self, event: PluginEvent) -> bool {
        if matches!(event, PluginEvent::Unload) {
            self.retire();
            return true;
        }
        match &event {
            PluginEvent::AlertEnded(id, revision, _) => {
                if let Some(out) = self.out.upgrade() {
                    out.ended(self.state.handle, Subject::Alert(id.clone()), *revision);
                }
            }
            PluginEvent::TransientEnded(id) | PluginEvent::TransientReplaced(id) => {
                if let Some(out) = self.out.upgrade() {
                    out.ended(self.state.handle, Subject::Transient(id.clone()), 0);
                }
            }
            _ => {}
        }
        self.state.is_active() && self.state.inbox.push(event)
    }

    /// Each expired interval gets its own Alert, even while the preceding banner is visible.
    pub fn report_watchdog(&self, episodes: Range<u64>) {
        let Some(out) = self.out.upgrade() else {
            return;
        };
        let plugin = &self.state.plugin;
        let handle = self.state.handle;
        let count = episodes.end - episodes.start;
        let last = banner_snapshot(
            &watchdog_id(handle, episodes.end - 1),
            diagnostic_views(plugin, &format!("插件 {plugin} 已有 2 秒未返回消息泵")),
        );
        let mut q = out.queue.lock().expect("outbox lock");
        if q.closed || self.retired.load(Ordering::Acquire) {
            return;
        }
        self.state
            .observations
            .watchdog_hits
            .fetch_add(count, Ordering::Release);
        self.state.history.record(
            Some(handle),
            crate::LogLevel::Warning,
            "插件已有 2 秒未返回消息泵",
        );
        self.state.diagnostics.changed();
        let empty = q.is_empty();
        // 卡死代次不能让临时位置永久占用，也不能在恢复后重新提交旧目标。
        q.release_positions(handle);
        q.withdraw_theme(handle, episodes.end - 1);
        if let Some(banners) = q.watchdog.iter_mut().find(|b| b.generation == handle) {
            debug_assert_eq!(banners.episodes.end, episodes.start);
            banners.episodes.end = episodes.end;
            banners.last = last;
        } else {
            q.watchdog.push_back(WatchdogBanners {
                generation: handle,
                episodes,
                last,
            });
            if empty {
                signal(&out.ready);
            }
        }
        drop(q);
        tracing::warn!(%plugin, handle, count, "plugin did not return to its message pump for two seconds");
    }

    pub fn send(&self, command: HostCommand) {
        let Some(out) = self.out.upgrade() else {
            return;
        };
        let key = Subject::of(&command);
        // 快照交给 Stage 前先登记版本；不持有收件箱锁等待发件箱空位。
        match &command {
            HostCommand::Alert(a) if !key.is_host() => {
                self.state.inbox.track_alert(&a.id, Some(a.revision));
            }
            HostCommand::Dismiss(id) => self.state.inbox.track_alert(id, None),
            HostCommand::Transient(a) | HostCommand::UpdateTransient(a) => {
                if matches!(command, HostCommand::Transient(_)) {
                    self.state.inbox.track_transient(&a.id, true);
                }
                self.state.inbox.track_editor(&a.id, a.editor.clone());
            }
            HostCommand::End(id) if matches!(key, Subject::Transient(_)) => {
                self.state.inbox.track_transient(id, false);
            }
            HostCommand::Upsert(a) => {
                let document = a.views.expanded.bottom.as_ref().and_then(|v| match v.kind {
                    ViewKind::TextEditor { generation, .. } => {
                        Some((v.common.key.clone()?, generation))
                    }
                    _ => None,
                });
                self.state.inbox.track_editor(&a.id, document);
            }
            HostCommand::End(id) => self.state.inbox.track_editor(id, None),
            _ => {}
        }
        // Unload callbacks may still fail and deserve the generation's one host Alert.
        // Once abandoned, even that diagnostic belongs only in the log.
        let writable = |q: &Outgoing| {
            !q.closed
                && if key.is_host() {
                    !self.state.abandoned.load(Ordering::Acquire)
                } else {
                    !self.retired.load(Ordering::Acquire)
                }
        };
        let full = |q: &Outgoing| q.pending.len() == CAPACITY && !q.pending.contains_key(&key);
        let mut q = out.queue.lock().expect("outbox lock");
        if full(&q) {
            q = self.state.waiting_for_space(|| {
                out.space
                    .wait_while(q, |q| writable(q) && full(q))
                    .expect("outbox lock")
            });
        }
        if !writable(&q) {
            return;
        }
        // 未送达的首帧可被更新合并；已关闭的 Transient 不得因异步结果重新出现。
        let command = match command {
            HostCommand::UpdateTransient(snapshot)
                if matches!(
                    q.pending.get(&key).map(|p| &p.command),
                    Some(HostCommand::Transient(_))
                ) =>
            {
                HostCommand::Transient(snapshot)
            }
            HostCommand::UpdateTransient(_)
                if !q
                    .published
                    .get(&self.state.handle)
                    .is_some_and(|ids| ids.contains_key(&key)) =>
            {
                return;
            }
            command => command,
        };
        let empty = q.is_empty();
        if matches!(key, Subject::Activity(_)) {
            let mut published = self.state.observations.published();
            // 单次发布只会增删一个 ID；仅渠道变化时不必重新同步注册。
            let before = published.commands.len();
            if published.update(&command) {
                if before != published.commands.len() {
                    q.queue_commands(
                        &self.state.plugin,
                        self.state.handle,
                        published.commands.clone(),
                    );
                }
                self.state.diagnostics.changed();
            }
        }
        let previous = q.queue_snapshot(key, self.state.handle, command);
        if empty {
            signal(&out.ready);
        }
        drop(q);
        drop(previous);
    }

    pub fn abandon(&self) {
        let Some(out) = self.out.upgrade() else {
            return;
        };
        let mut q = out.queue.lock().expect("outbox lock");
        self.state.abandoned.store(true, Ordering::Release);
        self.state.history.abandoned.fetch_add(1, Ordering::Release);
        self.state.history.record(
            Some(self.state.handle),
            crate::LogLevel::Warning,
            "已放弃未退出的插件旧代线程",
        );
        self.state.diagnostics.changed();
        q.discard_generation(self.state.handle, false);
        if !q.is_empty() {
            signal(&out.ready);
        }
        out.consumed(&q);
    }

    pub fn retire(&self) {
        self.retire_as(Retirement::Unload);
    }

    pub fn retire_as(&self, reason: Retirement) {
        self.transition(reason, []);
    }

    pub(crate) fn transition<const N: usize>(&self, reason: Retirement, controls: [Input; N]) {
        let Some(out) = self.out.upgrade() else {
            self.state.stop();
            return;
        };
        let mut q = out.queue.lock().expect("outbox lock");
        if N != 0 {
            q = out
                .space
                .wait_while(q, |q| !q.closed && q.controls.len() + N > CAPACITY)
                .expect("outbox lock");
            if !q.closed {
                q.controls.extend(controls);
                signal(&out.ready);
            }
        }
        // Queue Configure/Reload (or Unload) and revoke the old output under one
        // lock. Only then can the old VM wake up and enter its unload callbacks.
        if self.retired.swap(true, Ordering::AcqRel) {
            drop(q);
            self.state.stop();
            return;
        }
        let generation = self.state.handle;
        if self.commands && !self.state.observations.published().commands.is_empty() {
            q.queue_commands(&self.state.plugin, generation, Arc::default());
        }
        if let Some(mut ids) = q.published.remove(&generation) {
            if reason == Retirement::Reload {
                // Grace applies to live Activities. Deliver an explicit finish even
                // when the Stage has not drained it before retirement.
                ids.retain(|id, _| {
                    matches!(id, Subject::Alert(_) | Subject::Transient(_))
                        || q.pending.get(id).is_some_and(|p| {
                            p.generation == generation && matches!(p.command, HostCommand::End(_))
                        })
                });
            }
            if !ids.is_empty() {
                q.retiring.push_back(ids.into_keys());
            }
        }
        q.discard_generation(generation, true);
        if !q.is_empty() {
            signal(&out.ready);
        }
        out.consumed(&q);
        drop(q);
        self.state.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme_sender(
        out: &Arc<Outbox>,
        watchdog: &Arc<crate::watchdog::Watchdog>,
        id: &str,
    ) -> Sender {
        let state = GenerationState::register(
            id,
            Default::default(),
            watchdog,
            Arc::default(),
            Arc::default(),
            Arc::default(),
        )
        .unwrap();
        let mut sender = out.sender(state);
        sender.commands = true;
        watchdog.register(sender.clone());
        sender
    }

    #[test]
    fn watchdog_cannot_revoke_a_theme_published_after_recovery() {
        let watchdog = crate::watchdog::Watchdog::start().unwrap();
        let out = Arc::new(Outbox::new().unwrap());
        let sender = theme_sender(&out, &watchdog, "recovered");
        let mut q = out.queue.lock().unwrap();
        q.apply_theme(&sender.state, 0, Default::default());
        q.apply_theme(&sender.state, 1, Default::default());
        assert!(!q.withdraw_theme(sender.state.handle, 0));
        assert!(matches!(q.next_input(), Some(Input::Theme(Some(_)))));
        assert!(q.is_empty());
        drop(q);
        // 模拟消息泵和快照的超时序号不一致，不能把参数接到别的提交上。
        assert!(!sender.theme_uniforms(Arc::default()));
        sender.retire();
        let mut q = out.queue.lock().unwrap();
        assert!(matches!(q.next_input(), Some(Input::Theme(None))));
        assert!(q.themes.is_empty());
        watchdog.close();
    }

    #[test]
    fn uniforms_follow_the_candidate_without_changing_provider_or_apply_order() {
        let watchdog = crate::watchdog::Watchdog::start().unwrap();
        let out = Arc::new(Outbox::new().unwrap());
        let a = theme_sender(&out, &watchdog, "a");
        let b = theme_sender(&out, &watchdog, "b");
        let next = || out.queue.lock().unwrap().next_input();
        let rows = |value: f32| Arc::<[[f32; 4]]>::from([[value; 4]]);
        let original = Arc::new(Theme {
            shader: Some([1, 2, 3].into()),
            radius: Some(7.),
            uniforms: rows(1.),
            ..Default::default()
        });
        assert!(!a.theme_uniforms(rows(2.)));
        assert!(a.theme(Some(original.clone())));
        let other = Arc::new(Theme::default());
        assert!(b.theme(Some(other.clone())));
        assert!(matches!(next(), Some(Input::Theme(Some(t))) if Arc::ptr_eq(&t, &other)));
        assert!(!a.theme(None));
        assert!(a.theme_uniforms(rows(2.)));
        assert!(!a.theme_uniforms(Arc::default()));
        assert!(next().is_none());
        assert_eq!(a.theme_status(), ThemeStatus::Candidate);
        out.select_theme(&ThemeChoice::Plugin("a".into()));
        let Some(Input::Theme(Some(selected))) = next() else {
            panic!()
        };
        assert_eq!(selected.uniforms, rows(2.));
        assert_eq!(original.uniforms, rows(1.));
        assert!(a.theme_uniforms(rows(3.)));
        assert!(a.theme_uniforms(rows(4.)));
        let Some(Input::Theme(Some(updated))) = next() else {
            panic!()
        };
        assert!(updated.same_program(&original));
        assert_eq!(updated.radius, original.radius);
        assert_eq!(updated.uniforms, rows(4.));
        assert_eq!(selected.uniforms, rows(2.));
        assert!(a.theme_uniforms(rows(4.)));
        assert!(next().is_none());
        out.select_theme(&ThemeChoice::Auto);
        assert!(matches!(next(), Some(Input::Theme(Some(t))) if Arc::ptr_eq(&t, &other)));
        assert!(b.theme(None));
        out.select_theme(&ThemeChoice::Auto);
        assert!(matches!(next(), Some(Input::Theme(None))));
        assert!(!b.theme_uniforms(Arc::default()));
        out.select_theme(&ThemeChoice::Builtin);
        assert!(a.theme(None));
        assert!(!a.theme_uniforms(rows(5.)));
        assert!(next().is_none());
        a.retire();
        b.retire();
        assert!(!a.theme(Some(original)));
        watchdog.close();
    }

    #[test]
    fn reusing_a_dismissed_alert_preserves_the_boundary_and_latest_snapshot() {
        let mut q = Outgoing::default();
        let id = AlertId::new("clock", "alarm");
        let key = Subject::Alert(id.clone());
        let alert = |revision| {
            let mut a = AlertSnapshot::new(id.clone(), ActivityViews::default());
            a.revision = revision;
            HostCommand::Alert(Box::new(a))
        };
        q.queue_snapshot(key.clone(), 1, alert(1));
        assert_eq!(q.pop(), Some(alert(1)));
        q.queue_snapshot(key.clone(), 1, HostCommand::Dismiss(id.clone()));
        q.queue_snapshot(key.clone(), 1, alert(2));
        q.queue_snapshot(key, 1, alert(3));
        assert_eq!(q.pop(), Some(HostCommand::Dismiss(id.clone())));
        assert_eq!(q.pop(), Some(alert(3)));
        assert!(q.is_empty());
    }

    #[test]
    fn command_churn_cannot_starve_other_routes_or_publications() {
        let mut q = Outgoing::default();
        let id = ActivityId::new("other", "done");
        let key = Subject::Activity(id.clone());
        q.queue_snapshot(key, 3, HostCommand::End(id.clone()));
        q.queue_commands("a", 1, Arc::default());
        q.queue_commands("z", 2, Arc::default());
        // 每消费一条消息，首个插件都产生新目录；换代时只需投递最新的一份。
        assert!(matches!(q.next_input(), Some(Input::Commands(_, 1, _))));
        q.queue_commands("a", 1, Arc::default());
        assert!(matches!(q.next_input(), Some(Input::Commands(_, 2, _))));
        q.queue_commands("a", 4, Arc::default());
        assert!(
            matches!(q.next_input(), Some(Input::Command(HostCommand::End(current))) if current == id)
        );
        assert!(matches!(q.next_input(), Some(Input::Commands(_, 4, _))));
        assert!(q.is_empty());
    }

    #[test]
    fn editor_keeps_commits_across_actions_and_queue_pressure() {
        use island_core::layout::{Slot, ViewPath};
        let inbox = Inbox::new().unwrap();
        let id = ActivityId::new("test", "note");
        let key = Key::from("body");
        inbox.track_editor(&id, Some((key.clone(), 1)));
        let path = ViewPath {
            slot: Slot::Bottom,
            children: Arc::default(),
            generation: 1,
        };
        let emit = |kind, text: &str| {
            inbox.push(PluginEvent::TextEditor(TextEdit {
                id: id.clone(),
                node: NodeId::Stable(Identity::Key(key.clone())),
                path: path.clone(),
                text: text.into(),
                selection: Default::default(),
                kind,
            }))
        };
        let post = |text: &str| emit(EditorEvent::Commit, text);
        let save = || {
            inbox.push(PluginEvent::Click {
                serial: 1,
                owner: Owner::Activity(id.clone()),
                node: NodeId::Path(path.clone()),
                path: path.clone(),
                toggle: None,
            })
        };
        assert!(post("草稿") && post("甲") && save());
        assert!(post("乙"));
        assert!(matches!(inbox.pop(), Some(PluginEvent::TextEditor(e)) if &*e.text == "甲"));
        assert!(matches!(inbox.pop(), Some(PluginEvent::Click { .. })));
        for i in 0..=CAPACITY {
            assert!(inbox.push(PluginEvent::Presentation(i.to_string().into(), None)));
        }
        assert!(matches!(inbox.pop(), Some(PluginEvent::TextEditor(e)) if &*e.text == "乙"));

        // 占满所有不可淘汰的输入槽后，新正文仍必须先于保存到达。
        while inbox.pop().is_some() {}
        for _ in 0..CAPACITY - 1 {
            assert!(post("旧") && save());
        }
        assert!(post("待送") && save() && post("最新") && save());
        assert!(emit(EditorEvent::SelectionChange, "下一次移焦"));
        let events: Vec<_> = std::iter::from_fn(|| inbox.pop()).collect();
        assert!(matches!(&events[events.len() - 2..],
            [PluginEvent::TextEditor(e), PluginEvent::Click { .. }] if &*e.text == "最新"));
        assert_eq!(events.len(), CAPACITY * 2);
        assert!(events.as_chunks::<2>().0.iter().all(|pair| matches!(
            pair,
            [PluginEvent::TextEditor(_), PluginEvent::Click { .. }]
        )));
        for kind in [
            EditorEvent::Blur,
            EditorEvent::Submit,
            EditorEvent::Cancel,
            EditorEvent::Change,
        ] {
            for _ in 0..CAPACITY {
                assert!(emit(kind, "旧") && save());
            }
            assert!(emit(kind, "最新") && save());
            let events: Vec<_> = std::iter::from_fn(|| inbox.pop()).collect();
            assert_eq!(events.len(), CAPACITY * 2);
            assert!(matches!(&events[events.len() - 2..],
                [PluginEvent::TextEditor(e), PluginEvent::Click { .. }] if e.kind == kind && &*e.text == "最新"));
        }
        // 显式确认填满历史后，Tab 只提交下一版。不能挤掉最后一次确认所依赖的正文。
        use EditorEvent::{Blur, Change, Commit, Submit};
        for kinds in [&[Commit, Submit][..], &[Change, Commit, Submit, Blur]] {
            let count = CAPACITY / kinds.len();
            for n in 1..=count {
                for &kind in kinds {
                    assert!(emit(kind, &n.to_string()));
                }
                assert!(save());
            }
            assert!(post("Tab"));
            let mut events = std::iter::from_fn(|| inbox.pop()).collect::<Vec<_>>();
            assert!(matches!(events.pop(), Some(PluginEvent::TextEditor(e)) if &*e.text == "Tab"));
            assert_eq!(events.len(), (count - 1) * (kinds.len() + 1));
            let mut last = 0;
            for group in events.chunks_exact(kinds.len() + 1) {
                let PluginEvent::TextEditor(first) = &group[0] else {
                    panic!()
                };
                let n = first.text.parse::<usize>().unwrap();
                assert!(n > last);
                last = n;
                for (event, kind) in group.iter().zip(kinds) {
                    assert!(
                        matches!(event, PluginEvent::TextEditor(e) if e.kind == *kind && e.text == first.text)
                    );
                }
                assert!(matches!(group.last(), Some(PluginEvent::Click { .. })));
            }
            assert_eq!(last, count);
        }
        assert!(emit(EditorEvent::Focus, "甲") && emit(EditorEvent::Change, "乙"));
        assert!(emit(EditorEvent::Change, "丙") && post("丙") && emit(EditorEvent::Blur, "丙"));
        for (kind, text) in [
            (EditorEvent::Focus, "甲"),
            (EditorEvent::Change, "丙"),
            (EditorEvent::Commit, "丙"),
            (EditorEvent::Blur, "丙"),
        ] {
            assert!(
                matches!(inbox.pop(), Some(PluginEvent::TextEditor(e)) if e.kind == kind && &*e.text == text)
            );
        }
        assert!(post("换文档"));
        inbox.track_editor(&id, Some((Key::from("other"), 2)));
        assert!(post("迟到的原文"));
        inbox.track_editor(&id, Some((key.clone(), 3)));
        assert!(post("同 Key 旧代迟到的原文"));
        assert!(inbox.pop().is_none());
        inbox.track_editor(&id, Some((key.clone(), 1)));
        // 满队列也不能挤掉一步选择再确认；若新方向键根本放不下，撤销依赖它的确认。
        for (extra, draft) in [(false, ""), (true, ""), (true, "新搜索")] {
            for _ in 0..CAPACITY {
                assert!(emit(EditorEvent::Next, ""));
            }
            if extra {
                assert!(emit(EditorEvent::Previous, ""));
            }
            if draft.is_empty() {
                assert!(emit(Submit, draft));
            }
            for _ in 0..CAPACITY {
                assert!(
                    matches!(inbox.pop(), Some(PluginEvent::TextEditor(e)) if e.kind == EditorEvent::Next)
                );
            }
            // 仅订阅方向键和确认时，Tab 后重进同一文档也没有 Change 或 Blur。
            if !draft.is_empty() {
                assert!(emit(Submit, draft));
            }
            if !extra || !draft.is_empty() {
                assert!(
                    matches!(inbox.pop(), Some(PluginEvent::TextEditor(e)) if e.kind == Submit && &*e.text == draft)
                );
            }
            assert!(inbox.pop().is_none());
        }
        assert!(emit(Change, "新搜索") && emit(Submit, "新搜索"));
        assert!(matches!(inbox.pop(), Some(PluginEvent::TextEditor(e)) if e.kind == Change));
        assert!(matches!(inbox.pop(), Some(PluginEvent::TextEditor(e)) if e.kind == Submit));
        assert!(post("撤回"));
        inbox.track_editor(&id, None);
        assert!(inbox.pop().is_none());
    }

    #[test]
    fn coalesced_wakes_survive_overflow_once() {
        let inbox = Inbox::new().unwrap();
        for _ in 0..10 {
            inbox.push(PluginEvent::Notifications);
            inbox.push(PluginEvent::HttpReady);
        }
        for i in 0..=CAPACITY {
            inbox.push(PluginEvent::Presentation(i.to_string().into(), None));
        }
        assert!(matches!(inbox.pop(), Some(PluginEvent::Notifications)));
        assert!(matches!(inbox.pop(), Some(PluginEvent::HttpReady)));
        assert!(matches!(inbox.pop(), Some(PluginEvent::Presentation(..))));
    }

    #[test]
    fn full_preferences_queue_still_has_one_replaceable_slot() {
        let watchdog = crate::watchdog::Watchdog::start().unwrap();
        let state = GenerationState::register(
            "full",
            Default::default(),
            &watchdog,
            Arc::default(),
            Arc::default(),
            Arc::default(),
        )
        .unwrap();
        let session = crate::prefs::Selection::default()
            .open(Some(state.clone()))
            .unwrap()
            .unwrap();
        let inbox = &state.inbox;
        for _ in 0..CAPACITY - 5 {
            assert!(session.action(island_core::prefs::ActionId::Inline(1), None));
        }
        inbox.push(PluginEvent::Settings(Default::default()));
        inbox.push(PluginEvent::Notifications);
        inbox.push(PluginEvent::HttpReady);
        for id in ["first", "last"] {
            inbox.push(PluginEvent::Presentation(id.into(), None));
        }
        assert!(!session.action(island_core::prefs::ActionId::Inline(1), None));
        assert!(matches!(inbox.pop(), Some(PluginEvent::Settings(_))));
        assert!(matches!(inbox.pop(), Some(PluginEvent::Notifications)));
        assert!(matches!(inbox.pop(), Some(PluginEvent::HttpReady)));
        assert!(matches!(inbox.pop(), Some(PluginEvent::Presentation(id, _)) if &*id == "last"));
        assert!(matches!(inbox.pop(), Some(PluginEvent::PrefsClose(_))));
        state.stop();
        watchdog.close();
    }

    #[test]
    fn transient_lifecycle_survives_overflow_but_not_replacement() {
        let inbox = Inbox::new().unwrap();
        let id = ActivityId::new("test", "first");
        let other = ActivityId::new("test", "next");
        inbox.track_transient(&id, true);
        let expand = PluginEvent::TransientExpanded(id.clone());
        let end = PluginEvent::TransientEnded(id.clone());
        for width in [300., 430., 610.] {
            assert!(inbox.push(PluginEvent::TransientLayout(
                id.clone(),
                Size::new(width, 200.)
            )));
            assert!(inbox.push(expand.clone()));
        }
        assert!(
            matches!(inbox.pop(), Some(PluginEvent::TransientLayout(_, size)) if size.width == 610.)
        );
        assert!(matches!(
            inbox.pop(),
            Some(PluginEvent::TransientExpanded(_))
        ));
        assert!(inbox.pop().is_none());
        for _ in 0..2 {
            assert!(inbox.push(expand.clone()));
        }
        assert!(inbox.push(PluginEvent::TransientLayout(
            id.clone(),
            Size::new(440., 200.)
        )));
        assert!(inbox.push(PluginEvent::Settings(Default::default())));
        assert!(inbox.push(end.clone()));
        assert!(inbox.push(end.clone()));
        for i in 0..=CAPACITY {
            assert!(inbox.push(PluginEvent::Presentation(i.to_string().into(), None)));
        }
        assert_eq!(inbox.batch_len(), CAPACITY);
        assert!(matches!(inbox.pop(), Some(PluginEvent::TransientEnded(current)) if current == id));
        assert!(matches!(inbox.pop(), Some(PluginEvent::Settings(_))));
        assert_eq!(std::iter::from_fn(|| inbox.pop()).count(), CAPACITY - 1);
        inbox.track_transient(&id, true);
        assert!(inbox.push(expand.clone()));
        assert!(inbox.push(end.clone()));
        inbox.track_transient(&id, false);
        inbox.track_transient(&other, true);
        assert!(inbox.push(expand));
        assert!(inbox.push(end));
        assert!(inbox.pop().is_none());
    }

    #[test]
    fn merged_events_cannot_overtake_an_alert_outcome() {
        let inbox = Inbox::new().unwrap();
        let id = AlertId::new("test", "ended");
        inbox.track_alert(&id, Some(1));
        let post = || {
            assert!(inbox.push(PluginEvent::Settings(Default::default())));
            assert!(inbox.push(PluginEvent::Presentation("activity".into(), None)));
        };
        post();
        assert!(inbox.push(PluginEvent::AlertEnded(id, 1, AlertEndReason::User)));
        post();
        assert!(matches!(inbox.pop(), Some(PluginEvent::AlertEnded(..))));
        assert!(matches!(inbox.pop(), Some(PluginEvent::Settings(_))));
        assert!(matches!(inbox.pop(), Some(PluginEvent::Presentation(..))));
        assert!(inbox.pop().is_none());
    }

    #[test]
    fn alert_slots_preserve_order_and_discard_superseded_or_duplicate_outcomes() {
        let inbox = Inbox::new().unwrap();
        let id = AlertId::new("test", "same");
        let end = |revision, reason| {
            assert!(inbox.push(PluginEvent::AlertEnded(id.clone(), revision, reason)));
        };
        assert!(inbox.push(PluginEvent::Settings(Default::default())));
        for revision in 1..=1000 {
            inbox.track_alert(&id, Some(revision));
            end(revision - 1, AlertEndReason::Timeout);
            end(revision, AlertEndReason::User);
            end(revision, AlertEndReason::Suppressed);
        }
        for i in 0..=CAPACITY {
            assert!(inbox.push(PluginEvent::Presentation(i.to_string().into(), None)));
        }
        // 在途版本只占一个终态槽，既不挤出普通事件，也不越过更早的 Settings。
        assert_eq!(inbox.batch_len(), CAPACITY);
        assert!(matches!(inbox.pop(), Some(PluginEvent::Settings(_))));
        assert!(matches!(
            inbox.pop(),
            Some(PluginEvent::AlertEnded(_, 1000, AlertEndReason::User))
        ));
        assert_eq!(std::iter::from_fn(|| inbox.pop()).count(), CAPACITY - 1);

        inbox.track_alert(&id, Some(1001));
        end(1001, AlertEndReason::User);
        inbox.track_alert(&id, None);
        end(1001, AlertEndReason::Timeout);
        assert!(inbox.pop().is_none());

        inbox.track_alert(&id, Some(1002));
        end(1002, AlertEndReason::Timeout);
        inbox.unload();
        assert!(matches!(inbox.pop(), Some(PluginEvent::Unload)));
        assert!(inbox.pop().is_none());
    }
}
