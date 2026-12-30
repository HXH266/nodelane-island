use super::*;

// Preserve the attachment's near edge while growing or shrinking its silhouette.
fn at_attachment_edge(mut slot: Rect, expansion: Rect, anchor: Point, side: bool) -> Rect {
    if side {
        slot.x = if expansion.midpoint().x < anchor.x {
            expansion.right() - slot.width
        } else {
            expansion.x
        };
        return slot;
    }
    slot.y = if expansion.midpoint().y < anchor.y {
        expansion.bottom() - slot.height
    } else {
        expansion.y
    };
    slot
}

impl Target {
    // 侧边读数与 peek 也用 Expanded Blob，但不占用用户展开位。
    pub(super) fn expansion(&self) -> Option<(Anchor, &Owner)> {
        let BlobId::Expanded(anchor) = self.id else {
            return None;
        };
        let segment = &self.segments[0];
        matches!(segment.form, Form::Expanded(_)).then_some((anchor, &segment.owner))
    }

    fn peek(&self) -> Option<&Owner> {
        let first = self.segments.first()?;
        (matches!(first.owner, Owner::Alert(_)) && !matches!(first.form, Form::Expanded(_)))
            .then_some(&first.owner)
    }
}

impl<M: TextMeasurer> Stage<M> {
    pub(super) fn metrics(&self) -> CapsuleMetrics {
        LayoutMetrics::get(self.theme.as_deref()).capsule
    }

    fn expanded_limits(&self, owner: &Owner, tier: ExpandedSize) -> Size {
        if let Some(pin) = &self.pin {
            let mut limits = pin.available(self.viewport, &self.metrics());
            if pin.root.is_none() {
                // 档位按屏宽再扣 32 DIP，补回这部分，避免重复扣除来源和工作区边距。
                limits.width = (limits.width + 32.).min(self.viewport.monitor.width);
            }
            return limits;
        }
        // 提醒与 Activity 均按本次仲裁所属屏幕布局，迁移前后的两种呈现共用约束。
        let anchor = self
            .arbiter
            .decision()
            .expansions()
            .find_map(|(a, o)| (o == owner).then_some(a))
            .expect("展开内容有对应锚点");
        let viewport = self.anchor_viewport(anchor);
        let work = viewport.work;
        // 档位另扣 32 DIP 屏幕留白；按锚点实际厚度给展开方向留位。
        let c = self.metrics();
        let mut thickness = if self.arbiter.decision().members(anchor).is_empty() {
            c.idle_height
        } else {
            c.compact_height
        };
        if let Some((_, slot)) = self.anchor_taskbar(anchor) {
            thickness = thickness.min(slot.height);
        }
        let reserve = thickness + c.attachment_gap;
        let (width, height) = if self.vertical(anchor) {
            (work.width + 16. - reserve, work.height - 16.)
        } else {
            (work.width + 16., work.height - 16. - reserve)
        };
        // 内置档位在矮屏优先保留正文，可以遮住锚点；主题自定高度时按实际剩余空间压缩。
        let minimum = if LayoutMetrics::get(self.theme.as_deref())
            .tier(tier)
            .height
            .is_some()
        {
            1.
        } else {
            100.
        };
        Size::new(
            viewport.monitor.width.min(width.max(33.)),
            height.max(minimum),
        )
    }

    pub(super) fn layout(
        &mut self,
        owner: &Owner,
        form: Form,
        omit: Option<ExpandedSize>,
    ) -> Arc<Layout> {
        self.layout_for(owner, form, omit, &self.metrics())
    }

    pub(super) fn layout_for(
        &mut self,
        owner: &Owner,
        form: Form,
        omit: Option<ExpandedSize>,
        metrics: &CapsuleMetrics,
    ) -> Arc<Layout> {
        if matches!(form, Form::Overflow(_) | Form::Selector) {
            if metrics.segment_cross() < self.more.size.width {
                return Arc::new(layout::more(&self.measurer, metrics.segment_cross()));
            }
            return self.more.clone();
        }
        // 同屏换向也会交换锚点占用的轴；迁移时省略哪些 Key 同样取决于展开体的可用宽高。
        let limits = match (form, omit) {
            (Form::Expanded(tier), _) | (_, Some(tier)) => self.expanded_limits(owner, tier),
            _ => Size::default(),
        };
        let key = LayoutKey {
            owner: owner.clone(),
            form,
            omit,
            expanded_limits: [limits.width.to_bits(), limits.height.to_bits()],
            // 主轴上限已在 Form；换向、换屏或任务栏限高还会改变横截面和 Minimal。
            capsule_limits: match form {
                Form::Minimal | Form::Icon => [metrics.minimal_width, metrics.minimal_height],
                Form::Expanded(_) => [0., 0.],
                _ => [metrics.compact_height, metrics.segment_cross()],
            }
            .map(f32::to_bits),
        };
        if let Some(layout) = self.cache.get(&key) {
            return layout.clone();
        }
        // 仅重排锚点时需要展开体中实际可见的 Key，直接复用对应档位的布局。
        let expanded = omit.map(|tier| self.layout(owner, Form::Expanded(tier), None));
        let v = match owner {
            Owner::Overflow(_) => unreachable!("宿主入口没有插件视图"),
            Owner::Activity(id) => {
                &self
                    .arbiter
                    .activity(id)
                    .expect("visible Activity has a snapshot")
                    .views
            }
            Owner::Alert(id) => {
                &self
                    .arbiter
                    .alert(id)
                    .expect("visible Alert has a snapshot")
                    .0
                    .views
            }
        };
        let prune = expanded.as_deref();
        let context = layout::Context {
            text: &self.measurer,
            theme: self.theme.as_ref(),
            accent: self.accent(owner),
        };
        let layout = Arc::new(match form {
            Form::Expanded(tier) => {
                let scroll = self.content.scroll(owner).map(|s| &s.item);
                if let Some(root) = self.pin.as_ref().and_then(|pin| pin.root.as_deref()) {
                    layout::transient_root(root, limits, context, scroll)
                } else {
                    let metrics = LayoutMetrics::get(self.theme.as_deref()).tier(tier);
                    layout::expanded_with_scroll(v, tier, limits, context, scroll, metrics)
                }
            }
            Form::Compact(kind, limit) => layout::compact_with_metrics(
                v,
                f32::from_bits(limit),
                kind,
                prune,
                context,
                metrics,
            ),
            Form::Minimal => layout::narrow(
                v,
                v.minimal.as_ref(),
                layout::Slot::Minimal,
                metrics.minimal_height,
                prune,
                context,
                metrics,
            ),
            Form::Vertical(limit) => layout::narrow(
                v,
                v.compact_vertical.as_ref(),
                layout::Slot::CompactVertical,
                f32::from_bits(limit),
                prune,
                context,
                metrics,
            ),
            // Header 未声明图标或图片不可读时，沿用偏好卡片的通用插件符号。
            Form::Icon => layout::narrow(
                v,
                Some(
                    v.plugin_icon
                        .as_ref()
                        .unwrap_or(&crate::view::View::symbol("\u{eca5}")),
                ),
                layout::Slot::Minimal,
                metrics.minimal_height,
                prune,
                context,
                metrics,
            ),
            Form::Overflow(_) | Form::Selector => unreachable!("宿主更多入口共用固定布局"),
        });
        self.cache.insert(key, layout.clone());
        layout
    }

    pub(super) fn accent(&self, owner: &Owner) -> Color {
        match owner {
            Owner::Overflow(_) => None,
            Owner::Activity(id) => self.arbiter.activity(id).and_then(|a| a.accent),
            Owner::Alert(id) => self.arbiter.alert(id).and_then(|(a, _)| a.accent),
        }
        .unwrap_or_else(|| Color::semantic(crate::theme::palette::Role::Accent))
    }

    /// 换屏或改变缩放时，首帧就要按新坐标系恢复 Placement，从旧坐标插值会穿过其他 Blob
    /// 甚至飞出工作区。仅调整同屏工作区大小时仍用 Input::Viewport 续接位置弹簧。
    pub fn move_to_monitor(&mut self, viewport: Viewport, now: Duration) {
        self.set_desktop(viewport, [], now);
    }

    /// 传入完整桌面（主屏在前）和 Dock 的目标工作区。先用原坐标系完成未松手的拖动。
    pub fn set_desktop(
        &mut self,
        viewport: Viewport,
        monitors: impl IntoIterator<Item = (u32, Viewport)>,
        now: Duration,
    ) {
        // 临时岛换屏由宿主直接撤回；同屏缩放只重排文档，不能模拟编辑失焦。
        if !self.is_transient() && (self.menu_open() || self.navigating() || self.more_open()) {
            self.handle(Input::EndNavigation, now);
        }
        if self.capturing() || self.pressed.is_some() {
            // A monitor can be disconnected between button-down and button-up.
            self.handle(Input::CaptureLost, now);
        }
        self.stationary_click = None;
        self.handle(Input::Leave, now);
        // 换屏或改变 DPI 后，即使工作区数值相同也不能沿用旧坐标。
        self.reset_positions();
        self.resize_desktop(viewport, monitors, now);
        self.snap_to_viewport(None);
    }

    /// 任务栏等只改变工作区时，保留当前捕获和位置弹簧。
    pub fn resize_desktop(
        &mut self,
        viewport: Viewport,
        monitors: impl IntoIterator<Item = (u32, Viewport)>,
        now: Duration,
    ) {
        self.monitors.clear();
        self.monitors.extend(monitors);
        self.handle(Input::Viewport(viewport), now);
    }

    pub(super) fn snap_to_viewport(&mut self, moving: Option<Anchor>) {
        self.snap_layout(moving);
        let style = Motion::new(self.theme.as_deref(), self.reduced);
        scene::bridges(&mut self.bodies, 0., &style);
        self.dirty = true;
        self.rebuild_frame(0.);
        self.canvas_synced = false;
        self.sync_canvas_hover();
    }

    pub(super) fn snap_layout(&mut self, moving: Option<Anchor>) {
        // Hidden has no visible layout, but its Blobs must also reveal on the new monitor.
        let hidden_targets = self.concealed().then(|| self.targets());
        let targets = hidden_targets.as_deref().unwrap_or(&self.last_targets);
        let pivot = self.work_pivot();
        self.bodies.retain_mut(|body| {
            // 只换停靠位置时，独立停放的胶囊继续自己的动画。
            if moving.is_some_and(|a| !body.id.moves_with(a) && body.merge_into != Some(a)) {
                return true;
            }
            if let Some(target) = targets.iter().find(|t| t.id == body.id) {
                body.geom = BoxMotion::new_at(target.rect, target.radius, pivot);
                body.taskbar_slot = target.taskbar_slot;
                // 胶囊变窄时，同一帧就可能把单元折叠到三点入口。
                for segment in &mut body.segments {
                    if let Some(plan) = target.segments.iter().find(|p| p.owner == segment.owner) {
                        segment.geom = BoxMotion::new(plan.rect, plan.rect.capsule_radius());
                    }
                }
            } else if body.merge_into.is_some() {
                // Finish the in-flight handoff to its destination Segment on this monitor.
                body.geom.snap_to_target();
            } else {
                return false;
            }
            body.remove_motion_effects();
            body.invalidate_content();
            true
        });
        self.content.move_to_monitor(&self.bodies, moving);
    }

    fn attachment(&self, anchor: Anchor) -> Option<(ExpandedSize, Option<Color>, Owner)> {
        let owner = self.arbiter.decision().expanded(anchor)?;
        let (tier, stroke) = match owner {
            Owner::Overflow(_) => return None,
            Owner::Activity(id) => (self.arbiter.activity(id)?.views.expanded.size, None),
            Owner::Alert(id) => {
                let (alert, level) = self.arbiter.alert(id)?;
                if level == InterruptionLevel::Prominent {
                    (ExpandedSize::Xl, Some(self.accent(owner)))
                } else {
                    (alert.views.expanded.size, None)
                }
            }
        };
        Some((tier, stroke, owner.clone()))
    }

    // 展开体和更多行共用开启动作的顺序，偶数位前留给同簇锚点；刷新不抢层级。
    fn raise_card(&mut self, card: &mut Target) -> (u8, u64) {
        let rank = if card.stroke.is_some() { 4 } else { 3 };
        let order = if let Some(old) = self
            .last_targets
            .iter()
            .find(|old| old.id == card.id && old.segments[0].owner == card.segments[0].owner)
        {
            old.z.1
        } else {
            self.order += 1;
            self.order * 2
        };
        card.z = (rank, order);
        (rank, order - 1)
    }

    fn targets(&mut self) -> Vec<Target> {
        let mut targets = self.layout_targets();
        // 主题轮廓也用于隐藏期间的换屏、临时岛和拖动吸附。
        if let Some(theme) = &self.theme {
            for target in &mut targets {
                let radius = if target.expansion().is_some() {
                    theme.expanded_radius
                } else {
                    theme.radius
                };
                if let Some(r) = radius {
                    target.radius = r.min(target.rect.capsule_radius());
                }
            }
        }
        targets
    }

    fn layout_targets(&mut self) -> Vec<Target> {
        if self.is_transient() {
            return self.transient_targets();
        }
        let mut anchors = vec![Anchor::Dock];
        anchors.extend(
            self.parks
                .iter()
                .filter(|(_, p)| p.flight != Flight::Queued)
                .map(|(&id, _)| Anchor::Detached(id)),
        );
        let mut targets =
            Vec::with_capacity(anchors.len() + self.arbiter.decision().expansions().count());
        for a in anchors {
            let viewport = self.anchor_viewport(a);
            let gap = self.metrics().attachment_gap;
            let edge = self.edge(a);
            let side = edge.is_some_and(DockEdge::vertical);
            let left = edge == Some(DockEdge::Left);
            let attachment = self.attachment(a);
            let migration = attachment
                .as_ref()
                .filter(|(.., o)| matches!(o, Owner::Activity(_)))
                .map(|(tier, _, o)| (o, *tier));
            let mut bar = self.auto_hide(a).is_bar();
            let (mut segments, mut size) = if bar && !self.may_reveal_for_activity(a) {
                (Vec::new(), auto_hide::bar_size(side))
            } else if self.arbiter.hidden()
                && attachment.is_none()
                && let Anchor::Detached(id) = a
            {
                // Hidden 不发布后台单元，但换屏仍须按真实停放尺寸对齐，不能退成 Idle。
                (Vec::new(), self.parks[&id].size)
            } else {
                let layout = self.capsule(a, self.owners(a), migration);
                if bar && !self.segments_request_hold(&layout.0) {
                    (Vec::new(), auto_hide::bar_size(side))
                } else {
                    if bar {
                        self.wake_anchor(a);
                        bar = false;
                    }
                    layout
                }
            };
            let park = match a {
                Anchor::Dock | Anchor::More(..) => None,
                Anchor::Detached(id) => Some(&self.parks[&id]),
            };
            let moving = a == Anchor::Dock && self.dock_drag.is_some();
            let raised = attachment.is_some() || self.more_open_at(a);
            if a == Anchor::Dock
                && !moving
                && !raised
                && segments.is_empty()
                && self.positioning.temporary.take().is_some()
            {
                // 同批清空再发布相同尺寸的单元，也必须通知插件重算。
                self.positioning.sent = None;
            }
            let taskbar = self.anchor_taskbar(a);
            // 小主题可能比自动隐藏的黑条还窄或还矮，定位前就要按实测槽收紧。
            if let Some((_, slot)) = taskbar {
                size.width = size.width.min(slot.width);
                size.height = size.height.min(slot.height);
            }
            // 临时位置只在合成锚点时生效，不进入停放求解器，避免挤走其他分组或写回原位。
            let mut rect = match (park, taskbar) {
                (Some(_), Some((side, slot))) => side.in_slot(slot, size),
                (Some(p), _) => Rect::around(p.center, size),
                (None, _) => self.dock_rect(size),
            };
            if !moving
                && taskbar.is_none()
                && let Some(offset) = park.map_or(self.positioning.temporary, |p| p.temporary)
            {
                rect = viewport.fit_rect(rect.x + offset.x, rect.y + offset.y, size);
            }
            if !moving && raised && taskbar.is_some() {
                // 高任务栏或 Idle 的上留白可能超过液桥连接上限，展开期间将锚点靠向工作区。
                rect.y = rect.y.min(viewport.work.bottom() + gap);
            } else if !moving && bar {
                self.align_bar(a, &mut rect);
            }
            let center = rect.midpoint();
            let absorbed = attachment.is_some()
                && !self.arbiter.hidden()
                && match segments.as_slice() {
                    [] => !self.reduced,
                    [only] => !self.reduced && migration.is_some() && !only.layout.has_elements(),
                    _ => false,
                };
            let rank = if moving {
                2
            } else {
                match park.map(|p| p.flight) {
                    Some(Flight::Drag) => 2,
                    Some(Flight::Restoring | Flight::Release) => 1,
                    _ => 0,
                }
            };
            let mut z = (rank, park.map_or(0, |p| p.order));
            let mut expansion = attachment
                .as_ref()
                .map(|(tier, stroke, owner)| {
                    let item = segments.iter().find(|p| p.owner == *owner);
                    let local = item.filter(|_| segments.len() > 1).map(|p| p.rect);
                    let origin =
                        local.map_or(rect, |r| crate::motion::translated(r, center.x, center.y));
                    let cx = origin.midpoint().x;
                    let layout = self.layout(owner, Form::Expanded(*tier), None);
                    let size = layout.size;
                    let radius = layout.radius;
                    let rect = if side {
                        viewport.side_rect(rect, origin.midpoint().y, size, left, absorbed, gap)
                    } else {
                        viewport.attached_rect_with_gap(rect, cx, size, absorbed, gap)
                    };
                    Target {
                        id: BlobId::Expanded(a),
                        taskbar_slot: None,
                        radius,
                        rect,
                        origin: Some(origin),
                        segments: vec![SegmentPlan {
                            owner: owner.clone(),
                            form: Form::Expanded(*tier),
                            accent: self.accent(owner),
                            layout,
                            rect: Rect::around(Point::default(), size),
                        }],
                        absorbed: false,
                        anchor: false,
                        z,
                        stroke: *stroke,
                    }
                })
                .or_else(|| {
                    if !side || raised || bar || self.arbiter.hidden() {
                        return None;
                    }
                    self.side_readout(a, rect, &mut segments)
                });
            if let Some(card) = &mut expansion {
                z = self.raise_card(card);
            }
            // 上下都放不下时，翻到上方的展开体会被工作区顶边推回。临时让锚点下移，
            // 保留同组其他单元的命中区；不改 Placement，收起后回到停放点。
            if !absorbed
                && edge.is_none()
                && let Some(card) = &expansion
                && card.rect.y < rect.y
            {
                let limit = viewport.work.bottom() - 8. - rect.height;
                rect.y = rect.y.max((card.rect.bottom() + gap).min(limit));
            }
            targets.push(Target {
                id: BlobId::Anchor(a),
                taskbar_slot: taskbar.map(|(_, slot)| slot),
                segments,
                rect,
                radius: rect.capsule_radius(),
                origin: None,
                absorbed,
                anchor: attachment.is_some(),
                z,
                stroke: None,
            });
            targets.extend(expansion);
        }
        // 先排完所有常驻锚点，逐簇避让。入口失效只释放本组，再排入可能恢复的 banner。
        let mut retry = false;
        for i in 0..targets.len() {
            let BlobId::Anchor(a) = targets[i].id else {
                continue;
            };
            if !self.more_open_at(a) {
                continue;
            }
            let Some(mut rows) = self.more_rows(&targets[i]) else {
                self.arbiter.close_at(a, self.now);
                self.clear_more(a);
                retry = true;
                continue;
            };
            for row in &mut rows {
                row.z.1 *= 2;
            }
            let (rank, first) = rows[0].z;
            targets[i].z = (rank, first - 1);
            self.avoid_more(&rows, &mut targets);
            targets.extend(rows);
        }
        if retry {
            self.layout_targets()
        } else {
            targets
        }
    }

    // 竖排 Minimal 的横向读数和 peek 共用附着几何，不占用 Arbiter 的展开位。
    fn side_readout(
        &mut self,
        a: Anchor,
        anchor: Rect,
        segments: &mut [SegmentPlan],
    ) -> Option<Target> {
        let (owner, cy) = if let Some(alert) = self.arbiter.decision().peek(a) {
            (alert.clone(), anchor.y + anchor.capsule_radius())
        } else {
            // 普通悬停也会记录单元；快照退回 Minimal 时须等停稳后才有预览起点。
            if self.expand_on_hover
                || self.navigating()
                || self.capturing()
                || self.peek_origin.is_none()
            {
                return None;
            }
            let (blob, owner) = self.density_hover.as_ref()?;
            if *blob != BlobId::Anchor(a) {
                return None;
            }
            let segment = segments
                .iter()
                .find(|s| &s.owner == owner && matches!(s.form, Form::Minimal | Form::Icon))?;
            (
                owner.clone(),
                anchor.midpoint().y + segment.rect.midpoint().y,
            )
        };
        let viewport = self.anchor_viewport(a);
        let c = self.metrics();
        let limit = (viewport.work.width - 16. - anchor.width - c.attachment_gap).max(1.);
        let form = Form::compact(CompactKind::Single, limit);
        let horizontal = c.constrained(limit, (viewport.work.height - 16.).max(1.), false);
        let layout = self.layout_for(&owner, form, None, &horizontal);
        if !layout.has_elements() {
            return None;
        }
        // 同 Key 只绘制一次，保留原单元的大小和命中区。
        if let Owner::Activity(id) = &owner
            && let Some(s) = segments
                .iter_mut()
                .find(|p| p.owner == owner && p.form == Form::Minimal)
        {
            let views = &self.arbiter.activity(id)?.views;
            // 保持竖排单元原有的横截面；横排读数只提供迁移 Key。
            let mut metrics = c;
            metrics.minimal_width = s.rect.width;
            metrics.minimal_height = s.rect.height;
            s.layout = Arc::new(layout::narrow(
                views,
                views.minimal.as_ref(),
                layout::Slot::Minimal,
                s.rect.height,
                Some(&layout),
                layout::Context {
                    text: &self.measurer,
                    theme: self.theme.as_ref(),
                    accent: s.accent,
                },
                &metrics,
            ));
        }
        let size = layout.size;
        let rect = viewport.side_rect(
            anchor,
            cy,
            size,
            self.edge(a) == Some(DockEdge::Left),
            false,
            c.attachment_gap,
        );
        Some(Target {
            id: BlobId::Expanded(a),
            taskbar_slot: None,
            rect,
            origin: Some(anchor),
            radius: rect.capsule_radius(),
            segments: vec![SegmentPlan {
                accent: self.accent(&owner),
                owner,
                form,
                layout,
                rect: Rect::around(Point::default(), size),
            }],
            anchor: false,
            absorbed: false,
            z: (0, 0),
            stroke: None,
        })
    }

    fn create_body(&mut self, target: &Target) {
        let source = match target.id {
            BlobId::Expanded(a) | BlobId::Anchor(a @ Anchor::More(..)) => {
                self.body(&BlobId::Anchor(a.parent()))
            }
            _ => self.body(&BlobId::Anchor(Anchor::Dock)),
        };
        let mut rect = match target.id {
            BlobId::Expanded(_) => source
                .and_then(|b| {
                    let owner = &target.segments.first()?.owner;
                    (b.segments.len() > 1)
                        .then(|| {
                            b.segments
                                .iter()
                                .find(|s| &s.owner == owner)
                                .map(|s| b.segment(s, self.reduced).rect)
                        })
                        .flatten()
                })
                .or_else(|| source.map(|b| b.surface_rect(b.geom.rect())))
                .or(target.origin)
                .unwrap_or(target.rect),
            BlobId::Anchor(Anchor::More(..)) if !self.reduced => {
                target.origin.expect("更多行从三点长出")
            }
            // 全屏期间不从 Dock 飞出，直接在所属屏幕的停放点显隐。
            BlobId::Anchor(Anchor::Detached(_)) if self.arbiter.hidden() => target.rect,
            BlobId::Anchor(a @ Anchor::Detached(_)) => self.dock_position_rect(
                self.dock_position,
                self.anchor_viewport(a),
                Size::new(target.rect.width, target.rect.height),
            ),
            _ => target.rect,
        };
        let offset = self.pin.as_ref().and_then(transient::Pin::center_offset);
        if self.reduced && offset.is_none() && matches!(target.id, BlobId::Expanded(_)) {
            // Grow on the expansion side of the gap; keep the source ink on
            // its own silhouette throughout the fade out.
            rect = at_attachment_edge(
                rect,
                target.rect,
                rect.midpoint(),
                self.vertical(*target.id.anchor()),
            );
        }
        let mut body = Body::new(
            target.id,
            BoxMotion::new_at(rect, rect.capsule_radius(), self.work_pivot()),
            source.map_or(0., |b| b.shadow.value),
        );
        body.center_offset = offset.unwrap_or_default();
        if self.is_transient() && target.id.dock() {
            body.opacity.snap(0.);
            if !self.reduced {
                body.scale.snap(0.88);
            }
        } else if target.id.more() {
            body.opacity.snap(0.);
        }
        if target.id.detached() && self.arbiter.hidden() {
            body.hidden.snap(0.);
        } else if target.id.detached() && self.anchor_viewport(*target.id.anchor()) == self.viewport
        {
            body.bridge.target = Some(Anchor::Dock);
            body.bridge.connected = true;
        }
        if let Some(source) = source
            && matches!(target.id, BlobId::Expanded(_))
        {
            body.hidden = source.hidden;
            if source.segments.len() <= 1 {
                body.scale = source.scale;
                body.scale_x = source.scale_x;
                body.nudge = source.nudge;
            }
        }
        self.bodies.push(body);
    }

    fn apply_target(&mut self, target: &Target, special: Option<Morph>) {
        let shown = !self.arbiter.hidden() || target.id.fullscreen_visible(self.arbiter.decision());
        let flight = match target.id {
            BlobId::Anchor(Anchor::Detached(id)) => self.parks.get(&id).map(|p| p.flight),
            _ => None,
        };
        let old = self.last_targets.iter().find(|t| t.id == target.id);
        let old_count = old.map_or(0, |t| t.segments.len());
        let old_attachment = old.is_some_and(|t| t.anchor);
        let changed = old != Some(target);
        let ink_changed = old.is_none_or(|t| t.segments != target.segments);
        // 读数和颜色变化也会重交布局。展开途中目标框未变时不能把迁移切到重排弹簧。
        let same_expansion = old.is_some_and(|t| {
            (target.anchor || target.expansion().is_some())
                && target.anchor == t.anchor
                && t.expansion() == target.expansion()
                && t.rect == target.rect
                && t.radius == target.radius
        });
        let existing = self.body(&target.id);
        let existed = existing.is_some();
        if let Some((anchor, owner)) = target.expansion()
            && existing.is_some_and(|b| b.owner.as_ref() != Some(owner))
            && let Some(m) = self.expansions.iter_mut().find(|m| m.anchor == anchor)
        {
            m.change_owner();
        }
        if !existed {
            self.create_body(target);
        }
        let reduced = self.reduced;
        let style = Motion::new(self.theme.as_deref(), reduced);
        let idle_at = style.deadline(self.now, style.transitions.idle_delay_ms);
        let expanded = matches!(target.id, BlobId::Expanded(_));
        let edge = self.edge(Anchor::Dock);
        let moving_dock = self.dock_drag.is_some() && target.id.dock();
        let readout = expanded && matches!(target.segments[0].form, Form::Compact(..));
        let exponent = if expanded && !readout {
            self.theme
                .as_ref()
                .and_then(|t| t.expanded_exponent)
                .unwrap_or(3.6)
        } else {
            self.theme.as_ref().and_then(|t| t.exponent).unwrap_or(2.)
        };
        let pivot = self.work_pivot();
        let b = self.body_mut(&target.id).expect("target has a Body");
        if target.id.moves_with(Anchor::Dock) {
            b.reveal_side = edge.is_some_and(DockEdge::vertical);
            b.reveal_offset = match edge {
                Some(DockEdge::Bottom | DockEdge::Right) => -24.,
                Some(DockEdge::Top | DockEdge::Left) => 24.,
                None => 0.,
            };
        }
        let count = target.segments.len();
        let shape = if flight == Some(Flight::Restoring) {
            Morph::Elastic
        } else if same_expansion && !b.geom.settled() {
            b.shape
        } else if expanded || target.id.more() {
            if !existed || b.presence == Presence::Retiring && b.wait_shape.is_none() {
                Morph::Expand
            } else {
                Morph::Retarget
            }
        } else if target.anchor && !target.absorbed && target.rect.width < b.geom.width.value {
            // 单侧收窄也会移动中心。即使上一轮重排未结束，锚点也要用临界阻尼收窄。
            Morph::Anchor
        } else if target.id.dock()
            && b.position == Morph::Retarget
            && (!b.geom.x.is_settled() || !b.geom.y.is_settled())
        {
            // 途中增减单元仍续接定位弹簧，入场弹簧的大幅回弹会把 Dock 推出工作区。
            Morph::Retarget
        } else if target.anchor && !old_attachment {
            Morph::Expand
        } else if old_attachment && !target.anchor {
            Morph::Collapse
        } else if let Some(preset) = special {
            preset
        } else if count < old_count {
            Morph::Merge
        } else if count > old_count || flight == Some(Flight::Drag) {
            Morph::Elastic
        } else {
            Morph::Retarget
        };
        if changed || !existed {
            b.shape = shape;
            b.geom.target_at(target.rect, target.radius, pivot);
        }
        b.position = match flight {
            _ if moving_dock => Morph::Drag,
            Some(Flight::Drag) => Morph::Drag,
            Some(Flight::Release) => Morph::Retarget,
            _ => b.shape,
        };
        if reduced {
            b.wait_shape = None;
        } else if target.id.dock() && old_count > 0 && count == 0 && !target.anchor {
            b.wait_shape = idle_at;
        } else if count > 0 || target.anchor {
            b.wait_shape = None;
        }
        if ink_changed || !existed {
            b.content_revision = b.content_revision.wrapping_add(1);
            let mut old = std::mem::take(&mut b.segments);
            if !expanded {
                for p in &target.segments {
                    let mut s = old
                        .iter()
                        .position(|s| s.owner == p.owner)
                        .map(|i| old.swap_remove(i))
                        .unwrap_or_else(|| SegmentMotion {
                            owner: p.owner.clone(),
                            kind: p.form.segment_kind(),
                            geom: BoxMotion::new(p.rect, p.rect.capsule_radius()),
                            feedback: crate::spring::Spring::new(0.),
                            scale: crate::spring::Spring::new(1.),
                        });
                    s.kind = p.form.segment_kind();
                    s.geom.target(p.rect, p.rect.capsule_radius());
                    b.segments.push(s);
                }
            }
        }
        b.owner = target.segments.first().map(|p| p.owner.clone());
        b.presence = if target.absorbed {
            Presence::Absorbed
        } else {
            Presence::Live
        };
        b.opacity.target = if target.absorbed { 0. } else { 1. };
        b.in_expansion = target.anchor || expanded;
        b.hidden.target = if shown { 1. } else { 0. };
        if !shown && !existed {
            b.hidden.snap(0.);
        }
        b.exponent.target = exponent;
        b.z = target.z;
        b.stroke = target.stroke;
        b.drop_target = !expanded
            && !target.id.more()
            && !target.anchor
            && !moving_dock
            && matches!(flight, None | Some(Flight::Parked));
        b.bridge_motion = match flight {
            Some(Flight::Restoring | Flight::Drag) => BridgeMotion::Stretching,
            _ => BridgeMotion::Resting,
        };
        b.shadow.target = if expanded {
            2.
        } else if moving_dock || flight == Some(Flight::Drag) {
            1.5
        } else if count == 0 {
            0.
        } else {
            1.
        };
        b.dirty |= changed || !existed;
    }

    fn retire_bodies(&mut self, targets: &[Target], blur: &mut Vec<BlobId>) {
        let pivot = self.work_pivot();
        let style = Motion::new(self.theme.as_deref(), self.reduced);
        for i in 0..self.bodies.len() {
            let id = self.bodies[i].id;
            if targets.iter().any(|t| t.id == id) {
                continue;
            }
            // 自定义宽高可能让横排比竖排更高；收起边只取决于实际停靠方向。
            let side = self.reduced && self.vertical(*id.anchor());
            let b = &mut self.bodies[i];
            let new_exit = b.presence != Presence::Retiring;
            b.presence = Presence::Retiring;
            b.in_expansion = false;
            b.dirty |= new_exit;
            if new_exit {
                b.surface_alpha.target = 0.;
                for s in &mut b.segments {
                    s.feedback.target = 0.;
                    s.scale.target = 1.;
                }
            }
            // During collapse the Expanded Blob still paints above its resting anchor.
            if !b.id.more() {
                b.z.0 = u8::from(matches!(b.id, BlobId::Expanded(_)));
            }
            b.opacity.target = 0.;
            b.bridge_motion = BridgeMotion::Resting;
            match b.id {
                BlobId::Anchor(a @ Anchor::More(..)) => {
                    if !self.reduced
                        && !self.selectors.contains_key(&a.parent())
                        && let Some(origin) = self
                            .last_targets
                            .iter()
                            .find(|t| t.id == b.id)
                            .and_then(|t| t.origin)
                    {
                        b.geom.target(origin, origin.capsule_radius());
                    }
                    b.shape = Morph::Collapse;
                }
                BlobId::Expanded(a) => {
                    // 点击提醒后旧内容先淡出。沿用换主入场间隔，让同锚点的新内容直接接管轮廓。
                    if new_exit
                        && !self.reduced
                        && self.interaction_anchor == Some(a)
                        && matches!(b.owner, Some(Owner::Alert(_)))
                    {
                        blur.push(b.id);
                        b.wait_shape = style.deadline(self.now, style.transitions.blur_delay_ms);
                    }
                    if let Some(anchor) = targets.iter().find(|t| t.id == BlobId::Anchor(a)) {
                        let origin = anchor
                            .segments
                            .iter()
                            .find(|p| Some(&p.owner) == b.owner.as_ref())
                            .filter(|_| anchor.segments.len() > 1)
                            .map_or(anchor.rect, |p| {
                                crate::motion::translated(
                                    p.rect,
                                    anchor.rect.midpoint().x,
                                    anchor.rect.midpoint().y,
                                )
                            });
                        let origin = if self.reduced && pivot.is_none() {
                            at_attachment_edge(origin, b.geom.rect(), anchor.rect.midpoint(), side)
                        } else {
                            origin
                        };
                        b.geom
                            .target_at(origin, anchor.radius.min(origin.capsule_radius()), pivot);
                        b.exponent.target =
                            self.theme.as_ref().and_then(|t| t.exponent).unwrap_or(2.);
                        b.shadow.target = if anchor.segments.is_empty() { 0. } else { 1. };
                    } else if self.pin.is_some() && self.reduced && new_exit {
                        b.geom = BoxMotion::new_at(
                            b.geom.rect(),
                            b.geom.radius.value,
                            Some(b.geom.center()),
                        );
                        b.exponent.snap(b.exponent.value);
                    } else if let Some(pin) = &self.pin
                        && !self.reduced
                        && let Some(origin) = self.last_targets.first().and_then(|t| t.origin)
                    {
                        b.geom.target_at(origin, origin.capsule_radius(), pivot);
                        b.exponent.target = 2.;
                        // 直达首帧没有胶囊提供阴影。
                        b.shadow.target = if pin.direct { 0. } else { 1. };
                    }
                    b.shape = Morph::Collapse;
                }
                BlobId::Anchor(Anchor::Detached(_)) => {
                    if let Some(target) = b
                        .merge_into
                        .and_then(|a| targets.iter().find(|t| t.id == BlobId::Anchor(a)))
                    {
                        let slots = target
                            .segments
                            .iter()
                            .filter(|p| b.segments.iter().any(|s| s.owner == p.owner))
                            .map(|p| p.rect)
                            .reduce(Rect::union)
                            .or_else(|| {
                                target
                                    .segments
                                    .iter()
                                    .find(|p| matches!(p.owner, Owner::Overflow(_)))
                                    .map(|p| p.rect)
                            });
                        let dest = slots.map_or(target.rect, |r| {
                            crate::motion::translated(
                                r,
                                target.rect.midpoint().x,
                                target.rect.midpoint().y,
                            )
                        });
                        b.geom.target(dest, dest.capsule_radius());
                        b.shape = Morph::Merge;
                        b.bridge_motion = BridgeMotion::Flying;
                        b.z.0 = 1;
                        b.opacity.target = 1.;
                        b.scale.target = 1.;
                    } else {
                        b.scale.target = if self.reduced { 1. } else { 0.60 };
                        b.shape = Morph::Content;
                    }
                }
                _ => {}
            }
            b.position = b.shape;
        }
    }

    pub(super) fn discard_expansion(&mut self) {
        self.clear_scroll();
        self.expansions.clear();
        self.bodies
            .retain(|b| !matches!(b.id, BlobId::Expanded(_)) && !b.id.more());
        self.content.discard_expansion();
    }

    pub(super) fn sync(&mut self, wheel: Option<Anchor>) {
        self.sync_content(wheel, None, None);
    }

    fn slider_grid_shape(&self) -> Option<(usize, usize)> {
        let hit = &self.slider.as_ref()?.hit;
        let (_, path) = hit.slider.as_ref()?;
        let pager = self.content.pager(hit.blob)?;
        if hit.owner.as_ref() != Some(&pager.owner) || path.slot != pager.layout.path.slot {
            return None;
        }
        pager.layout.grid_shape()
    }

    pub(super) fn sync_content(
        &mut self,
        wheel: Option<Anchor>,
        handoff_at: Option<Duration>,
        open_at: Option<(BlobId, Point)>,
    ) {
        // 强提醒必须附着在原停靠点。取消会先清除拖动，再按原屏幕重新排版。
        if self.dock_drag.is_some() && !self.arbiter.allows_anchor_click(Anchor::Dock)
            || self
                .drag
                .as_ref()
                .is_some_and(|d| !self.arbiter.allows_anchor_click(Anchor::Detached(d.id)))
        {
            // 复用取消拖动的归位路径；自动抢占不算一次新的全局操作。
            self.handle_input(Input::CancelInteraction, self.now, false);
            return;
        }
        self.update_auto_hide();
        let grid = self.slider_grid_shape();
        self.compose(wheel, handoff_at, open_at);
        // 换列或改变每页容量后，静止指针可能落到另一项；仅缩放格子仍按实时轨道续接。
        if let Some(old) = grid
            && self.slider_grid_shape().is_some_and(|new| new != old)
        {
            self.slider_input(&Input::CaptureLost);
        }
        self.reconcile_interaction();
        self.update_auto_hide();
    }

    fn reconcile_expansions(&mut self, targets: &[Target]) {
        // 仅回到原单元或首发位置时同步收起。侧边读数、分组移除和降动效独立退场。
        self.expansions.retain(|m| {
            let id = BlobId::Expanded(m.anchor);
            if let Some(t) = targets.iter().find(|t| t.id == id) {
                return t.expansion().is_some();
            }
            !self.reduced
                && self.bodies.iter().any(|b| b.id == id)
                && (self.pin.is_some() || targets.iter().any(|t| t.id == BlobId::Anchor(m.anchor)))
        });
        // 交接等到展开体真正入场才启动。收起或换主时仅终止本组旧墨迹的等待。
        for i in 0..self.last_targets.len() {
            if let Some((anchor, old)) = self.last_targets[i].expansion()
                && !targets.iter().any(|t| t.expansion() == Some((anchor, old)))
            {
                self.expansion_changed(anchor);
                if let Some(m) = self.expansions.iter_mut().find(|m| m.anchor == anchor) {
                    m.departing = None;
                }
            }
        }
        for (anchor, owner) in targets.iter().filter_map(Target::expansion) {
            match self
                .last_targets
                .iter()
                .filter_map(Target::expansion)
                .find(|(a, _)| *a == anchor)
            {
                Some((_, old)) if old == owner => continue,
                None => self.expansion_changed(anchor),
                _ => {}
            }
            let source = self.bodies.iter().find(|b| b.id == BlobId::Anchor(anchor));
            let motion = if let Some(m) = self.expansions.iter_mut().find(|m| m.anchor == anchor) {
                m
            } else {
                self.expansions.push_mut(Expansion::new(anchor))
            };
            if matches!(owner, Owner::Activity(_))
                && source.is_some_and(|b| self.reduced || b.segments.len() > 1)
            {
                motion.departing = Some(crate::motion::AxisTransform::SCREEN);
            }
        }
    }

    fn compose(
        &mut self,
        wheel: Option<Anchor>,
        handoff_at: Option<Duration>,
        open_at: Option<(BlobId, Point)>,
    ) {
        self.reconcile_reading();
        self.reconcile_selectors();
        // 强提醒只封锁所属锚点，别组仍可按压、滚动和保持精简单元的预览。
        let blocked = |id: BlobId| !self.arbiter.allows_anchor_click(id.anchor().parent());
        let blocked_press = |h: &Hit| matches!(h.blob, BlobId::Anchor(_)) && blocked(h.blob);
        self.pressed.take_if(|p| blocked_press(&p.hit));
        self.button_press.take_if(|p| blocked_press(&p.hit));
        if self.hover.as_ref().is_some_and(blocked_press) {
            self.wheel_delta = 0;
        }
        if self.density_hover.take_if(|(id, _)| blocked(*id)).is_some() {
            self.peek_origin = None;
        }
        self.cache.retain(|k, layout| match &k.owner {
            Owner::Overflow(_) => false,
            Owner::Activity(id) => {
                self.arbiter.activity(id).is_some()
                    && (!matches!(k.form, Form::Expanded(_))
                        || self.arbiter.decision().is_expanded(&k.owner)
                        || !layout
                            .primitives
                            .iter()
                            .any(|p| matches!(p.paint, Paint::ScrollText(_))))
            }
            Owner::Alert(id) => self.arbiter.alert(id).is_some(),
        });
        if self.arbiter.hidden() || self.any_bar() {
            self.content.pause_scroll(
                &self.arbiter,
                self.now,
                auto_hide::bars(self.dock_hide, &self.parks),
            );
        }
        if self.concealed() {
            self.pressed = None;
            self.clear_pending_scroll();
            self.presentations.update(&[]);
            self.expansions.clear();
            self.last_targets.clear();
            self.hover_at = None;
            self.content.retain_hidden_owners(&self.arbiter);
            for b in &mut self.bodies {
                b.hidden.target = 0.;
                b.wait_shape = None;
                if matches!(b.id, BlobId::Expanded(_)) || b.id.more() {
                    b.presence = Presence::Retiring;
                }
            }
            // A reveal cancelled at dt = 0 has no remaining tick to retire its Expanded.
            if self.bodies.iter().all(|b| b.hidden.is_settled()) {
                self.discard_expansion();
            }
            self.rebuild_frame(0.);
            self.collect_notices();
            return;
        }
        // 整体退场被打断时，旧展开体和更多行均不再复用。
        if self.last_targets.is_empty()
            && self.bodies.iter().any(|b| {
                b.hidden.target == 0. && (matches!(b.id, BlobId::Expanded(_)) || b.id.more())
            })
        {
            self.discard_expansion();
        }
        let fullscreen = self.arbiter.hidden();
        if fullscreen {
            // 同帧换主从本组锚点重开；失去穿透的簇立即隐藏，最后一组退场时不能再闪回。
            let decision = self.arbiter.decision();
            self.bodies.retain_mut(|b| {
                if !b.id.fullscreen_visible(decision) {
                    b.hidden.snap(0.);
                }
                match b.id {
                    BlobId::Expanded(a) => {
                        b.hidden.target != 0. && b.owner.as_ref() == decision.expanded(a)
                    }
                    BlobId::Anchor(_) => !b.id.more(),
                }
            });
            for motion in &mut self.expansions {
                motion.departing = None;
            }
            self.content.fullscreen_alert(decision);
        }
        let targets = self.targets();
        // 读数、展开体和首单元 peek 按实际目标复核，防止松手命中新主人。
        self.pressed.take_if(|p| {
            (matches!(p.hit.blob, BlobId::Expanded(_))
                || matches!(p.hit.owner, Some(Owner::Alert(_))))
                && !targets.iter().any(|t| {
                    t.id == p.hit.blob
                        && t.segments.first().map(|s| &s.owner) == p.hit.owner.as_ref()
                })
        });
        if targets == self.last_targets && wheel.is_none() && handoff_at.is_none() {
            self.feedback();
            self.collect_notices();
            return;
        }
        // 只更新隐藏墨迹时沿用原绘制版本；下方仍要同步轨道，翻页或恢复可见时直接显示最新值。
        if wheel.is_none() && handoff_at.is_none() && self.is_settled() {
            for (old, new) in self.last_targets.iter_mut().zip(&targets) {
                if old.id != new.id {
                    continue;
                }
                for (a, b) in old.segments.iter_mut().zip(&new.segments) {
                    if a.owner == b.owner
                        && !Arc::ptr_eq(&a.layout, &b.layout)
                        && self
                            .content
                            .same_visible_ink(&a.owner, &a.layout, &b.layout)
                    {
                        a.layout = b.layout.clone();
                    }
                }
            }
        }
        // Even a prominent Alert breaking fullscreen reveals no Activities.
        self.presentations
            .update(if fullscreen { &[] } else { &targets });
        // 只刷新后台快照不请求帧。旧帧中刚失去穿透的簇也要提交一次移除。
        let decision = self.arbiter.decision();
        let visible = |t: &&Target| !fullscreen || t.id.fullscreen_visible(decision);
        let visible_changed = !fullscreen && (wheel.is_some() || handoff_at.is_some())
            || fullscreen
                && self
                    .frame
                    .blobs
                    .iter()
                    .any(|b| !b.id.fullscreen_visible(decision))
            || !targets
                .iter()
                .filter(visible)
                .eq(self.last_targets.iter().filter(visible));
        // 应用目标会收窄甚至吸收锚点，须先在触发展开的这一帧命中 Compact。
        let open_page = self.opening_page(&targets, open_at);
        let mut plans = Vec::new();
        let mut blur = Vec::new();
        for target in &targets {
            let old = self.last_targets.iter().find(|t| t.id == target.id);
            let peek_changed = target.peek() != old.and_then(Target::peek);
            if peek_changed {
                blur.push(target.id);
            }
            let special = if self
                .bodies
                .iter()
                .any(|b| b.merge_into.is_some_and(|a| target.id == BlobId::Anchor(a)))
            {
                Some(Morph::Merge)
            } else if wheel.is_some_and(|a| target.id == BlobId::Anchor(a)) || peek_changed {
                Some(Morph::Retarget)
            } else {
                None
            };
            self.apply_target(target, special);
        }
        // 侧边 peek 退场后不再有目标项，仍按原附着体为其墨迹选退场动效。
        for old in &self.last_targets {
            if old.peek().is_some() && !targets.iter().any(|t| t.id == old.id) {
                blur.push(old.id);
            }
        }
        if let Some(id) = wheel.map(BlobId::Anchor)
            && !blur.contains(&id)
        {
            blur.push(id);
        }
        self.retire_bodies(&targets, &mut blur);
        self.reconcile_expansions(&targets);
        for target in &targets {
            let resume = self
                .expansions
                .iter()
                .find(|m| {
                    target.id == BlobId::Expanded(m.anchor) && (m.time == 0. || m.closing.is_some())
                })
                .map(|m| m.time);
            for p in &target.segments {
                let mut center = p.rect.midpoint();
                let mut blob = target.id;
                if let Some(flying) = self.bodies.iter().find(|b| {
                    b.merge_into.is_some_and(|a| target.id == BlobId::Anchor(a))
                        && b.segments.iter().any(|s| s.owner == p.owner)
                }) {
                    // Ink stays on the returning surface until it is coincident with the slot.
                    blob = flying.id;
                    center.x += target.rect.midpoint().x - flying.geom.x.target;
                    center.y += target.rect.midpoint().y - flying.geom.y.target;
                }
                plans.push(ContentPlan {
                    blob,
                    resume,
                    owner: &p.owner,
                    layout: &p.layout,
                    center,
                });
            }
        }
        let reading = self.scroll_bookmarks();
        if self.content.sync(
            &plans,
            &self.bodies,
            handoff_at.unwrap_or(self.now),
            &Motion::new(self.theme.as_deref(), self.reduced),
            &blur,
            open_page,
        ) {
            self.reset_page_input();
        }
        if !fullscreen {
            self.content
                .resume_scroll(auto_hide::bars(self.dock_hide, &self.parks));
        }
        self.sync_scroll(reading);
        // 多组提醒可能在同一帧首次可见；排版时为各目标的回执和两次悬停切换预留空间。
        self.events.reserve(targets.len() + 2);
        self.alert_loops.reserve(targets.len());
        self.last_targets = targets;
        // 先对齐实测空隙变化的簇，再统一建帧。预览即使两侧都无槽也要直接换角。
        let preview = self.taskbar_preview().map(|(id, _)| id);
        for i in 0..self.last_targets.len() {
            let t = &self.last_targets[i];
            if let BlobId::Anchor(anchor @ Anchor::Detached(id)) = t.id
                && (preview == Some(id)
                    || self
                        .body(&t.id)
                        .is_some_and(|b| b.taskbar_slot != t.taskbar_slot))
            {
                self.snap_layout(Some(anchor));
            }
        }
        let style = Motion::new(self.theme.as_deref(), self.reduced);
        scene::bridges(&mut self.bodies, 0., &style);
        self.rebuild_frame(0.);
        self.dirty |= visible_changed;
        self.track_pointer();
        self.feedback();
        self.collect_notices();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concealing_a_zero_delta_reveal_discards_the_expanded_body_before_idle() {
        let bounds = Rect::new(0., 0., 1920., 1080.);
        let viewport = Viewport {
            monitor: bounds,
            work: bounds,
        };
        let mut stage = Stage::new(viewport, false, layout::Monospace);
        let now = Duration::ZERO;
        stage.handle(Input::Hidden(true), now);
        stage.settle_occluded_hidden();
        stage.handle(Input::Hidden(false), now);
        let alert = AlertSnapshot::new(ActivityId::new("test", "banner"), ActivityViews::default());
        stage.handle(Input::Command(HostCommand::Alert(Box::new(alert))), now);
        stage.advance(0., now);
        let id = BlobId::Expanded(Anchor::Dock);
        assert!(stage.body(&id).is_some() && stage.frame().blobs.is_empty());

        stage.handle(Input::Hidden(true), now);
        assert!(stage.is_settled() && stage.next_deadline().is_none());
        assert!(stage.body(&id).is_none());
        assert!(!stage.advance(0., now));
    }
}
