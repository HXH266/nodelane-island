use super::*;

pub(super) const REVEAL_DELAY: Duration = Duration::from_millis(200);
const BAR: Size = Size::new(64., 8.);

// 停稳沿用 Stage 的单指针计时。每个常驻锚点只保存自己的移出期限和防回触坐标。
#[derive(Clone, Copy, Default)]
pub(super) enum AutoHide {
    #[default]
    Visible,
    Revealed(Point),
    Waiting {
        at: Duration,
        exit: Option<Point>,
    },
    Bar(Option<Point>),
}

impl AutoHide {
    pub(super) fn is_bar(self) -> bool {
        matches!(self, Self::Bar(_))
    }

    fn update(
        &mut self,
        delay: Option<AutoHideDelay>,
        now: Duration,
        cursor: Option<Point>,
        over: bool,
    ) {
        let Some(delay) = delay else {
            *self = Self::Visible;
            return;
        };
        // 回到普通边距时轮廓会离开静止指针。「移出即隐藏」也给这次唤出留移入时间。
        let stationary = matches!(*self, Self::Revealed(p) if Some(p) == cursor);
        match self {
            Self::Bar(exit) => {
                if over && *exit != cursor {
                    *exit = None;
                }
            }
            _ if over && !stationary => *self = Self::Visible,
            _ if over => {}
            Self::Waiting { exit, .. } => {
                // 补发移动和快照刷新不改期；无坐标的离开消息也不能抹掉最后的边缘落点。
                if cursor.is_some() {
                    *exit = cursor;
                }
            }
            _ => {
                let delay = if stationary && delay.seconds() == 0 {
                    AutoHideDelay::default()
                } else {
                    delay
                };
                *self = Self::Waiting {
                    at: now.saturating_add(Duration::from_secs(delay.seconds().into())),
                    exit: cursor,
                };
            }
        }
    }
}

fn state(dock: AutoHide, parks: &BTreeMap<GroupId, Park>, anchor: Anchor) -> AutoHide {
    match anchor {
        Anchor::Dock => dock,
        Anchor::Detached(id) => parks.get(&id).map_or(AutoHide::Visible, |p| p.hide),
        Anchor::More(..) => AutoHide::Visible,
    }
}

// 同步墨迹时只借用两处状态，避免复制分组或临时收集所有黑条。
pub(super) fn bars(
    dock: AutoHide,
    parks: &BTreeMap<GroupId, Park>,
) -> impl Fn(BlobId) -> bool + '_ {
    move |blob| matches!(blob, BlobId::Anchor(a) if state(dock, parks, a).is_bar())
}

impl<M: TextMeasurer> Stage<M> {
    pub(super) fn auto_hide(&self, anchor: Anchor) -> AutoHide {
        state(self.dock_hide, &self.parks, anchor)
    }

    fn auto_hide_mut(&mut self, anchor: Anchor) -> Option<&mut AutoHide> {
        match anchor {
            Anchor::Dock => Some(&mut self.dock_hide),
            Anchor::Detached(id) => Some(&mut self.parks.get_mut(&id)?.hide),
            Anchor::More(..) => None,
        }
    }

    fn hide_states(&self) -> impl Iterator<Item = AutoHide> {
        std::iter::once(self.dock_hide).chain(self.parks.values().map(|p| p.hide))
    }

    fn hide_states_mut(&mut self) -> impl Iterator<Item = &mut AutoHide> {
        std::iter::once(&mut self.dock_hide).chain(self.parks.values_mut().map(|p| &mut p.hide))
    }

    pub(super) fn any_bar(&self) -> bool {
        self.hide_states().any(AutoHide::is_bar)
    }

    pub(super) fn restart_auto_hide(&mut self) {
        for state in self.hide_states_mut() {
            if matches!(state, AutoHide::Waiting { .. }) {
                *state = AutoHide::Visible;
            }
        }
    }

    pub(super) fn auto_hide_deadline(&self) -> Option<Duration> {
        self.hide_states()
            .filter_map(|s| match s {
                AutoHide::Waiting { at, .. } => Some(at),
                _ => None,
            })
            .min()
    }

    pub(super) fn expire_auto_hide(&mut self, through: Duration) {
        let mut changed = false;
        // 同批到期的锚点只做一次布局，不能因第一个收起而延后其他胶囊。
        for state in self.hide_states_mut() {
            if let AutoHide::Waiting { at, exit } = *state
                && at <= through
            {
                *state = AutoHide::Bar(exit);
                changed = true;
            }
        }
        if changed {
            // 黑条始终回原边，唤出后再由新版快照决定是否移动。
            for park in self.parks.values_mut().filter(|p| p.hide.is_bar()) {
                if park.temporary.take().is_some() {
                    self.positioning.sent = None;
                }
            }
            self.sync(None);
        }
    }

    pub(super) fn holds_capsule(&self, anchor: Anchor) -> bool {
        let decision = self.arbiter.decision();
        self.arbiter.hidden()
            || self.is_transient()
            || decision.peek(anchor).is_some()
            || decision.expanded(anchor).is_some()
            || self.focus_anchor() == Some(anchor)
            || self.pressed.as_ref().is_some_and(|p| p.hit.blob.moves_with(anchor))
            || self.slider.as_ref().is_some_and(|s| s.hit.blob.moves_with(anchor))
            || self.page_drag_blob().is_some_and(|b| b.moves_with(anchor))
            || self.transient_anchor().and_then(|s| self.source_anchor(s)) == Some(anchor)
            // 起拖时 Dock 始终是归位目标，其他组仍按各自的位置和交互计时。
            || anchor == Anchor::Dock && self.dragging_blob()
    }

    fn allows_activity_hold(&self, anchor: Anchor) -> bool {
        self.auto_hide_dock
            && self.hide_policy.keep_visible_during_activity
            && !self.arbiter.hidden()
            && (anchor != Anchor::Dock
                || self.foreground_effect(self.foreground) != Foreground::Maximized)
    }

    fn requests_hold(&self, owner: &Owner) -> bool {
        matches!(owner, Owner::Activity(id)
            if self.arbiter.activity(id).is_some_and(|a| a.prevent_auto_hide))
    }

    // 黑条没有可见单元。先按仲裁结果筛选，只有存在请求时才试排普通胶囊。
    pub(super) fn may_reveal_for_activity(&self, anchor: Anchor) -> bool {
        self.allows_activity_hold(anchor)
            && self
                .arbiter
                .decision()
                .members(anchor)
                .iter()
                .any(|o| self.requests_hold(o))
    }

    pub(super) fn segments_request_hold(&self, segments: &[SegmentPlan]) -> bool {
        segments.iter().any(|s| self.requests_hold(&s.owner))
    }

    // 以目标布局为准，排除退场残影、更多行和折叠项。布局改变后同批复核。
    fn activity_holds(&self, anchor: Anchor) -> bool {
        self.allows_activity_hold(anchor)
            && self
                .last_targets
                .iter()
                .any(|t| t.id == BlobId::Anchor(anchor) && self.segments_request_hold(&t.segments))
    }

    // 提醒和展开必须在生成布局目标前还原所属胶囊，避免先附到黑条再跳到正文。
    pub(super) fn update_auto_hide(&mut self) {
        let over = self.hover.as_ref().map(|h| h.blob.anchor().parent());
        let dock = (self.can_hide_dock()
            && !self.holds_capsule(Anchor::Dock)
            && !self.activity_holds(Anchor::Dock))
        .then_some(if self.auto_hide_dock {
            self.auto_hide_delay
        } else {
            AutoHideDelay::default()
        });
        self.dock_hide
            .update(dock, self.now, self.cursor, over == Some(Anchor::Dock));
        for (id, group) in &self.placements {
            let anchor = Anchor::Detached(*id);
            let enabled = self.auto_hide_dock
                && group.placement.edge.is_some()
                && !self.holds_capsule(anchor)
                && !self.activity_holds(anchor);
            if let Some(park) = self.parks.get_mut(id) {
                let delay =
                    (enabled && park.flight == Flight::Parked).then_some(self.auto_hide_delay);
                park.hide
                    .update(delay, self.now, self.cursor, over == Some(anchor));
            }
        }
    }

    pub(super) fn wake_anchor(&mut self, anchor: Anchor) {
        if let Some(state) = self.auto_hide_mut(anchor.parent()) {
            *state = AutoHide::Visible;
        }
    }

    pub(super) fn reveal_bar(&mut self, anchor: Anchor) {
        let Some(point) = self.cursor else { return };
        if let Some(state) = self.auto_hide_mut(anchor) {
            *state = AutoHide::Revealed(point);
            self.sync(None);
        }
    }

    pub(super) fn leave_bar(&mut self) {
        // 仅真实离开命中的黑条才允许从同一像素重新进入。
        if let Some(anchor) = self.hover.as_ref().map(|h| *h.blob.anchor())
            && let Some(AutoHide::Bar(exit)) = self.auto_hide_mut(anchor)
        {
            *exit = None;
        }
    }

    pub(super) fn align_bar(&self, anchor: Anchor, rect: &mut Rect) {
        let viewport = self.anchor_viewport(anchor);
        let work = viewport.work;
        // 沿边坐标由原停放点或任务栏侧别决定，只移动垂直于边缘的轴。
        match self.edge(anchor) {
            Some(DockEdge::Top) if anchor == Anchor::Dock => rect.y = self.dock_top(viewport),
            Some(DockEdge::Top) => rect.y = work.y,
            Some(DockEdge::Bottom) => {
                let bounds = self.anchor_taskbar(anchor).map_or(work, |(_, slot)| slot);
                rect.y = bounds.bottom() - rect.height;
            }
            Some(DockEdge::Left) => rect.x = work.x,
            Some(DockEdge::Right) => rect.x = work.right() - rect.width,
            None => {}
        }
    }
}

pub(super) fn bar_size(vertical: bool) -> Size {
    if vertical {
        Size::new(BAR.height, BAR.width)
    } else {
        BAR
    }
}

// 按实际轮廓和边距逐渐压平外侧两角，换边或中断收起时自然恢复圆角。
pub(super) fn flat_edge(rect: Rect, bounds: Rect) -> f32 {
    let bar = smoothstep(IDLE_SIZE.height, BAR.height, rect.width.min(rect.height));
    let flat = |gap| smoothstep(crate::TOP_MARGIN, 0., gap);
    bar * if rect.width < rect.height {
        flat(bounds.right() - rect.right()) - flat(rect.x - bounds.x)
    } else {
        flat(bounds.bottom() - rect.bottom()) - flat(rect.y - bounds.y)
    }
}
