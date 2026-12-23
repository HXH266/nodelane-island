//! Dock 和各 Detached Blob 独立仲裁单元与展开位（ADR-0008）。
use crate::{
    activity::*,
    prefs::{ChannelMeta, PluginSound},
    scene::{Anchor, GroupId},
};
use std::{cmp::Reverse, collections::BTreeMap, mem::discriminant, sync::Arc, time::Duration};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Owner {
    Activity(ActivityId),
    Alert(AlertId),
    Overflow(Anchor),
}

pub(crate) enum WheelSeat {
    Residents,
    Activity(ActivityId),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Visibility {
    #[default]
    Visible,
    Fullscreen,
    Paused,
}

impl Visibility {
    fn allows_alert(self, break_fullscreen: bool) -> bool {
        match self {
            Self::Visible => true,
            Self::Fullscreen => break_fullscreen,
            Self::Paused => false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Decision {
    /// Visible Dock members in horizontal order, before density is applied.
    pub dock: Vec<Owner>,
    detached: BTreeMap<GroupId, Vec<Owner>>,
    expansions: BTreeMap<Anchor, Owner>,
}

impl Decision {
    pub fn expanded(&self, anchor: Anchor) -> Option<&Owner> {
        self.expansions.get(&anchor.parent())
    }

    pub fn expansions(&self) -> impl Iterator<Item = (Anchor, &Owner)> {
        self.expansions
            .iter()
            .map(|(&anchor, owner)| (anchor, owner))
    }

    pub fn any_expanded(&self) -> bool {
        !self.expansions.is_empty()
    }

    pub fn is_expanded(&self, owner: &Owner) -> bool {
        self.expansions.values().any(|o| o == owner)
    }

    /// 横排 peek 占首单元，竖排由 Stage 取出作侧向附着。
    pub fn members(&self, anchor: Anchor) -> &[Owner] {
        match anchor.parent() {
            Anchor::Detached(id) => self.detached.get(&id).map_or(&[], Vec::as_slice),
            _ => &self.dock,
        }
    }

    pub fn peek(&self, anchor: Anchor) -> Option<&Owner> {
        self.members(anchor)
            .first()
            .filter(|o| matches!(o, Owner::Alert(_)))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    AlertEnded(AlertId, u64, AlertEndReason),
    TransientEnded(ActivityId),
    TransientReplaced(ActivityId),
    UndeclaredChannel(ChannelId),
}

impl Notice {
    fn ended(snapshot: &AlertSnapshot, reason: AlertEndReason) -> Self {
        Self::AlertEnded(snapshot.id.clone(), snapshot.revision, reason)
    }
}

/// A user setting overrides only the fields it supplies.
#[derive(Clone, Debug, Default)]
pub struct ChannelOverride {
    pub resident: Option<Residency>,
    pub level: Option<InterruptionLevel>,
    pub enabled: Option<bool>,
    pub break_fullscreen: Option<bool>,
    pub sound: Option<Arc<str>>,
}

impl ChannelOverride {
    pub fn apply(&self, base: ChannelPolicy) -> ChannelPolicy {
        match base {
            ChannelPolicy::Activity { resident } => ChannelPolicy::Activity {
                resident: self.resident.unwrap_or(resident),
            },
            ChannelPolicy::Alert { level, enabled } => ChannelPolicy::Alert {
                level: self.level.unwrap_or(level),
                enabled: self.enabled.unwrap_or(enabled),
            },
        }
    }

    pub(crate) fn breaks_fullscreen(&self, policy: ChannelPolicy) -> bool {
        self.break_fullscreen == Some(true) && policy.is_prominent()
    }
}

#[derive(Clone, Debug)]
pub struct PluginPolicy {
    /// Display name from the plugin Header. Unnamed plugins use their id.
    pub name: Option<Arc<str>>,
    pub enabled: bool,
    pub priority: Option<u8>,
    pub channels: BTreeMap<Arc<str>, ChannelPolicy>,
    pub channel_meta: BTreeMap<Arc<str>, ChannelMeta>,
    pub sounds: BTreeMap<Arc<str>, PluginSound>,
    pub overrides: BTreeMap<Arc<str>, ChannelOverride>,
}

impl Default for PluginPolicy {
    fn default() -> Self {
        Self {
            name: None,
            enabled: true,
            priority: None,
            channels: BTreeMap::new(),
            channel_meta: BTreeMap::new(),
            sounds: BTreeMap::new(),
            overrides: BTreeMap::new(),
        }
    }
}

struct Activity {
    snapshot: Box<ActivitySnapshot>,
    arrival: u64,
    resident: Residency,
    priority: u8,
    // 分组、组内顺序、能否承接提醒。候场单元已有归属，但锚点尚不可用。
    parked: Option<(GroupId, usize, bool)>,
    grace: Option<Duration>,
}

impl Activity {
    fn anchor(&self) -> Anchor {
        self.parked
            .map_or(Anchor::Dock, |(id, ..)| Anchor::Detached(id))
    }

    fn rank(&self) -> Reverse<(u8, u64)> {
        Reverse((self.priority, self.arrival))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stay {
    Queued(Duration),
    Until(Duration),
    Paused(Duration),
}

impl Stay {
    fn remaining(self, now: Duration) -> Duration {
        match self {
            Self::Until(at) => at.saturating_sub(now),
            Self::Queued(left) | Self::Paused(left) => left,
        }
    }
}

struct Alert {
    snapshot: Box<AlertSnapshot>,
    channel: Arc<str>,
    anchor: Anchor,
    level: InterruptionLevel,
    break_fullscreen: bool,
    expires: Duration,
    stay: Stay,
    shown: bool,
}

impl Alert {
    fn active(&self) -> bool {
        !matches!(self.stay, Stay::Queued(_))
    }

    fn deadline(&self) -> Option<Duration> {
        match self.stay {
            Stay::Until(at) => Some(at),
            Stay::Queued(_) if self.level == InterruptionLevel::Banner => Some(self.expires),
            _ => None,
        }
    }

    fn hover(&mut self, inside: bool, now: Duration) {
        match (self.stay, inside) {
            (Stay::Until(at), true) => self.stay = Stay::Paused(at.saturating_sub(now)),
            (Stay::Paused(left), false) => {
                self.stay = Stay::Until(now.saturating_add(left.max(HOVER_RESUME_FLOOR)))
            }
            _ => {}
        }
    }

    // 换等级才按新呈现重排；同级换渠道仅 peek 需重新检查替换。
    fn reclassify(&mut self, channel: Arc<str>, level: InterruptionLevel) -> bool {
        let changed = self.channel != channel;
        self.channel = channel;
        if self.level == level {
            return changed && level == InterruptionLevel::Peek;
        }
        self.level = level;
        self.stay = Stay::Queued(duration(&self.snapshot, level));
        true
    }
}

pub(crate) struct Transient {
    pub id: ActivityId,
    lifetime: PublicationLifetime,
    channel: Arc<str>,
    pub anchor: TransientAnchor,
    pub pending: Option<Box<TransientSnapshot>>,
    pub expanded: bool,
}

#[derive(Default)]
pub struct Arbiter {
    policies: BTreeMap<Arc<str>, PluginPolicy>,
    activities: BTreeMap<ActivityId, Activity>,
    pub(crate) transient: Option<Transient>,
    // 每条提醒只存一次。同锚点同等级按存储顺序排队，抢占不改变原顺位。
    alerts: Vec<Alert>,
    arrival: u64,
    // 候选按 Priority 排序；临时显示项另存，整组归位时可能同时显示多项。
    demand_candidates: Vec<ActivityId>,
    on_demand: Vec<ActivityId>,
    return_at: Option<Duration>,
    dock_inside: bool,
    dock_order: Vec<ActivityId>,
    visibility: Visibility,
    notices: Vec<Notice>,
    decision: Decision,
}

enum Publication<'a> {
    Activity(&'a Arc<str>),
    Alert(&'a AlertId, &'a Arc<str>),
}

struct Resolved<'a> {
    requested: &'a Arc<str>,
    name: &'a str,
    policy: ChannelPolicy,
    break_fullscreen: bool,
}

impl Resolved<'_> {
    fn channel(&self) -> Arc<str> {
        if self.name == self.requested.as_ref() {
            self.requested.clone()
        } else {
            self.name.into()
        }
    }
}

impl PluginPolicy {
    /// 编辑和预览按名称取默认值与用户覆盖；同名声明即使类型相反也优先。
    pub fn channel_config(&self, name: &str) -> Option<(ChannelPolicy, ChannelOverride)> {
        let base = self.channels.get(name).copied().or_else(|| {
            ChannelPolicy::IMPLICIT
                .into_iter()
                .find_map(|(key, policy)| (key == name).then_some(policy))
        })?;
        Some((base, self.channel_override(name)))
    }

    pub(crate) fn channel_override(&self, name: &str) -> ChannelOverride {
        self.overrides.get(name).cloned().unwrap_or_default()
    }

    /// 旧渠道跟随宿主默认音；显式选择「无声音」也能覆盖插件默认值。
    pub fn alert_sound(&self, name: &str) -> &str {
        self.overrides
            .get(name)
            .and_then(|v| v.sound.as_deref())
            .unwrap_or_else(|| self.declared_sound(name))
    }

    pub fn declared_sound(&self, name: &str) -> &str {
        self.channel_meta
            .get(name)
            .and_then(|v| v.sound.as_deref())
            .unwrap_or("default")
    }

    /// 诊断与紧凑菜单使用同一套回退和覆盖规则，不把插件的原始引用当成可配置的渠道。
    pub fn activity_channel(&self, requested: &Arc<str>) -> (Arc<str>, Residency) {
        let resolved = resolve(Some(self), Publication::Activity(requested));
        let ChannelPolicy::Activity { resident } = resolved.policy else {
            unreachable!()
        };
        (resolved.channel(), resident)
    }

    /// 回调送达时与舞台共用渠道回退和用户覆盖；停用的提醒没有可交互呈现。
    pub fn alert_level(&self, id: &AlertId, requested: &Arc<str>) -> Option<InterruptionLevel> {
        match resolve(Some(self), Publication::Alert(id, requested)).policy {
            ChannelPolicy::Alert {
                level,
                enabled: true,
            } => Some(level),
            _ => None,
        }
    }
}

fn resolve<'a>(plugin: Option<&PluginPolicy>, source: Publication<'a>) -> Resolved<'a> {
    let (requested, (default, fallback)) = match source {
        Publication::Activity(key) => (key, ChannelPolicy::IMPLICIT_ACTIVITY),
        Publication::Alert(_, channel) => (channel, ChannelPolicy::IMPLICIT_ALERT),
    };
    let key = requested.as_ref();
    let host = key == HOST_ALERT_CHANNEL
        && matches!(source, Publication::Alert(id, _) if id.plugin.as_ref() == HOST_ALERT_CHANNEL);
    // 发布只认同类声明；插件引用保留名或未知渠道时，连同用户覆盖一起回退。
    let declared = |name: &str| {
        plugin?
            .channels
            .get(name)
            .copied()
            .filter(|policy| discriminant(policy) == discriminant(&fallback))
    };
    let (name, base) = if host {
        (key, fallback)
    } else if key != default
        && key != HOST_ALERT_CHANNEL
        && let Some(policy) = declared(key)
    {
        (key, policy)
    } else {
        (default, declared(default).unwrap_or(fallback))
    };
    // 宿主提示固定为 banner；停用只压制呈现，不改写偏好窗口读取的策略。
    let mut settings = plugin.map(|p| p.channel_override(name)).unwrap_or_default();
    if host {
        settings.level = Some(InterruptionLevel::Banner);
    }
    if plugin.is_some_and(|p| !p.enabled) {
        settings.resident = Some(Residency::Off);
        settings.enabled = Some(false);
    }
    let policy = settings.apply(base);
    Resolved {
        requested,
        name,
        policy,
        break_fullscreen: settings.breaks_fullscreen(policy),
    }
}

fn duration(snapshot: &AlertSnapshot, level: InterruptionLevel) -> Duration {
    match level {
        InterruptionLevel::Peek => PEEK_DURATION,
        InterruptionLevel::Banner => snapshot.duration.unwrap_or(BANNER_DURATION),
        InterruptionLevel::Prominent => snapshot
            .duration
            .unwrap_or(PROMINENT_MAX_DURATION)
            .min(PROMINENT_MAX_DURATION),
    }
}

impl Arbiter {
    pub fn decision(&self) -> &Decision {
        &self.decision
    }
    pub fn hidden(&self) -> bool {
        self.visibility != Visibility::Visible
    }
    pub(crate) fn visibility(&self) -> Visibility {
        self.visibility
    }
    pub fn activity(&self, id: &ActivityId) -> Option<&ActivitySnapshot> {
        self.activities.get(id).map(|a| a.snapshot.as_ref())
    }

    /// 重载宽限期只保留外观，旧插件已不能接收用户正文。
    pub(crate) fn activity_live(&self, id: &ActivityId) -> bool {
        self.activities.get(id).is_some_and(|a| a.grace.is_none())
    }

    pub(crate) fn can_open_activity(&self, id: &ActivityId) -> bool {
        self.activities.get(id).is_some_and(|a| {
            a.grace.is_none()
                && a.resident != Residency::Off
                && self.allows_anchor_click(a.anchor())
        })
    }

    pub(crate) fn plugin_name<'a>(&'a self, id: &'a Arc<str>) -> &'a Arc<str> {
        self.policies
            .get(id)
            .and_then(|p| p.name.as_ref())
            .unwrap_or(id)
    }

    pub(crate) fn channel_label<'a>(&'a self, id: &'a ChannelId) -> &'a Arc<str> {
        self.policies
            .get(&id.plugin)
            .and_then(|p| p.channel_meta.get(&id.channel)?.label.as_ref())
            .unwrap_or(&id.channel)
    }

    /// Use the same implicit Channel fallback and effective policy as arbitration.
    pub(crate) fn channel(&self, owner: &Owner) -> Option<(ChannelId, ChannelPolicy)> {
        let (id, source) = match owner {
            Owner::Activity(id) => (id, Publication::Activity(&self.activity(id)?.channel)),
            Owner::Alert(id) => (id, Publication::Alert(id, &self.alert(id)?.0.channel)),
            Owner::Overflow(_) => return None,
        };
        let resolved = resolve(self.policies.get(&id.plugin), source);
        if resolved.name == HOST_ALERT_CHANNEL {
            return None;
        }
        Some((
            ChannelId {
                plugin: id.plugin.clone(),
                channel: resolved.channel(),
            },
            resolved.policy,
        ))
    }
    pub(crate) fn enabled(&self, id: &ActivityId) -> bool {
        self.activities
            .get(id)
            .is_some_and(|a| a.resident != Residency::Off)
    }
    pub fn alert(&self, id: &AlertId) -> Option<(&AlertSnapshot, InterruptionLevel)> {
        self.alerts
            .iter()
            .find(|a| &a.snapshot.id == id)
            .map(|a| (a.snapshot.as_ref(), a.level))
    }
    pub fn detached(&self) -> impl Iterator<Item = &ActivitySnapshot> {
        self.activities
            .values()
            .filter(|a| a.parked.is_some() && a.resident != Residency::Off)
            .map(|a| a.snapshot.as_ref())
    }
    pub fn drain_notices(&mut self) -> impl Iterator<Item = Notice> + '_ {
        self.notices.drain(..)
    }

    pub(crate) fn allows_transient(&self, snapshot: &TransientSnapshot) -> bool {
        self.transient_channel(snapshot).is_some()
    }

    // 只有 Activity 来源跟随所属胶囊；指针、工作区等外部锚点共用 Dock 展开位。
    fn transient_scope(&self, source: &TransientAnchor) -> Option<Anchor> {
        match source {
            TransientAnchor::Activity(id) => self
                .can_open_activity(id)
                .then(|| self.activities[id].anchor()),
            _ => self
                .allows_anchor_click(Anchor::Dock)
                .then_some(Anchor::Dock),
        }
    }

    fn transient_channel<'a>(&self, snapshot: &'a TransientSnapshot) -> Option<Resolved<'a>> {
        let policy = self.policies.get(&snapshot.id.plugin);
        let channel = resolve(policy, Publication::Activity(&snapshot.channel));
        (snapshot.lifetime.active()
            && self.transient_scope(&snapshot.anchor).is_some()
            && !matches!(&snapshot.anchor, TransientAnchor::Activity(id)
                if snapshot.id.plugin != id.plugin)
            && !matches!(
                channel.policy,
                ChannelPolicy::Activity {
                    resident: Residency::Off
                }
            ))
        .then_some(channel)
    }

    pub fn command(&mut self, command: HostCommand, now: Duration) {
        self.expire(now);
        if self.apply_command(command, now) {
            self.reconcile(now);
        }
    }

    /// 只更新发布数据，返回是否需要仲裁。Stage 要先确认停放和恢复资格，避免在旧锚点误抢占。
    pub(crate) fn apply_command(&mut self, command: HostCommand, now: Duration) -> bool {
        match command {
            HostCommand::Upsert(snapshot) => self.upsert(snapshot),
            HostCommand::Transient(snapshot) => {
                if let Some(channel) = self.transient_channel(&snapshot) {
                    self.warn_unknown(&snapshot.id, &channel);
                    // 同插件成功交接时静默撤销旧句柄。被拒绝的新请求不影响旧发布。
                    if let Some(old) = self
                        .transient
                        .take_if(|t| t.id.plugin == snapshot.id.plugin)
                    {
                        self.notices.push(Notice::TransientReplaced(old.id));
                    } else {
                        self.end_transient();
                    }
                    self.transient = Some(Transient {
                        id: snapshot.id.clone(),
                        lifetime: snapshot.lifetime.clone(),
                        channel: snapshot.channel.clone(),
                        anchor: snapshot.anchor.clone(),
                        pending: Some(snapshot),
                        expanded: false,
                    });
                } else {
                    self.notices.push(Notice::TransientEnded(snapshot.id));
                }
            }
            HostCommand::UpdateTransient(snapshot) => {
                if let Some(t) = &mut self.transient
                    && t.id == snapshot.id
                    && t.channel == snapshot.channel
                {
                    t.pending = Some(snapshot);
                }
                return false;
            }
            HostCommand::End(id) => {
                self.transient.take_if(|t| t.id == id);
                self.activities.remove(&id);
            }
            HostCommand::Alert(snapshot) => self.receive_alert(snapshot, now),
            HostCommand::Dismiss(id) => self.alerts.retain(|a| a.snapshot.id != id),
        }
        true
    }

    pub(crate) fn end_transient(&mut self) {
        if let Some(t) = self.transient.take() {
            self.notices.push(Notice::TransientEnded(t.id));
        }
    }

    pub(crate) fn upsert(&mut self, snapshot: Box<ActivitySnapshot>) {
        // 同 ID 的 End 和 Upsert 可能在发件箱内合并，不能让旧锚点附到新句柄。
        if self.transient.as_ref().is_some_and(|t| {
            matches!(&t.anchor, TransientAnchor::Activity(id) if id == &snapshot.id)
                && !t.lifetime.active()
        }) {
            self.end_transient();
        }
        let plugin = self.policies.get(&snapshot.id.plugin);
        let priority = plugin.and_then(|p| p.priority).unwrap_or(snapshot.priority);
        let resolved = resolve(plugin, Publication::Activity(&snapshot.channel));
        self.warn_unknown(&snapshot.id, &resolved);
        let ChannelPolicy::Activity { resident } = resolved.policy else {
            unreachable!()
        };
        if let Some(a) = self.activities.get_mut(&snapshot.id) {
            if priority != a.priority {
                self.dock_order.retain(|id| *id != snapshot.id);
            }
            // 停止活跃时，展开体和临时岛的来源都延迟到交互结束再归还。
            if a.snapshot.active
                && !snapshot.active
                && (matches!(self.decision.expanded(a.anchor()), Some(Owner::Activity(id)) if id == &snapshot.id)
                    || matches!(self.transient.as_ref().map(|t| &t.anchor),
                        Some(TransientAnchor::Activity(id)) if id == &snapshot.id))
            {
                self.on_demand.push(snapshot.id.clone());
            }
            a.snapshot = snapshot;
            a.grace = None;
            a.resident = resident;
            a.priority = priority;
        } else {
            self.arrival += 1;
            self.activities.insert(
                snapshot.id.clone(),
                Activity {
                    snapshot,
                    resident,
                    priority,
                    arrival: self.arrival,
                    parked: None,
                    grace: None,
                },
            );
        }
    }

    pub(crate) fn on_demand(&self) -> &[ActivityId] {
        &self.on_demand
    }

    pub(crate) fn demand_candidates(&self) -> &[ActivityId] {
        &self.demand_candidates
    }

    pub(crate) fn priority(&self, owner: &Owner) -> u8 {
        match owner {
            Owner::Activity(id) => self.activities[id].priority,
            Owner::Alert(_) | Owner::Overflow(_) => u8::MAX,
        }
    }

    pub(crate) fn insert_in_dock(&mut self, members: &[ActivityId], before: Option<&ActivityId>) {
        self.dock_order = self
            .decision
            .dock
            .iter()
            .filter_map(|o| match o {
                Owner::Activity(id) if !members.contains(id) => Some(id.clone()),
                _ => None,
            })
            .collect();
        let at = before
            .and_then(|id| self.dock_order.iter().position(|i| i == id))
            .unwrap_or(self.dock_order.len());
        self.dock_order.splice(at..at, members.iter().cloned());
        self.reveal_returned(members);
    }

    pub(crate) fn reveal_returned(&mut self, members: &[ActivityId]) {
        for id in members {
            if !self.on_demand.contains(id) {
                self.on_demand.push(id.clone());
            }
        }
    }

    fn warn_unknown(&mut self, id: &ActivityId, channel: &Resolved<'_>) {
        if channel.name != channel.requested.as_ref() {
            self.notices.push(Notice::UndeclaredChannel(ChannelId {
                plugin: id.plugin.clone(),
                channel: channel.requested.clone(),
            }));
        }
    }

    fn alert_anchor(&self, plugin: &str) -> Anchor {
        if plugin == HOST_ALERT_CHANNEL {
            return Anchor::Dock;
        }
        // Alert 和 Activity 的局部 ID 彼此独立，只在发布插件可用的脱离单元间排名。
        self.activities
            .values()
            .filter(|a| {
                a.snapshot.id.plugin.as_ref() == plugin
                    && a.grace.is_none()
                    && a.resident != Residency::Off
                    && matches!(a.parked, Some((_, _, true)))
            })
            .min_by_key(|a| a.rank())
            .map_or(Anchor::Dock, Activity::anchor)
    }

    fn receive_alert(&mut self, snapshot: Box<AlertSnapshot>, now: Duration) {
        let plugin = self.policies.get(&snapshot.id.plugin);
        let resolved = resolve(plugin, Publication::Alert(&snapshot.id, &snapshot.channel));
        self.warn_unknown(&snapshot.id, &resolved);
        let ChannelPolicy::Alert { level, enabled } = resolved.policy else {
            unreachable!()
        };
        let channel = resolved.channel();
        let break_fullscreen = resolved.break_fullscreen;
        let existing = self
            .alerts
            .iter()
            .position(|a| a.snapshot.id == snapshot.id);
        let anchor = self.alert_anchor(&snapshot.id.plugin);
        if !enabled
            || !self.visibility.allows_alert(break_fullscreen)
            || (level == InterruptionLevel::Peek && self.decision.expanded(anchor).is_some())
        {
            if let Some(i) = existing {
                self.alerts.remove(i);
            }
            self.notices
                .push(Notice::ended(&snapshot, AlertEndReason::Suppressed));
            return;
        }
        if let Some(i) = existing {
            let a = &mut self.alerts[i];
            a.snapshot = snapshot;
            a.break_fullscreen = break_fullscreen;
            if a.reclassify(channel, level) {
                let a = self.alerts.remove(i);
                self.enqueue(a);
            } else if level == InterruptionLevel::Peek && a.active() {
                a.stay = Stay::Until(now.saturating_add(PEEK_DURATION));
            }
            return;
        }
        self.enqueue(Alert {
            channel,
            anchor,
            expires: now.saturating_add(snapshot.ttl),
            stay: Stay::Queued(duration(&snapshot, level)),
            snapshot,
            level,
            break_fullscreen,
            shown: false,
        });
    }

    fn enqueue(&mut self, alert: Alert) {
        let level = alert.level;
        if level == InterruptionLevel::Peek
            && let Some(i) = self.alerts.iter().position(|a| {
                a.level == level
                    && a.snapshot.id.plugin == alert.snapshot.id.plugin
                    && a.channel == alert.channel
            })
        {
            let old = std::mem::replace(&mut self.alerts[i], alert);
            self.notices
                .push(Notice::ended(&old.snapshot, AlertEndReason::Preempted));
        } else {
            self.alerts.push(alert);
        }
    }

    pub fn configure(&mut self, plugin: Arc<str>, policy: PluginPolicy, now: Duration) {
        self.expire(now);
        self.apply_policy(plugin, policy);
        self.reconcile(now);
    }

    pub(crate) fn apply_policy(&mut self, plugin: Arc<str>, policy: PluginPolicy) {
        if self.transient.as_ref().is_some_and(|t| {
            t.id.plugin == plugin && policy.activity_channel(&t.channel).1 == Residency::Off
        }) {
            self.end_transient();
        }
        for a in self
            .activities
            .values_mut()
            .filter(|a| a.snapshot.id.plugin == plugin)
        {
            let resolved = resolve(Some(&policy), Publication::Activity(&a.snapshot.channel));
            if let ChannelPolicy::Activity { resident } = resolved.policy {
                a.resident = resident;
            }
            let priority = policy.priority.unwrap_or(a.snapshot.priority);
            if priority != a.priority {
                self.dock_order.retain(|id| *id != a.snapshot.id);
                a.priority = priority;
            }
        }
        let mut changed = Vec::new();
        for mut a in std::mem::take(&mut self.alerts) {
            if a.snapshot.id.plugin != plugin {
                self.alerts.push(a);
                continue;
            }
            let resolved = resolve(
                Some(&policy),
                Publication::Alert(&a.snapshot.id, &a.snapshot.channel),
            );
            let ChannelPolicy::Alert { level, enabled } = resolved.policy else {
                unreachable!()
            };
            a.break_fullscreen = resolved.break_fullscreen;
            if !enabled || !self.visibility.allows_alert(a.break_fullscreen) {
                self.notices
                    .push(Notice::ended(&a.snapshot, AlertEndReason::Suppressed));
                continue;
            }
            if a.reclassify(resolved.channel(), level) {
                changed.push(a);
            } else {
                self.alerts.push(a);
            }
        }
        for a in changed {
            self.enqueue(a);
        }
        self.policies.insert(plugin, policy);
    }

    pub fn reload(&mut self, plugin: &str, now: Duration) {
        self.expire(now);
        self.apply_reload(plugin, now);
        self.reconcile(now);
    }

    pub(crate) fn apply_reload(&mut self, plugin: &str, now: Duration) {
        self.transient.take_if(|t| t.id.plugin.as_ref() == plugin);
        for a in self
            .activities
            .values_mut()
            .filter(|a| a.snapshot.id.plugin.as_ref() == plugin)
        {
            // 只有同 ID 的新快照能接管 Activity；连续重载不能给无人接管的旧快照续期。
            a.grace
                .get_or_insert(now.saturating_add(Duration::from_secs(1)));
        }
        self.alerts
            .retain(|a| a.snapshot.id.plugin.as_ref() != plugin);
    }

    pub fn unload(&mut self, plugin: &str, now: Duration) {
        self.expire(now);
        self.apply_unload(plugin);
        self.reconcile(now);
    }

    pub(crate) fn apply_unload(&mut self, plugin: &str) {
        self.transient.take_if(|t| t.id.plugin.as_ref() == plugin);
        self.activities.retain(|id, _| id.plugin.as_ref() != plugin);
        self.alerts
            .retain(|a| a.snapshot.id.plugin.as_ref() != plugin);
    }

    /// Apply a confirmed fullscreen context when driving the Arbiter directly.
    pub fn set_hidden(&mut self, hidden: bool, now: Duration) {
        let visibility = if hidden {
            Visibility::Fullscreen
        } else {
            Visibility::Visible
        };
        self.set_visibility(visibility, now);
    }

    pub(crate) fn set_visibility(&mut self, visibility: Visibility, now: Duration) {
        self.expire(now);
        self.visibility = visibility;
        if self.hidden() {
            self.end_transient();
            self.on_demand.clear();
            self.return_at = None;
            self.alerts.retain(|a| {
                let allowed = visibility.allows_alert(a.break_fullscreen);
                if !allowed {
                    self.notices
                        .push(Notice::ended(&a.snapshot, AlertEndReason::Suppressed));
                }
                allowed
            });
        }
        self.reconcile(now);
    }

    pub(crate) fn set_parked<'a>(
        &mut self,
        groups: impl Iterator<Item = (GroupId, &'a [ActivityId], bool)>,
    ) {
        for activity in self.activities.values_mut() {
            activity.parked = None;
        }
        for (group, members, receives_alerts) in groups {
            for (index, id) in members.iter().enumerate() {
                if let Some(activity) = self.activities.get_mut(id) {
                    activity.parked = Some((group, index, receives_alerts));
                }
            }
        }
    }

    pub(crate) fn select_seat(
        &mut self,
        anchor: Anchor,
        residents: Vec<ActivityId>,
        current: Option<&ActivityId>,
        reverse: bool,
        now: Duration,
    ) -> Option<WheelSeat> {
        let mut seats: Vec<_> = residents.into_iter().map(WheelSeat::Activity).collect();
        let dock = anchor == Anchor::Dock;
        if dock {
            if seats.is_empty() {
                seats.push(WheelSeat::Residents);
            }
            seats.extend(
                self.demand_candidates
                    .iter()
                    .cloned()
                    .map(WheelSeat::Activity),
            );
        }
        let n = seats.len();
        if n < 2 {
            return None;
        }
        let current = if dock {
            self.on_demand.last().or(current)
        } else {
            current
        };
        let i = seats
            .iter()
            .position(|seat| matches!(seat, WheelSeat::Activity(id) if Some(id) == current))
            .unwrap_or(0);
        let next = seats.swap_remove(if reverse {
            (i + n - 1) % n
        } else {
            (i + 1) % n
        });
        if dock {
            self.show_dock_seat(&next, now);
        }
        Some(next)
    }

    pub(crate) fn show_dock_seat(&mut self, seat: &WheelSeat, now: Duration) {
        // 新胶囊只借用一个锚点，不能让当前展开的按需单元提前归还。
        let expanded = self.decision.expanded(Anchor::Dock);
        let borrowed = self
            .transient
            .as_ref()
            .is_some_and(|t| self.transient_scope(&t.anchor) == Some(Anchor::Dock));
        self.on_demand
            .retain(|id| borrowed && matches!(expanded, Some(Owner::Activity(a)) if a == id));
        if let WheelSeat::Activity(id) = seat
            && self.demand_candidates.contains(id)
            && !self.on_demand.contains(id)
        {
            self.on_demand.push(id.clone());
        }
        self.return_at = None;
        self.dock_inside = true;
        self.reconcile(now);
    }

    pub fn dock_hover(&mut self, inside: bool, now: Duration) {
        self.expire(now);
        self.dock_inside = inside;
        self.update_return(now);
    }

    fn update_return(&mut self, now: Duration) {
        // 临时岛仍以这个按需单元为锚点，归还倒计时从交互结束后再开始。
        let anchored = self.transient.as_ref().is_some_and(
            |t| matches!(&t.anchor, TransientAnchor::Activity(id) if self.on_demand.contains(id)),
        );
        if !anchored && !self.dock_inside && !self.on_demand.is_empty() {
            self.return_at
                .get_or_insert(now.saturating_add(ON_DEMAND_LEAVE_DELAY));
        } else {
            self.return_at = None;
        }
    }

    pub fn hover_banner(&mut self, anchor: Option<Anchor>, now: Duration) {
        self.expire(now);
        let anchor = anchor.map(Anchor::parent);
        for a in self
            .alerts
            .iter_mut()
            .filter(|a| a.level == InterruptionLevel::Banner && a.active())
        {
            a.hover(Some(a.anchor) == anchor, now);
        }
    }

    pub fn banner_hover(&mut self, inside: bool, now: Duration) {
        self.hover_banner(inside.then_some(Anchor::Dock), now);
    }

    pub(crate) fn can_summon_on_demand(&self) -> bool {
        self.decision.dock.is_empty()
            && self.decision.expanded(Anchor::Dock).is_none()
            && self.allows_anchor_click(Anchor::Dock)
            && !self.demand_candidates.is_empty()
    }

    pub fn click_idle(&mut self, now: Duration) {
        self.expire(now);
        if self.allows_anchor_click(Anchor::Dock) && self.decision.dock.is_empty() {
            if self.decision.expanded(Anchor::Dock).is_some() {
                self.close(now);
            } else {
                self.select_seat(Anchor::Dock, Vec::new(), None, false, now);
            }
        }
    }

    pub(crate) fn allows_anchor_click(&self, anchor: Anchor) -> bool {
        let anchor = anchor.parent();
        !self.hidden()
            && !self
                .alerts
                .iter()
                .any(|a| a.anchor == anchor && a.level == InterruptionLevel::Prominent)
    }

    pub fn click_activity(&mut self, id: &ActivityId, now: Duration) {
        self.expire(now);
        let Some(activity) = self.activities.get(id) else {
            return;
        };
        let anchor = activity.anchor();
        let owner = Owner::Activity(id.clone());
        if !self.allows_anchor_click(anchor) || !self.decision.members(anchor).contains(&owner) {
            return;
        }
        if self.decision.expanded(anchor) == Some(&owner) {
            self.decision.expansions.remove(&anchor);
        } else {
            self.decision.expansions.insert(anchor, owner);
        }
        self.reconcile(now);
    }

    pub(crate) fn open_more(&mut self, anchor: Anchor, now: Duration) {
        self.expire(now);
        let anchor = anchor.parent();
        // 更多与用户展开同级，banner 带剩余时长回队，prominent 抢占后不恢复。
        if self.allows_anchor_click(anchor) {
            self.decision
                .expansions
                .insert(anchor, Owner::Overflow(anchor));
            self.reconcile(now);
        }
    }

    pub fn close(&mut self, now: Duration) {
        self.close_at(Anchor::Dock, now);
    }

    pub(crate) fn close_user_expansions(&mut self, more_only: bool, now: Duration) -> bool {
        // 先一次让出所有目标展开位，再让排队的提醒接手，避免误关刚恢复的提醒。
        let slots = &mut self.decision.expansions;
        let before = slots.len();
        slots.retain(|_, owner| match owner {
            Owner::Alert(_) => true,
            Owner::Activity(_) => more_only,
            Owner::Overflow(_) => false,
        });
        if slots.len() == before {
            return false;
        }
        self.reconcile(now);
        true
    }

    pub fn close_at(&mut self, anchor: Anchor, now: Duration) {
        self.expire(now);
        if let Some(Owner::Alert(id)) = self.decision.expansions.remove(&anchor.parent()) {
            self.finish(&id, AlertEndReason::User, now);
        } else {
            self.reconcile(now);
        }
    }

    pub(crate) fn finish(&mut self, id: &AlertId, reason: AlertEndReason, now: Duration) {
        if let Some(i) = self.alerts.iter().position(|a| &a.snapshot.id == id) {
            let alert = self.alerts.remove(i);
            self.notices.push(Notice::ended(&alert.snapshot, reason));
        }
        self.reconcile(now);
    }

    pub fn next_deadline(&self) -> Option<Duration> {
        self.alerts
            .iter()
            .filter_map(Alert::deadline)
            .chain(self.activities.values().filter_map(|a| a.grace))
            .chain(self.return_at)
            .min()
    }

    pub(crate) fn alert_still_shown(&self, id: &AlertId, channel: &str) -> bool {
        // 同一批次撤回后复用 ID 的新提醒还未首显，不能继承旧循环。
        self.alerts
            .iter()
            .any(|a| a.shown && a.active() && a.snapshot.id == *id && a.channel.as_ref() == channel)
    }

    // 首次可见即消费回执，即使当时静音，更新、换组和抢占后恢复也不补响。
    pub(crate) fn record_alert(
        &mut self,
        id: &AlertId,
        visible: impl FnOnce() -> bool,
    ) -> Option<(ChannelId, InterruptionLevel, bool)> {
        let a = self.alerts.iter_mut().find(|a| a.snapshot.id == *id)?;
        if a.shown || !a.active() || !visible() {
            return None;
        }
        a.shown = true;
        // 舞台策略可能落后于刚受理的选音；这里只确认首显，由宿主后台读取最新开关和声音。
        if id.plugin.as_ref() == HOST_ALERT_CHANNEL
            && (a.channel.as_ref() != HOST_ALERT_CHANNEL || id.id.starts_with(PREVIEW_ALERT_PREFIX))
        {
            return None;
        }
        Some((
            ChannelId {
                plugin: id.plugin.clone(),
                channel: a.channel.clone(),
            },
            a.level,
            self.policies
                .get(&id.plugin)
                .and_then(|p| p.channel_meta.get(&a.channel))
                .is_some_and(|meta| meta.loop_sound),
        ))
    }

    pub fn expire(&mut self, now: Duration) {
        while let Some(at) = self.next_deadline().filter(|at| *at <= now) {
            self.activities.retain(|_, a| a.grace != Some(at));
            if self.return_at == Some(at) {
                self.return_at = None;
                self.on_demand.clear();
            }
            self.alerts.retain(|a| {
                if a.deadline() != Some(at) {
                    return true;
                }
                let reason = if a.active() {
                    AlertEndReason::Timeout
                } else {
                    AlertEndReason::Expired
                };
                self.notices.push(Notice::ended(&a.snapshot, reason));
                false
            });
            self.decide(at);
        }
    }

    pub(crate) fn reconcile(&mut self, now: Duration) {
        self.decide(now);
        // A just-promoted Alert can have zero remaining stay. Drain this instant
        // before publishing either layer, including cascades of zero-duration Alerts.
        self.expire(now);
    }

    fn rank_members(&mut self) {
        let hidden = self.hidden();
        let Decision { dock, detached, .. } = &mut self.decision;
        dock.clear();
        for members in detached.values_mut() {
            members.clear();
        }
        self.demand_candidates.clear();
        for (id, a) in &self.activities {
            if a.resident == Residency::Off {
                continue;
            }
            if let Some((group, ..)) = a.parked {
                detached
                    .entry(group)
                    .or_default()
                    .push(Owner::Activity(id.clone()));
                continue;
            }
            if a.resident == Residency::OnDemand {
                if hidden {
                    continue;
                }
                if !a.snapshot.active {
                    self.demand_candidates.push(id.clone());
                    if !self.on_demand.contains(id) {
                        continue;
                    }
                }
            }
            dock.push(Owner::Activity(id.clone()));
        }
        // 此时尚未插入 peek。停放顺序取自 Placement，只有 Dock 和按需候选按 Priority 排序。
        let activity = |owner: &Owner| {
            let Owner::Activity(id) = owner else {
                unreachable!()
            };
            &self.activities[id]
        };
        detached.retain(|_, members| {
            members.sort_unstable_by_key(|o| activity(o).parked);
            !members.is_empty()
        });
        dock.sort_unstable_by_key(|o| activity(o).rank());
        self.demand_candidates
            .sort_unstable_by_key(|id| self.activities[id].rank());
        self.on_demand
            .retain(|id| self.demand_candidates.contains(id));

        // 只在手动排序的槽位间交换；新增或改变 Priority 的单元仍占据本次分配的位置。
        self.dock_order
            .retain(|id| self.activities.contains_key(id));
        let mut start = 0;
        for id in &self.dock_order {
            if let Some(offset) = dock[start..]
                .iter()
                .position(|o| &activity(o).snapshot.id == id)
            {
                let from = start + offset;
                while !self
                    .dock_order
                    .contains(&activity(&dock[start]).snapshot.id)
                {
                    start += 1;
                }
                dock.swap(start, from);
                start += 1;
            }
        }
    }

    fn migrate_alerts(&mut self, now: Duration) {
        // 仅扫描原队列，迁入项按原顺序排在目标已有的同级提醒之后。
        let mut i = 0;
        for _ in 0..self.alerts.len() {
            let target = self.alert_anchor(&self.alerts[i].snapshot.id.plugin);
            let a = &mut self.alerts[i];
            if target == a.anchor {
                i += 1;
            } else {
                a.anchor = target;
                // 悬停属于原命中位置，只继承剩余时长，不触发移出保底。
                a.stay = Stay::Queued(a.stay.remaining(now));
                self.alerts[i..].rotate_left(1);
            }
        }
    }

    fn decide(&mut self, now: Duration) {
        self.rank_members();
        self.migrate_alerts(now);
        let scope = self
            .transient
            .as_ref()
            .and_then(|t| self.transient_scope(&t.anchor));
        if scope.is_none() {
            self.end_transient();
        }
        // 直达首帧就绪即让出来源的展开位；紧凑临时岛不占位。
        let transient = self
            .transient
            .as_ref()
            .filter(|t| {
                t.expanded
                    || t.pending
                        .as_ref()
                        .is_some_and(|s| s.initial != TransientStart::Compact)
            })
            .and(scope);

        let hidden = self.hidden();
        let Decision {
            dock,
            detached,
            expansions,
        } = &mut self.decision;
        expansions.retain(
            |anchor, _| !matches!(anchor, Anchor::Detached(id) if !detached.contains_key(id)),
        );
        let groups = detached
            .iter_mut()
            .map(|(&id, members)| (Anchor::Detached(id), members));
        for (anchor, members) in std::iter::once((Anchor::Dock, dock)).chain(groups) {
            // 展开位本身保存用户选择；离组、抢占或直达交接都不会在事后自动重开。
            let user = !hidden
                && transient != Some(anchor)
                && match expansions.get(&anchor) {
                    Some(o @ Owner::Activity(_)) => members.contains(o),
                    // 只有 Stage 知道当前宽度下实际折叠了哪些单元。
                    Some(Owner::Overflow(_)) => true,
                    _ => false,
                };
            let blocked = user || transient == Some(anchor);
            // 同等级取队首；只有 prominent 可以抢占本锚点的用户展开。
            let winner = self
                .alerts
                .iter()
                .filter(|a| {
                    a.anchor == anchor && (!blocked || a.level == InterruptionLevel::Prominent)
                })
                .min_by_key(|a| Reverse(a.level));
            match winner {
                Some(a) if a.level == InterruptionLevel::Peek => {
                    expansions.remove(&anchor);
                    members.insert(0, Owner::Alert(a.snapshot.id.clone()));
                }
                Some(a) => {
                    expansions.insert(anchor, Owner::Alert(a.snapshot.id.clone()));
                }
                None if !user => {
                    expansions.remove(&anchor);
                }
                None => {}
            }
            // 全屏例外只显示获准的锚点，不能顺带唤出按需单元。
            if hidden {
                if expansions.contains_key(&anchor) {
                    members.retain(|o| matches!(o, Owner::Activity(id) if self.activities[id].resident == Residency::Always));
                } else {
                    members.clear();
                }
            }
        }
        self.alerts.retain_mut(|a| {
            let expanded = self.decision.expanded(a.anchor);
            if a.level == InterruptionLevel::Peek
                && (expanded.is_some() || transient == Some(a.anchor))
            {
                self.notices
                    .push(Notice::ended(&a.snapshot, AlertEndReason::Suppressed));
                return false;
            }
            let shown = expanded.or_else(|| self.decision.peek(a.anchor));
            if matches!(shown, Some(Owner::Alert(id)) if id == &a.snapshot.id) {
                if let Stay::Queued(left) = a.stay {
                    a.stay = Stay::Until(now.saturating_add(left));
                }
            } else {
                a.stay = Stay::Queued(a.stay.remaining(now));
                if a.level == InterruptionLevel::Banner && a.expires <= now {
                    self.notices
                        .push(Notice::ended(&a.snapshot, AlertEndReason::Expired));
                    return false;
                }
            }
            true
        });
        self.update_return(now);
    }
}
