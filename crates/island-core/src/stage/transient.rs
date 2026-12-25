use super::*;

pub(super) struct Pin {
    id: ActivityId,
    pub root: Option<Box<TransientRoot>>,
    origin: Rect,
    work_area: Option<(Point, Point)>,
    attached: bool,
    side: bool,
    reserve_height: f32,
    pub(super) direct: bool,
    notify_layout: bool,
    reported: Option<Size>,
}

impl Pin {
    pub fn center_offset(&self) -> Option<Point> {
        self.work_area
            .map(|(_, pivot)| Point::new(0.5 - pivot.x, 0.5 - pivot.y))
    }

    fn work_pivot(&self, work: Rect) -> Option<Point> {
        let (align, pivot) = self.work_area?;
        // 只为最小轮廓向内避让。直接给位置弹簧提供定位点，避免从不同尺寸的中心反算时跨过半像素。
        let at = |start: f32, length: f32, a: f32, p: f32| {
            let room = (length - 16.).max(1.);
            let min = MIN_COMPACT.height.min(room);
            let inset = min * p;
            start + (length - room) * 0.5 + (room * a).clamp(inset, inset + (room - min))
        };
        Some(Point::new(
            at(work.x, work.width, align.x, pivot.x),
            at(work.y, work.height, align.y, pivot.y),
        ))
    }

    fn gap(&self) -> f32 {
        if self.attached { 6. } else { 12. }
    }

    pub fn available(&self, viewport: Viewport) -> Size {
        let work = viewport.work;
        let r = self.origin;
        let mut w = work.width - 16.;
        let mut h = work.height - 16.;
        let margin = crate::TOP_MARGIN + self.gap();
        if let Some((align, pivot)) = self.work_area {
            // 定位点两侧都要容得下支点分出的部分。
            let limit = |length: f32, a: f32, p: f32| {
                let fraction = if a < p {
                    a / p
                } else if a > p {
                    (1. - a) / (1. - p)
                } else {
                    1.
                };
                (length * fraction).max(MIN_COMPACT.height).min(length)
            };
            w = limit(w, align.x, pivot.x);
            h = limit(h, align.y, pivot.y);
        } else if self.side {
            w = w.min((r.x - work.x).max(work.right() - r.right()) - margin);
        } else {
            let room = (r.y - work.y).max(work.bottom() - r.bottom()) - margin;
            // 外部矩形可能占满整屏。两侧都放不下胶囊时允许覆盖，岛上来源仍须避让。
            if self.attached || room >= 34. {
                h = h.min(room);
            }
        }
        Size::new(w.max(1.), h.max(1.))
    }

    pub fn place(&self, viewport: Viewport, size: Size) -> Rect {
        let work = viewport.work;
        let r = self.origin;
        if let Some((_, pivot)) = self.work_area {
            let point = self.work_pivot(work).expect("工作区定位点");
            return Rect::new(
                point.x - size.width * pivot.x,
                point.y - size.height * pivot.y,
                size.width,
                size.height,
            );
        }
        let center = r.midpoint();
        if self.side {
            let left = center.x < work.midpoint().x;
            return viewport.side_rect(r, center.y, size, left, false);
        }
        let gap = self.gap();
        let below = work.bottom() - r.bottom();
        let above = below < r.y - work.y
            && (self.root.is_some() || below < self.reserve_height + gap + crate::TOP_MARGIN);
        let y = if above {
            r.y - gap - size.height
        } else {
            r.bottom() + gap
        };
        viewport.fit_rect(center.x - size.width * 0.5, y, size)
    }
}

impl<M: TextMeasurer> Stage<M> {
    pub(super) fn work_pivot(&self) -> Option<Point> {
        self.pin.as_ref()?.work_pivot(self.viewport.work)
    }

    /// 主窗口提供本次发布的身份，窗口层只在身份改变时解析锚点。
    pub fn transient(&self) -> Option<&ActivityId> {
        self.arbiter.transient.as_ref().map(|t| &t.id)
    }

    pub(super) fn transient_anchor(&self) -> Option<&TransientAnchor> {
        self.arbiter.transient.as_ref().map(|t| &t.anchor)
    }

    fn transient_blocked(&self) -> bool {
        self.menu_open() || self.navigating() || self.pointer_captured()
    }

    /// 开窗前先检查来源和渠道，避免被抑制的请求唤出按需单元。
    pub fn allows_transient(&mut self, snapshot: &TransientSnapshot, now: Duration) -> bool {
        self.expire_scene(now);
        self.collect_notices();
        !self.transient_blocked() && self.arbiter.allows_transient(snapshot)
    }

    pub(super) fn source_anchor(&self, source: &TransientAnchor) -> Option<Anchor> {
        match source {
            TransientAnchor::Dock => Some(Anchor::Dock),
            TransientAnchor::Activity(id) => Some(self.activity_anchor(id)),
            _ => None,
        }
    }

    /// 预检只读来源簇。折叠和按需单元先用整条胶囊选屏，交接后再取实际单元。
    pub fn transient_source(&self, source: &TransientAnchor) -> Option<Rect> {
        let anchor = self.source_anchor(source)?;
        let target = self
            .last_targets
            .iter()
            .find(|t| t.id == BlobId::Anchor(anchor))?;
        if let TransientAnchor::Activity(id) = source
            && target.segments.len() > 1
            && let Some(segment) = target
                .segments
                .iter()
                .find(|s| matches!(&s.owner, Owner::Activity(a) if a == id))
        {
            let center = target.rect.midpoint();
            let r = crate::motion::translated(segment.rect, center.x, center.y);
            // 只沿主轴对准单元；净距从整条胶囊的外缘起算。
            return Some(if self.vertical(anchor) {
                Rect::new(target.rect.x, r.y, target.rect.width, r.height)
            } else {
                Rect::new(r.x, target.rect.y, r.width, target.rect.height)
            });
        }
        Some(target.rect)
    }

    pub(super) fn reveal_transient_source(&mut self) {
        if let Some(TransientAnchor::Activity(id)) = self.transient_anchor()
            && self.reveal_activity(id.clone()) == Anchor::Dock
        {
            self.arbiter.dock_hover(
                self.over_dock()
                    || self.more_open_at(Anchor::Dock)
                    || self.awaiting_pointer.contains_key(&Anchor::Dock),
                self.now,
            );
        }
    }

    pub fn is_transient(&self) -> bool {
        self.pin.is_some()
    }

    pub fn dismiss_transient(&mut self, now: Duration) {
        if self.transient().is_some() {
            self.next_interaction();
            self.now = self.now.max(now);
            self.arbiter.end_transient();
            self.arbiter.reconcile(self.now);
            self.sync(None);
        }
    }

    fn apply_transient(
        &self,
        child: &mut Self,
        snapshot: &mut TransientSnapshot,
        origin: Rect,
        now: Duration,
    ) {
        let first = child.pin.is_none();
        if first {
            // 初次发布从来源长出，不能从新 Stage 的顶部 Idle 飞来。
            let source = self.source_anchor(&snapshot.anchor);
            child.bodies.clear();
            child.last_targets.clear();
            child.pin = Some(Pin {
                id: snapshot.id.clone(),
                root: None,
                origin,
                work_area: match snapshot.anchor {
                    TransientAnchor::WorkArea { align, pivot } => Some((align, pivot)),
                    _ => None,
                },
                attached: source.is_some(),
                side: source.is_some_and(|a| self.vertical(a)),
                // 自定义高度首发就选更宽裕的一侧；旧分栏仍先为 XL 预留空间。
                reserve_height: if snapshot.views.expanded.height.is_some() {
                    f32::INFINITY
                } else {
                    ExpandedSize::Xl.dimensions(f32::MAX).1
                },
                direct: snapshot.initial != TransientStart::Compact,
                notify_layout: snapshot.notify_layout,
                reported: None,
            });
        }
        let pin = child.pin.as_mut().expect("已锁定锚点");
        // 同一次发布只扩大预留，切回默认高度时不把胶囊和展开体翻到另一侧。
        if let Some(height) = snapshot.views.expanded.height {
            pin.reserve_height = pin.reserve_height.max(height);
        }
        pin.root = snapshot.root.take();
        // 子窗口复用单元的内容轨道和输入路由；首次直达在布局前确定展开位，绝不提交胶囊帧。
        let content = Box::new(ActivitySnapshot {
            id: snapshot.id.clone(),
            channel: DEFAULT_ACTIVITY_CHANNEL.into(),
            priority: 50,
            active: false,
            prevent_auto_hide: false,
            accent: snapshot.accent,
            views: std::mem::take(&mut snapshot.views),
        });
        if first && pin.direct {
            child.now = now;
            child.arbiter.command(HostCommand::Upsert(content), now);
            child.arbiter.click_activity(&snapshot.id, now);
            child.sync(None);
            child.pending_editor = child.autofocus(Anchor::Dock);
        } else {
            child.handle(Input::Command(HostCommand::Upsert(content)), now);
        }
    }

    /// 试绘失败返回 Err，交互已变化返回 Ok(false)。两者都保留原展开位。
    pub fn try_publish_transient<E>(
        &mut self,
        child: &mut Self,
        mut snapshot: Box<TransientSnapshot>,
        origin: Rect,
        now: Duration,
        draw: impl FnOnce(&Self) -> Result<bool, E>,
    ) -> Result<bool, E> {
        child.set_reduced_motion(self.reduced, now);
        self.apply_transient(child, &mut snapshot, origin, now);
        child.advance(0., now);
        if !draw(child)? {
            // 即使试绘的是胶囊，前台切换或新操作也会撤销同批中迟到的直达授权。
            self.next_interaction();
            self.events.push(StageEvent::TransientEnded(snapshot.id));
            return Ok(false);
        }
        let id = snapshot.id.clone();
        self.handle(Input::Command(HostCommand::Transient(snapshot)), now);
        if let Some(active) = &mut self.arbiter.transient
            && active.id == id
        {
            // 首帧视图已移入子窗口；交接后即占住来源展开位，避免同批其他岛更新时提前恢复 banner。
            active.expanded = child.arbiter.decision().expanded(Anchor::Dock).is_some();
            active.pending = None;
            return Ok(true);
        }
        Ok(false)
    }

    /// 独立窗口只承载这一次发布。原始锚点按岛在该屏上的当前缩放比例换算。
    /// 交互和更新在同一 UI 线程合并，返回 false 后仅需推进退场动画。
    pub fn sync_transient(&mut self, child: &mut Self, origin: Rect, now: Duration) -> bool {
        self.expire_scene(now);
        let mut moved = false;
        let mut reposition = false;
        if let Some(pin) = &mut child.pin {
            if self.transient() != Some(&pin.id) {
                child.retire_transient(now);
                return false;
            }
            if child.arbiter.decision().dock.is_empty() {
                self.dismiss_transient(now);
                return false;
            }
            moved = std::mem::replace(&mut pin.origin, origin) != origin;
            if moved && pin.reported.is_none() {
                // 隐藏试绘只用于选屏和验证。交接后从实际唤出的单元起步，不继承整条 Dock 的几何。
                child.bodies.clear();
                child.last_targets.clear();
                child.content.discard_expansion();
            } else {
                reposition = moved;
            }
        }
        let Some(active) = &mut self.arbiter.transient else {
            return false;
        };
        child.set_reduced_motion(self.reduced, now);
        if let Some(mut snapshot) = active.pending.take() {
            self.apply_transient(child, &mut snapshot, origin, now);
        } else if moved {
            child.sync(None);
        }
        if reposition {
            child.snap_to_viewport(None);
        }
        child.sync_canvas_hover();
        let active = self.arbiter.transient.as_mut().expect("已核对发布");
        let pin = child.pin.as_mut().expect("已锁定锚点");
        let available = pin.available(child.viewport);
        let first = pin.reported.is_none();
        if pin.reported.replace(available) != Some(available) && pin.notify_layout {
            self.events
                .push(StageEvent::TransientLayout(active.id.clone(), available));
        }
        // 直达与点按都只回执一次，首次可用尺寸始终先于展开回执。
        if (first || !active.expanded) && child.arbiter.decision().expanded(Anchor::Dock).is_some()
        {
            self.events
                .push(StageEvent::TransientExpanded(active.id.clone()));
            if !active.expanded {
                active.expanded = true;
                self.arbiter.reconcile(self.now);
                self.sync(None);
            }
        }
        // 渠道和代次只由主窗口判定。子窗口不发布常驻呈现、停放记录或诊断。
        for mut event in child.drain_events() {
            match &mut event {
                StageEvent::Click { serial, .. }
                | StageEvent::ButtonHold { serial, .. }
                | StageEvent::SliderCommit { serial, .. } => {
                    *serial = self.next_interaction();
                    self.interaction_anchor = self
                        .transient_anchor()
                        .and_then(|source| self.source_anchor(source))
                        .or(Some(Anchor::Dock));
                }
                StageEvent::PageChanged(_)
                | StageEvent::CanvasHover(_)
                | StageEvent::TextEditor(_) => {}
                _ => continue,
            }
            self.events.push(event);
        }
        true
    }

    fn retire_transient(&mut self, now: Duration) {
        if let Some(Owner::Activity(id)) = self.arbiter.decision().dock.first().cloned() {
            self.handle(Input::CaptureLost, now);
            self.handle(Input::Command(HostCommand::End(id)), now);
        }
    }

    pub(super) fn transient_input(&mut self, input: &Input) -> bool {
        let dismiss = matches!(
            input,
            Input::OutsideDown | Input::CancelInteraction | Input::Key(NavigationKey::Escape)
        );
        if self.is_transient() {
            // 编辑失焦直接退场。直达没有可供收起的胶囊。
            if dismiss
                || matches!(input, Input::EndNavigation) && self.editing()
                || matches!(input, Input::Down(p, _) if self.frame.hit(*p).is_none())
            {
                self.retire_transient(self.now);
                return true;
            }
            return matches!(input, Input::Down(_, Gesture::Right | Gesture::AltLeft))
                || matches!(input, Input::Wheel { .. })
                    && self.arbiter.decision().expanded(Anchor::Dock).is_none();
        }
        if let Input::Command(HostCommand::Transient(snapshot)) = input
            && self.transient_blocked()
        {
            self.events
                .push(StageEvent::TransientEnded(snapshot.id.clone()));
            return true;
        }
        if self.transient().is_some()
            && (dismiss || matches!(input, Input::BeginNavigation | Input::Down(..)))
        {
            self.dismiss_transient(self.now);
            // Esc 只结束当前临时岛；岛外按下仍要交给桌面收起其他用户展开。
            return dismiss && !matches!(input, Input::OutsideDown);
        }
        false
    }

    pub(super) fn transient_targets(&mut self) -> Vec<Target> {
        let Some(Owner::Activity(id)) = self.arbiter.decision().dock.first() else {
            return Vec::new();
        };
        let owner = Owner::Activity(id.clone());
        let pin = self.pin.as_ref().expect("临时岛已锁定锚点");
        let offset = pin.center_offset().unwrap_or_default();
        // 胶囊也要能从同一支点展开；其他来源沿用原来的工作区宽度上限。
        let width = if pin.work_area.is_some() {
            pin.available(self.viewport).width
        } else {
            self.viewport.work.width - 16.
        };
        let form = Form::compact(
            CompactKind::Segment {
                first: true,
                last: true,
            },
            (width - 8.).max(0.),
        );
        let compact = (!pin.direct).then(|| self.layout(&owner, form, None));
        let pin = self.pin.as_ref().expect("临时岛已锁定锚点");
        let start = match &compact {
            Some(c) => pin.place(self.viewport, Size::new(c.size.width + 8., 34.)),
            None if pin.attached => pin.origin,
            None => pin.place(self.viewport, Size::new(34., 34.)),
        };
        let (id, form, layout, rect, radius) =
            if let Some(Owner::Activity(id)) = self.arbiter.decision().expanded(Anchor::Dock) {
                let tier = self
                    .arbiter
                    .activity(id)
                    .expect("临时岛有对应的快照")
                    .views
                    .expanded
                    .size;
                let form = Form::Expanded(tier);
                let card = self.layout(&owner, form, None);
                let rect = self
                    .pin
                    .as_ref()
                    .expect("临时岛已锁定锚点")
                    .place(self.viewport, card.size);
                let radius = card.radius;
                (BlobId::Expanded(Anchor::Dock), form, card, rect, radius)
            } else {
                (
                    BlobId::Anchor(Anchor::Dock),
                    form,
                    compact.expect("直达临时岛不经过胶囊"),
                    start,
                    start.height * 0.5,
                )
            };
        let center = Point::new(offset.x * rect.width, offset.y * rect.height);
        vec![Target {
            taskbar_slot: None,
            id,
            radius,
            rect,
            origin: Some(start),
            segments: vec![SegmentPlan {
                form,
                accent: self.accent(&owner),
                owner,
                rect: Rect::around(center, layout.size),
                layout,
            }],
            absorbed: false,
            anchor: false,
            z: (u8::from(!id.dock()), 0),
            stroke: None,
        }]
    }
}
