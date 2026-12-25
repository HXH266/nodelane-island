use super::*;

enum DwellAction<'a> {
    Reveal(Anchor),
    Preview,
    Expand(&'a Hit),
}

impl Press {
    pub(super) fn blank_click_anchor(&self) -> Option<Anchor> {
        // 右键按松手位置打开菜单或拖动整组，不借用空隙的关闭权限。
        match (self.hit.blob, &self.hit.owner) {
            (BlobId::Anchor(a), None) if self.gesture != Gesture::Right => Some(a.parent()),
            _ => None,
        }
    }

    fn reached_drag_threshold(&self, p: Point) -> bool {
        let delta = |a: f32, b: f32| (a - b).abs() + rounding_error(a, b);
        delta(self.origin.x, p.x).hypot(delta(self.origin.y, p.y)) >= 4.
    }
}

impl<M: TextMeasurer> Stage<M> {
    pub(super) fn over_dock(&self) -> bool {
        self.hover
            .as_ref()
            .is_some_and(|h| h.blob.moves_with(Anchor::Dock))
    }

    pub(super) fn allows_input(&self, blob: BlobId) -> bool {
        matches!(blob, BlobId::Expanded(_))
            || self.arbiter.allows_anchor_click(blob.anchor().parent())
                && !self.auto_hide(*blob.anchor()).is_bar()
    }

    /// 用同一帧的轮廓与可见控件命中，后绘制的控件优先。
    pub fn hit_test(&self, p: Point) -> Option<Hit> {
        self.hit_test_at(p, false).0
    }

    pub(super) fn press_area(&self, hit: &Hit) -> Option<PressArea> {
        let body = self.body(&hit.blob)?;
        // 只有整体缩放的胶囊本体需要保留按下轮廓，单元和控件各有自己的热区。
        if hit.control().is_some()
            || body.in_expansion
            || body.segments.len() > 1
            || !self.allows_input(hit.blob)
            || hit.blob.more() && !self.more_ready(hit.blob)
        {
            return None;
        }
        let blob = self
            .frame
            .blobs
            .iter()
            .find(|b| b.interactive && b.id == hit.blob && b.owner == hit.owner)?;
        Some(PressArea {
            contour: blob.contour,
            shape: blob.shape.clone(),
            // 另存去掉悬停和按压缩放的轮廓，用于识别布局本身的变化。
            layout: body.contour(true),
        })
    }

    fn held_capsule(&self, press: &Press, p: Point, hit: Option<&Hit>) -> Option<Hit> {
        let start = press.capsule.as_ref()?;
        if !press.clickable || press.gesture == Gesture::Right {
            return None;
        }
        if let Some(h) = hit
            && (p != press.origin
                || h.blob != press.hit.blob
                || h.owner != press.hit.owner
                || h == &press.hit)
        {
            return None;
        }
        // 仅补偿按压反馈；重排或换主题改变了实际外形时，不能借旧轮廓续按。
        let current = self.press_area(&press.hit)?;
        if current.layout != start.layout || current.shape != start.shape {
            return None;
        }
        if hit.is_some() {
            // 缩放时同一胶囊内的按钮可能扫过静止指针。把按下点投回当前轮廓，
            // 只有原位置仍属胶囊本体才续按，真正换入的控件仍能取消点击。
            let from = start.contour;
            let to = current.contour;
            let at = Point::new(
                to.center.x + (p.x - from.center.x) * to.blob.width / from.blob.width,
                to.center.y + (p.y - from.center.y) * to.blob.height / from.blob.height,
            );
            return self.hit_test(at).filter(|h| *h == press.hit);
        }
        let distance = match &start.shape {
            Some(shape) => shape.sdf(start.contour, p),
            None => start.contour.sdf(p),
        };
        (distance <= 0.).then(|| press.hit.clone())
    }

    fn hit_test_at(&self, p: Point, with_canvas: bool) -> (Option<Hit>, Option<HoveredCanvas>) {
        let Some(b) = self.frame.hit(p) else {
            return (None, None);
        };
        // prominent 的锚点仍属于 Island，不能把它当成外部点击，也不能命中普通单元或按钮。
        if !self.allows_input(b.id) || b.id.more() && (!self.more_ready(b.id) || b.sdf(p) > 0.) {
            return (
                Some(Hit {
                    blob: b.id,
                    owner: None,
                    button: None,
                    toggle: None,
                    slider: None,
                    blocked: false,
                }),
                None,
            );
        }
        let mut button = None;
        let mut toggle = None;
        let mut slider = None;
        let mut blocked = false;
        let mut canvas = None;
        let mut owner = b.owner.clone();
        let body = self.body(&b.id);
        let multi_segment =
            matches!(b.id, BlobId::Anchor(_)) && body.is_some_and(|body| body.segments.len() > 1);
        if multi_segment {
            let slot = self
                .segments(&b.id)
                .filter(|s| {
                    // 只给迁移后闭合的单元保留收起热区，主题指定的窄单元不能侵入相邻留白。
                    let r = if s.rect.width == 0. {
                        Rect::around(s.rect.midpoint(), Size::new(4., s.rect.height))
                    } else {
                        s.rect
                    };
                    r.contains(p.x, p.y)
                })
                .min_by_key(|s| (!matches!(s.owner, Owner::Overflow(_)), s.rect.width > 0.));
            owner = slot.map(|s| s.owner.clone());
        }
        let slot_owner = owner.clone();
        // 重排时正文的按钮可能经过三点入口，入口内始终由宿主接管。
        if !matches!(owner, Some(Owner::Overflow(_)))
            && !(b.id.dock() && self.is_transient())
            && let Some(body) = body
        {
            self.content.visit(body, self.reduced, true, |cmd| {
                if (cmd.blocks_input || cmd.interactive && cmd.paint.interactive())
                    && cmd.paint.control_contains(cmd.rect, cmd.radius, p)
                {
                    owner = Some(cmd.owner.clone());
                    blocked = cmd.blocks_input;
                    toggle = cmd.paint.toggle_request().filter(|_| !blocked);
                    let action = (!blocked).then(|| (cmd.node.clone(), cmd.path.clone()));
                    (button, slider) = if matches!(cmd.paint, Paint::Slider(_)) {
                        (None, action)
                    } else {
                        (action, None)
                    };
                    canvas = None;
                }
                if with_canvas
                    && cmd.interactive
                    && (!multi_segment || slot_owner.as_ref() == Some(cmd.owner))
                    && let Paint::Canvas(c) = cmd.paint
                    && c.hover
                    && c.scale_to(cmd.rect).is_some()
                    && cmd.page_clip.is_none_or(|clip| clip.contains(p.x, p.y))
                    && cmd.rect.contains(p.x, p.y)
                    && match cmd.owner {
                        Owner::Activity(id) => self.arbiter.activity_live(id),
                        Owner::Alert(_) => true,
                        Owner::Overflow(_) => false,
                    }
                {
                    let x = ((p.x - cmd.rect.x) / cmd.rect.width).clamp(0., 1.) + 0.;
                    let y = ((p.y - cmd.rect.y) / cmd.rect.height).clamp(0., 1.) + 0.;
                    canvas = Some(HoveredCanvas {
                        blob: b.id,
                        owner: cmd.owner.clone(),
                        node: cmd.node.clone(),
                        path: cmd.path.clone(),
                        point: (x, y),
                    });
                }
            });
        }
        (
            Some(Hit {
                blob: b.id,
                owner,
                button,
                toggle,
                slider,
                blocked,
            }),
            canvas,
        )
    }

    fn can_hover_canvas(&self) -> bool {
        !self.concealed() && self.preview.is_none() && !self.menu_open() && !self.capturing()
    }

    fn canvas_hit(&self, p: Point) -> Option<HoveredCanvas> {
        self.can_hover_canvas()
            .then(|| self.hit_test_at(p, true).1)
            .flatten()
    }

    pub(super) fn sync_canvas_hover(&mut self) {
        self.canvas_hover = self.cursor.and_then(|p| self.canvas_hit(p));
    }

    pub(super) fn forget_canvas_owner(&mut self, owner: &Owner) {
        self.canvas_hover.take_if(|h| &h.owner == owner);
        self.emitted_canvas_hover.take_if(|h| &h.owner == owner);
    }

    pub(super) fn forget_canvas_plugin(&mut self, plugin: &str, unload: bool) {
        self.canvas_hover.take_if(|h| h.belongs_to(plugin));
        self.emitted_canvas_hover.take_if(|h| h.belongs_to(plugin));
        if unload {
            self.events.retain(|event| {
                !matches!(event, StageEvent::CanvasHover(h)
                    if matches!(&h.owner, Owner::Activity(id) | Owner::Alert(id)
                        if id.plugin.as_ref() == plugin))
            });
        }
    }

    pub(super) fn flush_canvas_hover(&mut self) {
        if !std::mem::take(&mut self.canvas_synced) {
            self.sync_canvas_hover();
        }
        if !self.has_pending_hover() {
            return;
        }
        match (self.emitted_canvas_hover.take(), self.canvas_hover.clone()) {
            (None, None) => {}
            (Some(old), None) => self.events.push(old.into_leave()),
            (None, Some(next)) => {
                self.events.push(next.event(Some(next.point)));
                self.emitted_canvas_hover = Some(next);
            }
            (Some(old), Some(next)) => {
                if old.same_target(&next) {
                    if old.point != next.point {
                        self.events.push(next.event(Some(next.point)));
                    }
                } else {
                    self.events.push(old.into_leave());
                    self.events.push(next.event(Some(next.point)));
                }
                self.emitted_canvas_hover = Some(next);
            }
        }
    }

    pub(super) fn feedback(&mut self) {
        // 离开、越过起拖阈值或被抢占即撤销计时，回到原位也不能续按。
        if self.holding_pointer() && self.pressed.as_ref().is_none_or(|p| !p.clickable) {
            self.button_press = None;
            self.pressed = None;
        }
        let hovered = self.hover.as_ref().filter(|h| {
            self.hover_at.is_none()
                && !self.auto_hide(*h.blob.anchor()).is_bar()
                && !self.dragging_blob()
                && self.stationary_click.is_none_or(|(id, _)| id != h.blob)
        });
        let pressed = self
            .pressed
            .as_ref()
            .filter(|p| p.clickable && p.gesture != Gesture::Right)
            .map(|p| &p.hit)
            .filter(|h| h.slider.is_none() && self.hover.as_ref() == Some(*h))
            .or_else(|| {
                self.button_press
                    .as_ref()
                    .filter(|p| p.key.is_some())
                    .map(|p| &p.hit)
            })
            .or_else(|| self.slider.as_ref().filter(|s| s.dragging).map(|s| &s.hit));
        // 自绘状态使用和宿主相同的命中判定，即使主题禁用了缩放也要更新一次。
        let targets = [hovered.map(|h| h.blob), pressed.map(|h| h.blob)];
        self.dirty |= self.theme_feedback != targets && self.theme_shader_active();
        self.theme_feedback = targets;
        fn button(hit: &Hit) -> Option<(&BlobId, &Owner, &NodeId)> {
            Some((&hit.blob, hit.owner.as_ref()?, &hit.control()?.0))
        }
        self.content.feedback(
            hovered.and_then(button),
            pressed.and_then(button),
            self.reduced,
            self.theme
                .as_ref()
                .and_then(|t| t.press_scale)
                .unwrap_or(0.94),
        );
        for b in self
            .bodies
            .iter_mut()
            .filter(|b| b.presence != Presence::Retiring)
        {
            let anchor_click = self.arbiter.allows_anchor_click(b.id.anchor().parent());
            let hover = anchor_click && hovered.is_some_and(|h| h.blob == b.id);
            let down =
                anchor_click && pressed.is_some_and(|h| h.blob == b.id && h.control().is_none());
            let drag = self
                .drag
                .as_ref()
                .filter(|d| b.id == BlobId::Anchor(Anchor::Detached(d.id)));
            let dragging = drag.is_some() || self.dock_drag.is_some() && b.id.dock();
            let theme = self.theme.as_deref();
            let press_scale = theme.and_then(|t| t.press_scale).unwrap_or(0.96);
            let hover_scale = theme.and_then(|t| t.hover_scale);
            b.pressed = down;
            let multi = b.segments.len() > 1;
            // 仅实测空隙内允许主题主动放大；预览和避让仍不放大。Body::transform 逐帧约束回弹。
            let taskbar = b.taskbar_slot.is_some()
                || b.id.dock() && self.dock_position.taskbar()
                || drag.is_some_and(|d| d.taskbar.is_some());
            let taskbar_hover = hover && b.taskbar_slot.is_some() && hover_scale.is_some();
            b.scale.target = if self.reduced || !down && taskbar && !taskbar_hover {
                1.
            } else if dragging {
                1.04
            } else if b.in_expansion || multi {
                1.
            } else if down {
                press_scale
            } else if hover {
                hover_scale.unwrap_or(if b.owner.is_none() { 1.04 } else { 1.025 })
            } else {
                1.
            };
            let capsule =
                !multi && matches!(b.id, BlobId::Anchor(_)) && (!b.in_expansion || self.reduced);
            b.outline.target = f32::from(capsule && (hover || down && self.reduced));
            if self.reduced {
                b.surface_alpha.target = match (capsule && down, capsule && hover) {
                    (true, _) => f32::from(Color::SURFACE_PRESSED.a) / 255.,
                    (_, true) => f32::from(Color::SURFACE_HOVER.a) / 255.,
                    _ => 0.,
                };
            } else {
                b.surface_alpha.snap(0.);
            }
            for segment in &mut b.segments {
                let hit = |h: &Hit| {
                    anchor_click && h.blob == b.id && h.owner.as_ref() == Some(&segment.owner)
                };
                let down = multi && pressed.is_some_and(hit);
                segment.feedback.target = if down {
                    2.
                } else if multi && hovered.is_some_and(hit) {
                    1.
                } else {
                    0.
                };
                segment.scale.target = if down && !self.reduced {
                    press_scale
                } else {
                    1.
                };
            }
        }
    }

    /// 宿主检查岛外交互时，任一活动、更多或侧边读数的阅读区都有效。
    pub fn keeps_user_expansion(&self, p: Point) -> bool {
        self.reading_owners().any(|owner| match owner {
            Owner::Activity(id) => self
                .anchor_for(id)
                .is_some_and(|a| self.keeps_expansion(a.parent(), p)),
            Owner::Overflow(a) => self.keeps_expansion(*a, p),
            Owner::Alert(_) => false,
        })
    }

    pub(super) fn keeps_expansion(&self, anchor: Anchor, p: Point) -> bool {
        if self.focus_anchor() == Some(anchor) {
            return true;
        }
        // 菜单和捕获期间，不能用经过其他胶囊的指针替它们取消移出计时。
        if let Some(blob) = self
            .slider
            .as_ref()
            .map(|s| s.hit.blob)
            .or_else(|| self.page_drag_blob())
        {
            return blob.anchor().parent() == anchor;
        }
        !self.menu_open()
            && (self.within_expanded(anchor, p) || self.stationary_anchor(p) == Some(anchor))
    }

    fn within_expanded(&self, anchor: Anchor, p: Point) -> bool {
        let inside = |body: &Body| {
            body.contour(self.reduced)
                .rect()
                .outset(LEAVE_MARGIN)
                .contains(p.x, p.y)
        };
        if self.more_open_at(anchor) {
            return self.bodies.iter().any(|b| {
                b.presence == Presence::Live
                    && matches!(b.id, BlobId::Anchor(a) if a.parent() == anchor)
                    && inside(b)
            });
        }
        self.body(&BlobId::Expanded(anchor)).is_some_and(|b| {
            b.presence == Presence::Live
                && (inside(b) || self.body(&BlobId::Anchor(anchor)).is_some_and(inside))
        })
    }

    pub(super) fn hold_reading(&mut self) {
        if self.is_transient() {
            return;
        }
        let focus = self.focus_anchor();
        let capture = self
            .slider
            .as_ref()
            .map(|s| s.hit.blob)
            .or_else(|| self.page_drag_blob())
            .map(|blob| blob.anchor().parent());
        // 即使没有指针坐标，焦点和捕获也分别保护各自的阅读区。
        let held = |a| focus == Some(a) || capture == Some(a);
        let mut dock = held(Anchor::Dock) || self.over_dock() || self.more_open_at(Anchor::Dock);
        for (anchor, owner) in self.arbiter.decision().expansions() {
            if matches!(owner, Owner::Alert(_)) {
                continue;
            }
            // 首次移出才开始计时。其他组的重排、提醒和重复离开消息不改期。
            if self.awaiting_pointer.contains_key(&anchor)
                || held(anchor)
                || self.cursor.is_some_and(|p| self.keeps_expansion(anchor, p))
            {
                self.collapse_at.remove(&anchor);
                dock |= anchor == Anchor::Dock;
            } else {
                self.collapse_at
                    .entry(anchor)
                    .or_insert(self.now.saturating_add(COLLAPSE_DELAY));
            }
        }
        // Dock 上的提醒和侧边读数也能保护按需单元；其他组的阅读不延迟归还。
        if !dock && !self.user_expanded_at(Anchor::Dock) {
            dock = self
                .cursor
                .is_some_and(|p| self.within_expanded(Anchor::Dock, p));
        }
        self.arbiter.dock_hover(dock, self.now);
        // 退场墨迹可能与新横幅共用 BlobId，必须核对实际命中的发布。
        let hovered = self.hover.as_ref().and_then(|h| match h.blob {
            BlobId::Expanded(a) if h.owner.as_ref() == self.arbiter.decision().expanded(a) => {
                Some(a)
            }
            _ => None,
        });
        let banner = capture.into_iter().chain(hovered).chain(focus).find(|&a| {
            let Some(Owner::Alert(id)) = self.arbiter.decision().expanded(a) else {
                return false;
            };
            matches!(self.arbiter.alert(id), Some((_, InterruptionLevel::Banner)))
        });
        self.arbiter.hover_banner(banner, self.now);
    }

    fn dwell_action(&self) -> Option<DwellAction<'_>> {
        let hit = self.hover.as_ref()?;
        if let BlobId::Anchor(anchor) = hit.blob
            && let AutoHide::Bar(exit) = self.auto_hide(anchor)
        {
            return (self.cursor != exit
                && !self.pointer_captured()
                && !self.holds_capsule(anchor))
            .then_some(DwellAction::Reveal(anchor));
        }
        // 只响应活动正文，不代点控件，也不抢占提醒、更多或临时岛。
        let anchor = hit.blob.anchor().parent();
        let expanded = self.arbiter.decision().expanded(anchor);
        if self.pointer_captured()
            || self.navigating()
            || self.menu_open()
            || self.has_transient_at(anchor)
            || !matches!(expanded, None | Some(Owner::Activity(_)))
            || !matches!(hit.blob, BlobId::Anchor(Anchor::Dock | Anchor::Detached(_)))
            || !matches!(hit.owner, Some(Owner::Activity(_)))
            || hit.owner.as_ref() == expanded
            || hit.blocked
            || hit.control().is_some()
            || self.stationary_click.is_some_and(|(id, _)| id == hit.blob)
        {
            return None;
        }
        if self.expand_on_hover {
            return Some(DwellAction::Expand(hit));
        }
        // 侧边读数出现后锚点仍是 Minimal，继续移动无需再预约一次唤醒。
        if self.peek_origin.is_some()
            && self
                .density_hover
                .as_ref()
                .is_some_and(|(blob, owner)| *blob == hit.blob && Some(owner) == hit.owner.as_ref())
        {
            return None;
        }
        // 默认点按模式只为精简单元安排预览，普通单元高亮后即可休眠。
        self.segments(&hit.blob)
            .any(|s| s.kind == SegmentKind::Minimal && Some(s.owner) == hit.owner.as_ref())
            .then_some(DwellAction::Preview)
    }

    pub(super) fn schedule_dwell(&mut self, p: Point) {
        let delay = match self.dwell_action() {
            Some(DwellAction::Reveal(_)) => auto_hide::REVEAL_DELAY,
            Some(DwellAction::Expand(hit)) if self.user_expanded_at(hit.blob.anchor().parent()) => {
                SWITCH_DELAY
            }
            Some(_) => DWELL_DELAY,
            None => return,
        };
        self.dwell = Some((p, self.now.saturating_add(delay)));
    }

    pub(super) fn finish_dwell(&mut self) {
        // 换边等操作可在两帧之间直接改变几何，不能兑现旧位置的命中。
        if self.track_pointer() {
            self.update_auto_hide();
            return;
        }
        match self.dwell_action() {
            Some(DwellAction::Reveal(anchor)) => self.reveal_bar(anchor),
            Some(DwellAction::Preview) => self.update_density(true),
            Some(DwellAction::Expand(hit)) => self.activate_hit(hit.clone(), self.cursor, false),
            None => {}
        }
    }

    /// 用当前帧复核指针，返回命中目标是否改变。
    pub(super) fn track_pointer(&mut self) -> bool {
        if self.menu_open() || self.slider.is_some() || self.turning_page() {
            self.canvas_hover = None;
            self.canvas_synced = true;
            return false;
        }
        let Some(p) = self.cursor else {
            self.canvas_hover = None;
            self.canvas_synced = true;
            return false;
        };
        let (hit, canvas) = self.hit_test_at(p, self.can_hover_canvas());
        let hit = self
            .pressed
            .as_ref()
            .and_then(|press| self.held_capsule(press, p, hit.as_ref()))
            .or(hit);
        self.canvas_hover = canvas;
        self.canvas_synced = true;
        if let Some(press) = &mut self.pressed
            && Some(&press.hit) != hit.as_ref()
            && press.gesture != Gesture::Right
        {
            press.clickable = false;
        }
        let changed = hit != self.hover;
        if changed {
            // 动画或重排也会改变命中，只撤销旧目标，不能替静止的指针触发展开。
            self.dwell = None;
            // Entry debounce belongs to the Blob, including when crossing Segments or Buttons.
            self.hover_at = hit.as_ref().and_then(|h| {
                if self.hover.as_ref().is_some_and(|old| old.blob == h.blob) {
                    self.hover_at
                } else {
                    // 滚轮不足一格的余量只属于本次进入的 Blob。
                    self.wheel_delta = 0;
                    self.stationary_wheel = false;
                    // 黑条只等待恢复，不触发普通胶囊的悬停反馈。
                    (!self.auto_hide(*h.blob.anchor()).is_bar())
                        .then(|| self.now.saturating_add(HOVER_DELAY))
                }
            });
        }
        // 同一 Key 换位后仍是同一目标，但松手事件必须使用最新的 ViewPath。
        self.hover = hit;
        if changed {
            self.feedback();
        }
        self.hold_reading();
        changed
    }

    pub(super) fn leave(&mut self) {
        self.leave_bar();
        self.cursor = None;
        self.last_pointer_input = None;
        self.hover = None;
        self.hover_at = None;
        self.dwell = None;
        if let Some(press) = &mut self.pressed
            && press.gesture != Gesture::Right
        {
            press.clickable = false;
        }
        self.hold_reading();
        // 若离开时无法取得坐标，到期前最后一次采样仍可确认原点击位置。
        if let Some((blob, _)) = self.stationary_click
            && !self.user_expanded_at(blob.anchor().parent())
        {
            self.stationary_click = None;
        }
        self.feedback();
    }

    fn stationary_anchor(&self, p: Point) -> Option<Anchor> {
        let (blob, origin) = self.stationary_click?;
        (origin.distance(p) < 2.).then_some(blob.anchor().parent())
    }

    pub(super) fn pointer_move(&mut self, p: Point, gesture: bool) {
        let moved = self.cursor != Some(p);
        // 只认阅读区内的真实移动或手势，忽略同坐标补发的移动和其他胶囊上的滚轮。
        if (moved || gesture) && !self.awaiting_pointer.is_empty() {
            let hit = self.frame.hit(p).map(|b| b.id.anchor().parent());
            for (anchor, _) in self.arbiter.decision().expansions() {
                if self.awaiting_pointer.contains_key(&anchor)
                    && hit.is_none_or(|a| a == anchor)
                    && self.within_expanded(anchor, p)
                {
                    self.awaiting_pointer.remove(&anchor);
                }
            }
        }
        if moved {
            self.stationary_wheel = false;
        }
        if self.stationary_anchor(p).is_none() {
            self.stationary_click = None;
        }
        let previous = self.cursor.replace(p);
        let starting = !self.dragging_blob()
            && self
                .pressed
                .as_ref()
                .is_some_and(|press| press.reached_drag_threshold(p));
        if starting {
            self.lift(p);
        }
        if self.dock_drag.is_some() {
            self.move_dock(p);
        } else if let Some(d) = &self.drag {
            let id = d.id;
            let (grab, old_edge) = (d.grab, d.edge);
            let (monitor, viewport) = self.monitor_at(p);
            let crossed = self.monitors.len() > 1
                && previous.is_some_and(|old| self.monitor_at(old).0 != monitor);
            let previous_side = d
                .taskbar
                .filter(|_| !crossed)
                .and_then(Placement::taskbar_side);
            let taskbar = self
                .taskbar_at(viewport, p, previous_side)
                .map(|side| Placement::on_taskbar(monitor, side.fraction()));
            let switch = taskbar != d.taskbar;
            let edge = taskbar.map_or_else(
                || DockEdge::snap(viewport.work, p, old_edge.filter(|_| !crossed), false),
                |placement| placement.edge,
            );
            let anchor = Anchor::Detached(id);
            let relayout = starting || old_edge != edge || crossed || switch;
            if relayout {
                let drag = self.drag.as_mut().expect("拖动中");
                drag.edge = edge;
                drag.taskbar = taskbar;
                if switch {
                    drag.minimal = false;
                }
            }
            // 起拖首帧先确定吸附边，再同步落点，避免从任务栏拖出时短暂越过系统按钮。
            if starting || switch {
                self.update_parking();
            }
            if taskbar.is_none() {
                let size = if relayout {
                    self.capsule(anchor, self.owners(anchor), None).1
                } else {
                    self.parks[&id].size
                };
                let park = self.parks.get_mut(&id).expect("拖动中的胶囊");
                park.center = dragged_center(viewport, p, grab, size, edge);
                park.size = size;
            }
            let center = self.parks[&id].center;
            if let Some(b) = self.body_mut(&BlobId::Anchor(anchor)) {
                if crossed {
                    // 混合 DPI 屏幕之间的逻辑坐标可能不连续，不能让液桥和位置弹簧跨屏插值。
                    b.bridge = Default::default();
                    b.geom.x.snap(center.x);
                    b.geom.y.snap(center.y);
                    b.invalidate_content();
                } else if taskbar.is_none() {
                    b.geom.x.target = center.x;
                    b.geom.y.target = center.y;
                }
            }
            if crossed {
                // 锚点已可拖动时，展开体可能仍在收起。结束旧屏的附着和合体，
                // 否则同簇画布会横跨两个逻辑工作区，裁掉新屏上的锚点。
                self.bodies.retain_mut(|b| {
                    if b.bridge.target == Some(anchor) {
                        b.bridge = Default::default();
                        b.dirty = true;
                    }
                    b.id != BlobId::Expanded(anchor) && b.merge_into != Some(anchor)
                });
                self.content.move_to_monitor(&self.bodies, Some(anchor));
                self.dirty = true;
                // 即使布局未变，也要立即把被中断的合体墨迹交回目标单元。
                self.sync_content(None, Some(self.now), None);
            } else if relayout || moved && taskbar.is_none() && self.drags_alert(anchor) {
                self.sync(None);
            }
        }
        self.track_pointer();
        self.feedback();
        // 相对本轮起点测量，慢速横穿也会累积到半径之外。恰好 4 DIP 仍算停稳。
        if let Some((origin, _)) = self.dwell {
            let delta = |a: f32, b: f32| ((a - b).abs() - rounding_error(a, b)).max(0.);
            if delta(origin.x, p.x).hypot(delta(origin.y, p.y)) > 4. {
                self.dwell = None;
            }
        }
    }

    // 横幅可能在起拖后才到达，竖排 peek 也独立附着；平移时一并复核内侧位置和上下翻转。
    fn drags_alert(&self, anchor: Anchor) -> bool {
        self.body(&BlobId::Expanded(anchor)).is_some_and(|b| {
            b.presence == Presence::Live && matches!(b.owner, Some(Owner::Alert(_)))
        })
    }

    pub(super) fn dragged_dock(&self, size: Size) -> Rect {
        let d = self.dock_drag.as_ref().expect("Dock 拖动中");
        if self.dock_position.taskbar() {
            return self.dock_rect(size);
        }
        let p = self.cursor.unwrap_or(d.viewport.work.midpoint());
        let center = dragged_center(d.viewport, p, d.grab, size, d.edge);
        if let Some(edge) = d.edge {
            self.dock_position_rect(edge.position(d.viewport.work, center), d.viewport, size)
        } else {
            Rect::around(center, size)
        }
    }

    pub(super) fn move_dock(&mut self, p: Point) {
        let viewport = self.monitor_at(p).1;
        let old = self.dock_position;
        let previous = self.anchor_viewport(Anchor::Dock);
        let crossed = previous.monitor != viewport.monitor;
        let taskbar = self.taskbar_at(viewport, p, (!crossed && old.taskbar()).then_some(old));
        let d = self.dock_drag.as_mut().expect("Dock 拖动中");
        // 跨屏时按指针所在工作区预览，不能让旧屏的回差或坐标参与新屏吸附。
        d.viewport = viewport;
        let edge = DockEdge::snap(viewport.work, p, d.edge.filter(|_| !crossed), false);
        self.dock_position =
            taskbar.unwrap_or_else(|| edge.unwrap_or(old.edge()).position(viewport.work, p));
        // 工作区改变时保留同屏回差，但须和切换空隙一样立即避开系统按钮。
        let relocate = previous != viewport || old.switches_taskbar(self.dock_position);
        let changed = relocate || d.edge != edge;
        d.edge = edge;
        let id = BlobId::Anchor(Anchor::Dock);
        // 起拖和换边都按当前指针重排一次，避免先按原屏的停靠边做一遍布局。
        if changed
            || self.body(&id).is_some_and(|b| b.drop_target)
            || taskbar.is_none() && self.drags_alert(Anchor::Dock)
        {
            if relocate && !self.placements.is_empty() {
                self.update_parking();
            }
            self.sync(None);
            if relocate {
                self.snap_to_viewport(Some(Anchor::Dock));
                return;
            }
        }
        // 任务栏内的预览只取决于侧别。工作区内没有附着体时，纯平移只改弹簧目标。
        if !self.dock_position.taskbar()
            && let Some(b) = self.body(&id)
        {
            let size = Size::new(b.geom.width.target, b.geom.height.target);
            let center = self.dragged_dock(size).midpoint();
            let b = self.body_mut(&id).expect("Dock 存在");
            b.geom.x.target = center.x;
            b.geom.y.target = center.y;
        }
    }

    fn finish_dock_drag(&mut self, commit: bool) {
        let d = self.dock_drag.as_mut().expect("Dock 拖动中");
        let (viewport, original) = (d.viewport, d.original);
        let switched = !commit && original.switches_taskbar(self.dock_position);
        if !commit {
            self.dock_position = original;
        } else if !self.dock_position.taskbar()
            && let Some(p) = self.cursor
            && let Some(edge) = DockEdge::snap(viewport.work, p, d.edge, true)
        {
            // 在工作区内部松手时也按最终边重新测量，复用预览的抓取偏移和安全区。
            d.edge = Some(edge);
            self.dock_position = edge.position(viewport.work, p);
            let size = self
                .capsule(Anchor::Dock, self.owners(Anchor::Dock), None)
                .1;
            let actual = self.dragged_dock(size).midpoint();
            self.dock_position = if original.taskbar()
                || edge != original.edge()
                || actual.distance(self.dock_position_rect(original, viewport, size).midpoint())
                    > 0.5
            {
                edge.position(viewport.work, actual)
            } else {
                original
            };
        }
        if self.dock_position != original {
            self.reset_positions();
            self.events.push(StageEvent::Menu(MenuAction::DockPosition(
                self.dock_position,
            )));
        }
        self.dock_drag = None;
        self.last_targets.retain(|t| !t.id.dock());
        self.sync_parking();
        // 目标显示器仍由原策略决定，不让弹簧穿过屏间逻辑空隙或系统按钮。
        if viewport != self.viewport || switched {
            self.snap_to_viewport(Some(Anchor::Dock));
        }
    }

    fn lift(&mut self, p: Point) {
        let press = self.pressed.as_mut().expect("threshold requires a press");
        press.clickable = false;
        let (hit, origin, gesture) = (press.hit.clone(), press.origin, press.gesture);
        let BlobId::Anchor(source) = hit.blob else {
            if gesture == Gesture::Left && (p.y - origin.y).abs() > (p.x - origin.x).abs() {
                self.begin_page_drag(origin, p);
            }
            return;
        };
        // peek 只是借用一个单元，不能从提醒上起拖整组或把提醒写入 Placement。
        if self.is_transient() || matches!(hit.owner, Some(Owner::Alert(_))) {
            return;
        }
        let Some(body) = self.body(&hit.blob) else {
            return;
        };
        if body.in_expansion || body.presence != Presence::Live {
            return;
        }
        if source == Anchor::Dock && gesture != Gesture::Left {
            let center = body.geom.center();
            self.dock_drag = Some(DockDrag {
                grab: Point::new(origin.x - center.x, origin.y - center.y),
                original: self.dock_position,
                viewport: self.viewport,
                edge: Some(self.dock_position.edge()),
            });
            self.pressed = None;
            self.density_hover = None;
            self.peek_origin = None;
            return;
        }
        let whole = match source {
            Anchor::Dock | Anchor::More(..) => {
                if gesture == Gesture::Right {
                    return;
                }
                false
            }
            Anchor::Detached(group) => {
                gesture != Gesture::Left || self.parks[&group].members.len() == 1
            }
        };
        let segment = self
            .segments(&hit.blob)
            .find(|s| Some(s.owner) == hit.owner.as_ref());
        let (members, rect, minimal) = if whole && let Anchor::Detached(group) = source {
            (
                self.saved_group(group)
                    .map_or_else(|| self.parks[&group].members.clone(), |p| p.members.clone()),
                body.geom.rect(),
                false,
            )
        } else if let Some(s) = segment
            && let Owner::Activity(id) = s.owner
        {
            (
                vec![id.clone()],
                if body.segments.len() == 1 {
                    body.geom.rect()
                } else {
                    s.rect
                },
                s.kind == SegmentKind::Minimal,
            )
        } else {
            return;
        };
        let center = rect.midpoint();
        let grab = Point::new(origin.x - center.x, origin.y - center.y);
        let group = if let Anchor::Detached(id) = source
            && whole
        {
            id
        } else {
            let source_slot = body.taskbar_slot;
            let id = self.new_group();
            let mut body = Body::new(
                BlobId::Anchor(Anchor::Detached(id)),
                BoxMotion::new(rect, rect.capsule_radius()),
                1.,
            );
            // 撕出的单元也从原空隙起步，离开时与整条胶囊一样立即对齐工作区。
            body.taskbar_slot = source_slot;
            body.bridge.target = Some(source.parent());
            body.bridge.connected = true;
            self.bodies.push(body);
            id
        };
        self.order += 1;
        self.parks.insert(
            group,
            Park {
                flight: Flight::Drag,
                order: self.order,
                ..Default::default()
            },
        );
        self.drag = Some(Drag {
            id: group,
            on_demand: source.parent() == Anchor::Dock
                && self.arbiter.on_demand().contains(&members[0]),
            members,
            grab,
            minimal,
            sampled: false,
            edge: self.edge(source),
            taskbar: None,
        });
        self.pressed = None;
        if hit.blob.more() {
            self.arbiter.close_at(source.parent(), self.now);
        }
    }

    fn drop_target(
        &self,
        drag: &Drag,
        body: &Body,
        size: Size,
        zone: Rect,
    ) -> (Point, Option<Anchor>) {
        let contour = body.contour(self.reduced);
        // 首帧前松手或轮廓落后超过吸附边距时，旧液桥与实际落点可能分属吸附框两侧。
        let desired = self.parks[&drag.id].center;
        let lagging = !drag.sampled || desired.distance(contour.center) > DROP_MARGIN;
        let center = if drag.edge.is_some() || lagging {
            desired
        } else {
            contour.center
        };
        let landing_contour = if lagging {
            let rect = Rect::around(center, size);
            crate::geometry::Contour::new(
                rect,
                body.geom.radius.target.min(rect.capsule_radius()),
                body.exponent.target,
            )
        } else {
            contour
        };
        let pointer = self.cursor.unwrap_or(center);
        let mut connected = None;
        let mut nearest = None;
        let mut distance = f32::INFINITY;
        for b in self.bodies.iter().filter(|b| b.accepts_drop()) {
            let anchor = *b.id.anchor();
            let other = b.contour(self.reduced);
            let bounds = if b.id.dock() {
                zone
            } else {
                other.rect().outset(DROP_MARGIN)
            };
            // 吸附框可伸入工作区。任务栏目标只认指针，不认跳到侧边的预览中心或液桥。
            if (b.taskbar_slot.is_some() || b.id.dock() && self.top_bar_slot().is_some())
                && bounds.contains(pointer.x, pointer.y)
            {
                return (center, Some(anchor));
            }
            if drag.taskbar.is_some() || b.taskbar_slot.is_some() {
                continue;
            }
            if !lagging && body.bridge.connected && body.bridge.target == Some(anchor) {
                connected = Some(anchor);
                continue;
            }
            let gap = contour_gap(landing_contour, other);
            if gap < distance
                && (bounds.contains(center.x, center.y) || lagging && gap <= BRIDGE_GAP)
            {
                nearest = Some(anchor);
                distance = gap;
            }
        }
        (center, connected.or(nearest))
    }

    fn drop_group(&mut self) {
        let drag = self.drag.as_mut().expect("脱离 Blob 拖动中");
        drag.minimal = false;
        let anchor = Anchor::Detached(drag.id);
        let (segments, mut size) = self.capsule(anchor, self.owners(anchor), None);
        let drag = self.drag.take().expect("脱离 Blob 拖动中");
        let Some(body) = self.body(&BlobId::Anchor(anchor)) else {
            return;
        };
        let zone = self.dock_zone();
        let (center, target) = self.drop_target(&drag, body, size, zone);
        let pointer = self.cursor.unwrap_or(center);
        let (monitor, viewport) = self.monitor_at(pointer);
        // 原屏原侧松手不重新排队，其他落点移到停放顺序末尾。
        let staying = target.is_none()
            && drag.taskbar.is_some()
            && self
                .saved_group(drag.id)
                .is_some_and(|g| Some(g.placement) == drag.taskbar);
        if !staying {
            self.remove_saved_members(&drag.members);
        }
        let mut edge = drag.edge;
        let mut landing = None;
        if target.is_none() && drag.taskbar.is_some() {
            landing = Some(center);
        } else if target.is_none() {
            let others: Vec<_> = self
                .parks
                .iter()
                .filter(|(k, _)| **k != drag.id)
                .map(|(_, p)| Rect::around(p.center, p.size))
                .collect();
            size = self.parking_size(&segments, size, edge);
            landing = clamp_parked(viewport, zone, center, size, &others, edge);
            if landing.is_none() && edge.is_some() {
                // 整条边都放不下时按自由横排重新测量；仅工作区也无处可放才归位。
                edge = None;
                let (segments, preview) = self.capsule(anchor, self.owners(anchor), None);
                size = self.parking_size(&segments, preview, edge);
                landing = clamp_outside(viewport, zone, center, size, &others);
            }
        }
        if let Some(center) = landing {
            let park = self.parks.get_mut(&drag.id).expect("drag has a Park");
            park.center = center;
            park.size = size;
            park.flight = Flight::Release;
            if !staying {
                let placement = drag.taskbar.unwrap_or_else(|| Placement {
                    monitor,
                    edge,
                    ..viewport.placement(center)
                });
                self.placements.push((
                    drag.id,
                    DetachedGroup {
                        members: drag.members,
                        placement,
                    },
                ));
            }
        } else {
            let target = target.unwrap_or(Anchor::Dock);
            let edge = self.edge(target).unwrap_or(DockEdge::Top);
            let drop_at = edge.along(pointer);
            let before = self
                .segments(&BlobId::Anchor(target))
                .find_map(|s| match s.owner {
                    Owner::Activity(id) if edge.along(s.rect.midpoint()) > drop_at => {
                        Some(id.clone())
                    }
                    _ => None,
                });
            self.parks.remove(&drag.id);
            match target {
                Anchor::Dock => self.arbiter.insert_in_dock(&drag.members, before.as_ref()),
                Anchor::More(..) => unreachable!("更多行不能接收合体"),
                Anchor::Detached(key) => {
                    let (_, group) = self
                        .placements
                        .iter_mut()
                        .find(|(id, _)| *id == key)
                        .expect("stationary target has a Placement");
                    let at = before
                        .and_then(|id| group.members.iter().position(|i| *i == id))
                        .unwrap_or(group.members.len());
                    group.members.splice(at..at, drag.members);
                }
            }
            self.merge_group(drag.id, target);
        }
        self.update_parking();
        if let Some(Anchor::Detached(key)) = target
            && let Some(park) = self.parks.get(&key)
            && let Some((_, saved)) = self.placements.iter_mut().find(|(id, _)| *id == key)
            && !saved.placement.taskbar
        {
            saved.placement = Placement {
                monitor,
                edge: saved.placement.edge,
                ..viewport.placement(park.center)
            };
        }
        self.publish_placements();
        self.sync(None);
    }

    pub(super) fn release(&mut self, click: bool) {
        // 合并的鼠标消息可能直到 Up 才第一次越过起拖阈值。
        if self.turning_page() {
            self.finish_page_drag(self.cursor.filter(|_| click));
            return;
        }
        if self.dock_drag.is_some() {
            self.finish_dock_drag(click);
            return;
        }
        if self.drag.is_some() {
            self.drop_group();
            return;
        }
        if let Some(press) = self.pressed.take()
            && click
            && press.clickable
            && let Some(p) = self.cursor
            // Up 已通过 pointer_move 复核本帧命中，包括按压缩放补偿。
            && let Some(hit) = self.hover.clone()
        {
            if press.gesture == Gesture::Right {
                self.open_menu(hit, p, false);
                return;
            }
            if hit == press.hit {
                if matches!(hit.owner, Some(Owner::Overflow(_))) && press.gesture != Gesture::Left {
                    self.feedback();
                    return;
                }
                self.activate_hit(hit, Some(p), true);
                return;
            }
        }
        self.feedback();
    }

    // 本体没有按钮墨迹，按下时须有本条提醒的内容达到与控件相同的可交互阈值。
    pub(super) fn alert_ready(&self, hit: &Hit) -> bool {
        if hit.alert_action(&self.arbiter).is_none() {
            return true;
        }
        let mut ready = false;
        if let Some(body) = self.body(&hit.blob) {
            self.content.visit(body, self.reduced, true, |cmd| {
                ready |= cmd.interactive && Some(cmd.owner) == hit.owner.as_ref();
            });
        }
        ready
    }

    pub(super) fn activity_anchor(&self, id: &ActivityId) -> Anchor {
        // 更多行只负责命中；折叠项在所属胶囊内切换，未唤出的按需项归 Dock。
        self.anchor_for(id).unwrap_or(Anchor::Dock).parent()
    }

    fn has_transient_at(&self, anchor: Anchor) -> bool {
        // 非附着来源只借用 Dock 展开位，选屏仍由外部位置决定。
        self.transient_anchor()
            .is_some_and(|source| self.source_anchor(source).unwrap_or(Anchor::Dock) == anchor)
    }

    pub(super) fn reveal_activity(&mut self, id: ActivityId) -> Anchor {
        let anchor = self.activity_anchor(&id);
        self.wake_anchor(anchor);
        let seat = WheelSeat::Activity(id);
        if anchor == Anchor::Dock {
            self.arbiter.show_dock_seat(&seat, self.now);
        }
        self.focus_seat(anchor, seat);
        anchor
    }

    pub(super) fn open_activity(&mut self, id: ActivityId, toggle: bool) {
        // 先核对目标再交接展开位，无效快捷键不能关闭当前临时岛。
        if self.pointer_captured() || !self.arbiter.can_open_activity(&id) {
            return;
        }
        let anchor = self.activity_anchor(&id);
        if matches!(&self.hover, Some(h) if h.blob.moves_with(anchor)) {
            self.dwell = None;
        }
        if self.has_transient_at(anchor) {
            self.dismiss_transient(self.now);
        }
        let owner = Owner::Activity(id.clone());
        let expanded = self.arbiter.decision().expanded(anchor) == Some(&owner);
        if expanded && !toggle {
            // 显式展开也可从列表切到编辑页。只授权当前文档，不重置已有的编辑或接管其他岛。
            if self.editor.is_none()
                && self.menu.is_none()
                && self.focus_anchor().is_none_or(|a| a == anchor)
                && let Some(hit) = self.autofocus(anchor)
            {
                self.pending_editor = Some(hit);
                self.dirty = true;
            }
            return;
        }
        // 快捷键只交接目标岛上的菜单、编辑或导航，其他岛仍按原焦点阅读。
        if self.focus_anchor() == Some(anchor) {
            self.exit_interaction();
        }
        if expanded {
            self.close_at(anchor);
            return;
        }
        let anchor = self.reveal_activity(id);
        // 单击路径会立即复核原指针位置；快捷键展开时指针可能还在岛外。
        self.awaiting_pointer.insert(anchor, owner.clone());
        self.activate_hit(
            Hit {
                blob: BlobId::Anchor(anchor),
                owner: Some(owner),
                button: None,
                toggle: None,
                slider: None,
                blocked: false,
            },
            None,
            true,
        );
        if self.cursor.is_none() {
            self.hold_reading();
        }
    }

    pub(super) fn activate_hit(&mut self, hit: Hit, click_point: Option<Point>, explicit: bool) {
        if hit.blocked || !self.allows_input(hit.blob) {
            return;
        }
        let anchor = hit.blob.anchor().parent();
        if explicit {
            self.interaction_anchor = Some(anchor);
        }
        if let Some(Owner::Activity(id)) = &hit.owner
            && self.editor_target(&hit).is_some()
        {
            // 重载宽限期仍可阅读旧快照，但不能把草稿交给新代。
            if self.arbiter.activity_live(id) {
                self.begin_editing(hit, click_point);
            }
            self.feedback();
            return;
        }
        let mut open_at = None;
        let mut opened = false;
        let peek = self.arbiter.decision().peek(anchor).cloned();
        if let Some(id) = hit.alert_action(&self.arbiter) {
            // 借用带版本的结束回执，避免同 ID 更新后旧点击打开新的目标。
            self.arbiter
                .finish(id, AlertEndReason::Activated(self.interaction), self.now);
        } else if let (Some(owner), Some((node, path))) = (&hit.owner, hit.button) {
            // 分段选择沿用按钮路由，但调整值不代表处理完 Alert。
            let choice = matches!(node, NodeId::Stable(layout::Identity::Choice(..)));
            if choice && !self.content.can_select(owner, &node) {
                self.feedback();
                return;
            }
            // 按钮回调可使展开体换档甚至翻到锚点另一侧。保护原点击点，只抑制移到
            // 指针下的锚点悬停，不打断仍在原位的按钮反馈。
            if let (Owner::Activity(_), BlobId::Expanded(anchor), Some(p)) =
                (owner, hit.blob, click_point)
            {
                self.stationary_click = Some((BlobId::Anchor(anchor), p));
            }
            self.events.push(StageEvent::Click {
                serial: self.interaction,
                owner: owner.clone(),
                node,
                path,
                toggle: hit.toggle,
            });
            // 分段选择、开关和滑块都在原位调整，只有普通按钮确认并结束 Alert。
            if !choice
                && hit.toggle.is_none()
                && let Owner::Alert(id) = owner
            {
                self.arbiter.finish(id, AlertEndReason::User, self.now);
            }
        } else if matches!(hit.blob, BlobId::Anchor(_))
            || self.arbiter.decision().expanded(anchor).is_none()
        {
            match hit.owner {
                Some(Owner::Overflow(_)) => {
                    self.toggle_more(anchor, click_point);
                    return;
                }
                Some(Owner::Activity(id)) => {
                    let before = self.arbiter.decision().expanded(anchor).cloned();
                    if hit.blob.more() {
                        self.reveal_activity(id.clone());
                    }
                    self.arbiter.click_activity(&id, self.now);
                    let after = self.arbiter.decision().expanded(anchor);
                    if after != before.as_ref() {
                        opened = matches!(after, Some(Owner::Activity(_)));
                        if opened {
                            open_at = click_point.map(|p| (hit.blob, p));
                        }
                        let multi = self.body_mut(&hit.blob).filter(|b| b.segments.len() > 1);
                        let keep_click = opened || multi.is_some();
                        if let Some(body) = multi {
                            for s in &mut body.segments {
                                s.feedback.snap(0.);
                            }
                            body.content_revision = body.content_revision.wrapping_add(1);
                            body.dirty = true;
                        }
                        // 在别处用快捷键展开时，原锚点仍可依赖静止的点击位置。
                        if let Some(p) = click_point.filter(|_| keep_click) {
                            self.stationary_click = Some((BlobId::Anchor(anchor), p));
                        } else {
                            self.stationary_click
                                .take_if(|(blob, _)| blob.anchor().parent() == anchor);
                        }
                    }
                }
                Some(Owner::Alert(id)) => self.arbiter.finish(&id, AlertEndReason::User, self.now),
                None if matches!(
                    self.arbiter.decision().expanded(anchor),
                    Some(Owner::Alert(_))
                ) =>
                {
                    // 只有 banner 允许点击空白锚点关闭，prominent 的锚点不接收操作。
                    self.close_at(anchor);
                    return;
                }
                None if hit.blob.dock() && self.arbiter.decision().dock.is_empty() => {
                    let idle = self.arbiter.decision().expanded(anchor).is_none()
                        && !self.arbiter.hidden();
                    self.arbiter.click_idle(self.now);
                    if idle
                        && self.arbiter.decision().dock.is_empty()
                        && !self.reduced
                        && let Some(b) = self.body_mut(&hit.blob)
                    {
                        b.scale_x.target = 1.05;
                    }
                }
                _ => {}
            }
        }
        // 直接处理 peek 或展开相邻 Activity 都可能换掉首单元，键盘操作也须立即避让。
        if !self.parks.is_empty() && peek.as_ref() != self.arbiter.decision().peek(anchor) {
            self.update_parking();
        }
        self.sync_content(None, None, open_at);
        // 只有明确点击或键盘展开才授权一次。等正文实际可交互后再挂载，悬停不借焦点。
        if explicit && opened && self.focus_anchor().is_none_or(|a| a == anchor) {
            self.pending_editor = self.autofocus(anchor);
        }
    }
}

fn dragged_center(
    viewport: Viewport,
    p: Point,
    grab: Point,
    size: Size,
    edge: Option<DockEdge>,
) -> Point {
    // 变向后将原抓取偏移收进新轮廓，避免用长边的偏移把短边推离指针。
    let offset = |v: f32, span: f32| v.clamp(-span * 0.5, span * 0.5);
    let center = Point::new(
        p.x - offset(grab.x, size.width),
        p.y - offset(grab.y, size.height),
    );
    edge.map_or(center, |e| e.place(viewport, center, size).midpoint())
}
