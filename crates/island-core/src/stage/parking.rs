use super::*;

impl<M: TextMeasurer> Stage<M> {
    /// 占位只跟随已提交的位置，不能在拖动预览时重排系统按钮。
    pub fn committed_dock_position(&self) -> DockPosition {
        self.dock_drag
            .as_ref()
            .map_or(self.dock_position, |d| d.original)
    }

    pub(super) fn taskbar(&self, v: Viewport) -> Option<&Taskbar> {
        self.taskbars.iter().find(|bar| {
            let r = bar.bounds;
            let center = r.midpoint();
            (r.bottom() - v.monitor.bottom()).abs() < 1.
                && (r.y - v.work.bottom()).abs() < 1.
                && v.monitor.contains(center.x, center.y)
        })
    }

    pub fn taskbar_slot(&self) -> Option<Rect> {
        if !self.dock_position.taskbar() {
            return None;
        }
        self.taskbar(self.anchor_viewport(Anchor::Dock))?
            .slot(self.dock_position)
    }

    pub fn set_taskbars(&mut self, bars: Vec<Taskbar>) {
        if self.taskbars == bars {
            return;
        }
        let old = self.taskbar_slot();
        self.taskbars = bars;
        if self.dock_drag.is_some()
            && let Some(p) = self.cursor
        {
            self.move_dock(p);
        }
        if self.taskbar_slot() != old {
            self.retry_displaced();
            self.sync_parking();
            // 托盘变宽、按钮增多时必须在本帧避开新控件，不能带着旧宽度弹过去。
            self.snap_to_viewport(Some(Anchor::Dock));
        }
    }

    pub(super) fn has_top_bar(&self, v: Viewport) -> bool {
        self.top_bars.iter().any(|bar| {
            let center = bar.midpoint();
            (bar.y - v.monitor.y).abs() < 1. && v.monitor.contains(center.x, center.y)
        })
    }

    pub(super) fn dock_top(&self, v: Viewport) -> f32 {
        if self.dock_position.edge() == DockEdge::Top && self.has_top_bar(v) {
            v.monitor.y
        } else {
            v.work.y
        }
    }

    pub fn top_bar_slot(&self) -> Option<Rect> {
        if self.dock_position.edge() != DockEdge::Top {
            return None;
        }
        let v = self.anchor_viewport(Anchor::Dock);
        (self.has_top_bar(v) && v.work.y > v.monitor.y).then(|| {
            Rect::new(
                v.monitor.x,
                v.monitor.y,
                v.monitor.width,
                v.work.y - v.monitor.y,
            )
        })
    }

    pub fn set_top_bars(&mut self, bars: Vec<Rect>) {
        if self.top_bars == bars {
            return;
        }
        let was_active = self.dock_position.edge() == DockEdge::Top
            && self.has_top_bar(self.anchor_viewport(Anchor::Dock));
        self.top_bars = bars;
        // 即使预览在另一条边，原屏贴顶也要丢弃旧坐标，避免取消拖动时复用。
        if self.tracked_close_buttons().is_none() {
            self.avoidance = Default::default();
        }
        if self.dock_drag.is_some()
            && let Some(p) = self.cursor
        {
            self.move_dock(p);
        }
        let active = self.dock_position.edge() == DockEdge::Top
            && self.has_top_bar(self.anchor_viewport(Anchor::Dock));
        if active != was_active {
            self.retry_displaced();
            self.sync_parking();
            self.snap_to_viewport(Some(Anchor::Dock));
        }
    }

    pub(super) fn dock_position_rect(
        &self,
        position: DockPosition,
        viewport: Viewport,
        size: Size,
    ) -> Rect {
        let mut rect = position.rect(viewport, size);
        if position.edge() == DockEdge::Top && self.has_top_bar(viewport) {
            rect.y = viewport.monitor.y;
        }
        rect
    }

    pub(super) fn dock_rect(&self, viewport: Viewport, size: Size) -> Rect {
        let Some(slot) = self.taskbar_slot().filter(|r| size.width <= r.width) else {
            if !self.dock_bar
                && self.dock_drag.is_none()
                && let Some(p) = self.avoidance.destination
            {
                return viewport.fit_rect(p.x, p.y, size);
            }
            return self.dock_position_rect(self.dock_position, viewport, size);
        };
        let x = if self.dock_position == DockPosition::TaskbarLeft {
            slot.x
        } else {
            slot.right() - size.width
        };
        let y = slot.midpoint().y - size.height * 0.5;
        Rect::new(x, y, size.width, size.height)
    }

    // Idle 和隐藏时仍按同一侧对齐保底吸附区。
    fn idle_zone(&self) -> Rect {
        let size = if self.dock_position.edge().vertical() {
            Size::new(MIN_COMPACT.height, MIN_COMPACT.width)
        } else {
            MIN_COMPACT
        };
        self.dock_rect(self.viewport, size).outset(16.)
    }

    // 方向属于每条胶囊；同一屏可以同时存在横排 Dock 和竖排脱离 Blob。
    pub(super) fn edge(&self, anchor: Anchor) -> Option<DockEdge> {
        match anchor {
            Anchor::Dock => Some(self.dock_position.edge()),
            Anchor::More(_) => None,
            Anchor::Detached(id) => match &self.drag {
                Some(d) if d.id == id => d.edge,
                _ => self.placements.get(&id)?.placement.edge,
            },
        }
    }

    pub(super) fn vertical(&self, anchor: Anchor) -> bool {
        self.edge(anchor).is_some_and(DockEdge::vertical)
    }

    pub(super) fn monitor_at(&self, p: Point) -> (Option<u32>, Viewport) {
        self.monitors
            .iter()
            .find(|(_, v)| v.monitor.contains(p.x, p.y))
            .map_or((None, self.viewport), |&(id, v)| (Some(id), v))
    }

    pub(super) fn anchor_viewport(&self, anchor: Anchor) -> Viewport {
        let Anchor::Detached(id) = anchor else {
            return self
                .dock_drag
                .as_ref()
                .map_or(self.viewport, |d| d.viewport);
        };
        if let Some(park) = self.parks.get(&id)
            && park.flight == Flight::Drag
        {
            return self.monitor_at(self.cursor.unwrap_or(park.center)).1;
        }
        // 暂时拔屏只改变实际停放点，保留原屏标识，接回后自动恢复。
        let monitor = self.placements.get(&id).and_then(|g| g.placement.monitor);
        self.monitors
            .iter()
            .find(|(id, _)| Some(*id) == monitor)
            .or_else(|| self.monitors.first())
            .map_or(self.viewport, |&(_, v)| v)
    }

    pub(super) fn return_to_dock(&mut self, group: GroupId) {
        self.return_groups(|id, _| id == group);
    }

    pub(super) fn return_members(&mut self, members: Vec<ActivityId>) {
        let selected: std::collections::HashSet<_> = members.into_iter().collect();
        // 偏好快照可能落后于拖动合体；新增了未选成员的组留待刷新后再操作。
        self.return_groups(|_, group| group.members.iter().all(|id| selected.contains(id)));
    }

    fn return_groups(&mut self, selected: impl Fn(GroupId, &DetachedGroup) -> bool) {
        let mut members = Vec::new();
        let mut groups = Vec::new();
        for (id, saved) in self.placements.extract_if(.., |id, g| selected(*id, g)) {
            groups.push(id);
            members.extend(saved.members);
        }
        if groups.is_empty() {
            return;
        }
        // 仅已记忆的组不参与本次 Dock 排序，也无需重算桌面布局。
        members.retain(|id| self.arbiter.enabled(id));
        if members.is_empty() {
            self.publish_placements();
            return;
        }
        if matches!(&self.arbiter.decision().expanded, Some(Owner::Activity(id)) if members.contains(id))
        {
            self.arbiter.close(self.now);
            self.stationary_click = None;
        }
        // 尚未松手的撕出单元仍在原 Placement 中，归位时连同其临时 Blob 一起接回。
        if let Some(drag) = self
            .drag
            .take_if(|d| d.members.iter().any(|id| members.contains(id)))
            && !groups.contains(&drag.id)
        {
            groups.push(drag.id);
        }
        self.arbiter.insert_in_dock(&members, None);
        for id in groups {
            self.merge_group(id, Anchor::Dock);
        }
        self.update_parking();
        self.publish_placements();
        self.sync(None);
    }

    pub(super) fn merge_group(&mut self, id: GroupId, target: Anchor) {
        // 归位即唤出并重新计时。异屏归位没有合体飞行，按需单元也要在归还前可见。
        if target == Anchor::Dock {
            self.dock_bar = false;
            self.dock_hide_at = None;
        }
        let Some(body) = self.bodies.iter_mut().find(|b| {
            b.id == BlobId::Anchor(Anchor::Detached(id)) && b.presence != Presence::Retiring
        }) else {
            return;
        };
        // 异屏归位（含目标屏无处停放）时在原地退场；同 Key 的墨迹也不能跨屏飞行。
        if target == Anchor::Dock
            && self.monitors.len() > 1
            && !self
                .viewport
                .monitor
                .contains(body.geom.x.value, body.geom.y.value)
        {
            for segment in &body.segments {
                self.content.forget_owner(&segment.owner);
            }
        } else {
            body.merge_into = Some(target);
        }
    }

    pub(super) fn prune_members(&mut self, mut members: Vec<ActivityId>) {
        // 卸载由宿主核实；处理旧请求时再排除已重新发布的成员（包括关闭的 Channel）。
        members.retain(|id| self.arbiter.activity(id).is_none());
        if self.remove_saved_members(&members) {
            // 整条平移也携带未活跃成员，避免松手时重新写回已清理的记录。
            if let Some(drag) = &mut self.drag {
                drag.members.retain(|id| !members.contains(id));
            }
            self.publish_placements();
        }
    }

    pub(super) fn publish_placements(&mut self) {
        self.events.push(StageEvent::Placements(
            self.placements.values().cloned().collect(),
        ));
    }

    pub(super) fn new_group(&mut self) -> GroupId {
        self.order += 1;
        GroupId(self.order)
    }

    pub(super) fn restore_group(&mut self, mut group: DetachedGroup) {
        let mut seen = std::collections::HashSet::new();
        group.members.retain(|id| seen.insert(id.clone()));
        if group.members.is_empty() {
            return;
        }
        let key = self
            .placements
            .iter()
            .find(|(_, p)| p.members == group.members)
            .map(|(&k, _)| k)
            .unwrap_or_else(|| self.new_group());
        self.remove_saved_members(&group.members);
        self.placements.insert(key, group);
    }

    pub(super) fn remove_saved_members(&mut self, members: &[ActivityId]) -> bool {
        let mut changed = false;
        self.placements.retain(|_, group| {
            let before = group.members.len();
            group.members.retain(|id| !members.contains(id));
            changed |= before != group.members.len();
            !group.members.is_empty()
        });
        changed
    }

    // Dock 离开后重试曾被挤开的原始落点；其余停放点继续占位。
    pub(super) fn retry_displaced(&mut self) {
        for park in self.parks.values_mut() {
            if let Some((screen, saved)) = park.requested
                && screen == self.viewport
                && park.center.distance(screen.parked(saved, park.size)) > 0.01
            {
                park.requested = None;
            }
        }
    }

    pub(super) fn dock_zone(&self) -> Rect {
        self.body(&BlobId::Anchor(Anchor::Dock))
            .filter(|b| b.owner.is_some() && b.hidden.target > 0.)
            .map_or_else(
                || self.idle_zone(),
                |b| b.contour(self.reduced).rect().outset(16.),
            )
    }

    pub(super) fn sync_parking(&mut self) {
        self.update_parking();
        self.sync(None);
    }

    pub(super) fn update_parking(&mut self) {
        if self
            .drag
            .as_ref()
            .is_some_and(|d| !d.members.iter().any(|id| self.arbiter.enabled(id)))
        {
            self.drag = None;
        }
        if let Some(d) = &self.drag
            && let Some(p) = self.parks.get_mut(&d.id)
        {
            p.members = d
                .members
                .iter()
                .filter(|id| self.arbiter.enabled(id))
                .cloned()
                .collect();
        }
        let mut groups: Vec<_> = self
            .placements
            .iter()
            .map(|(&k, g)| {
                let active: Vec<_> = g
                    .members
                    .iter()
                    .filter(|id| {
                        self.arbiter.enabled(id)
                            && self.drag.as_ref().is_none_or(|d| !d.members.contains(id))
                    })
                    .cloned()
                    .collect();
                (k, g.placement, active)
            })
            .filter(|(_, _, m)| !m.is_empty())
            .collect();
        groups.sort_by_key(|(id, ..)| self.parks.get(id).map_or(u64::MAX, |p| p.reservation));
        self.parks.retain(|id, _| {
            self.drag.as_ref().is_some_and(|d| d.id == *id) || groups.iter().any(|(k, ..)| k == id)
        });
        let old: Vec<_> = self.arbiter.detached().map(|a| a.id.clone()).collect();
        for id in old {
            self.arbiter.park(&id, false);
        }
        for id in groups
            .iter()
            .flat_map(|(_, _, m)| m)
            .chain(self.drag.iter().flat_map(|d| &d.members))
        {
            self.arbiter.park(id, true);
        }
        self.arbiter.reconcile(self.now);
        let dock = self.owners(Anchor::Dock);
        let zone = if dock.is_empty() {
            self.idle_zone()
        } else {
            let (_, size) = self.capsule(Anchor::Dock, dock, None);
            self.dock_rect(self.viewport, size).outset(16.)
        };
        let mut resting = Vec::new();
        let mut changed = Vec::new();
        for (key, placement, members) in groups {
            let owners = members.iter().cloned().map(Owner::Activity).collect();
            let (_, size) = self.capsule(Anchor::Detached(key), owners, None);
            let viewport = self.anchor_viewport(Anchor::Detached(key));
            let request = (viewport, placement);
            if let Some(park) = self.parks.get_mut(&key)
                && park.requested == Some(request)
                && park.size == size
                && clamp_parked(viewport, zone, park.center, size, &resting, placement.edge)
                    == Some(park.center)
            {
                park.members = members;
                resting.push(Rect::around(park.center, size));
            } else {
                changed.push((key, request, members, size));
            }
        }
        for (key, request, members, size) in changed {
            let wanted = request.0.parked(request.1, size);
            if let Some(center) =
                clamp_parked(request.0, zone, wanted, size, &resting, request.1.edge)
            {
                resting.push(Rect::around(center, size));
                self.order += 1;
                let park = self.parks.entry(key).or_insert_with(|| Park {
                    members: Vec::new(),
                    size,
                    center,
                    requested: None,
                    flight: Flight::Queued,
                    reservation: self.order,
                    order: self.order,
                });
                park.center = center;
                park.size = size;
                park.requested = Some(request);
                park.members = members;
            } else {
                self.parks.remove(&key);
                for id in members {
                    self.arbiter.park(&id, false);
                }
            }
        }
        // 单元离席即失去轮换焦点，切回常驻或重新加入原组时按当前顺序显示。
        self.focus.retain(|anchor, member| match anchor {
            Anchor::More(_) => false,
            Anchor::Dock => self
                .arbiter
                .decision()
                .dock
                .contains(&Owner::Activity(member.clone())),
            Anchor::Detached(id) => self
                .parks
                .get(id)
                .is_some_and(|p| p.members.contains(member)),
        });
        self.start_restores();
        self.arbiter.reconcile(self.now);
    }

    fn start_restores(&mut self) -> bool {
        let restoring = self
            .parks
            .values()
            .filter(|p| p.flight == Flight::Restoring)
            .count();
        let mut started = false;
        for _ in restoring..4 {
            let Some(p) = self
                .parks
                .values_mut()
                .filter(|p| p.flight == Flight::Queued)
                .min_by_key(|p| p.reservation)
            else {
                break;
            };
            p.flight = Flight::Restoring;
            started = true;
        }
        started
    }

    pub(super) fn finish_flights(&mut self) {
        let mut changed = false;
        if let Some(d) = &mut self.drag {
            d.sampled = true;
            if d.minimal
                && self
                    .bodies
                    .iter()
                    .any(|b| b.id == BlobId::Anchor(Anchor::Detached(d.id)) && !b.bridge.connected)
            {
                d.minimal = false;
                changed = true;
            }
        }
        for (&id, p) in &mut self.parks {
            if matches!(p.flight, Flight::Restoring | Flight::Release)
                && self
                    .bodies
                    .iter()
                    .any(|b| b.id == BlobId::Anchor(Anchor::Detached(id)) && b.geom.settled())
            {
                p.flight = Flight::Parked;
                self.order += 1;
                p.order = self.order;
                changed = true;
            }
        }
        let mut handoff = false;
        for i in 0..self.bodies.len() {
            let b = &self.bodies[i];
            if let Some(a) = b.merge_into
                && b.geom.settled()
                && self
                    .body(&BlobId::Anchor(a))
                    .is_none_or(|b| b.geom.settled())
            {
                let b = &mut self.bodies[i];
                b.merge_into = None;
                b.opacity.snap(0.);
                b.bridge_motion = BridgeMotion::Resting;
                handoff = true;
            }
        }
        if self.start_restores() || changed || handoff {
            self.sync_content(None, handoff.then_some(self.now), None);
        }
    }
}
