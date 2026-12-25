use super::*;

/// 仅公开常驻轮廓，不含 Placement、成员或插件身份。0 为 Dock，其余标识只在本次会话有效。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionTarget {
    pub id: u64,
    pub home: Rect,
    pub work_area: Rect,
    pub monitor: Rect,
    pub scale: f32,
    pub edge: Option<DockEdge>,
    pub pinned: bool,
    pub compact: bool,
    pub hovered: bool,
    pub dragging: bool,
    pub movable: bool,
}

#[derive(Default)]
pub(super) struct Positioning {
    owner: Option<(Arc<str>, u64)>,
    displays: Vec<(Rect, Point, f32)>,
    pub(super) sent: Option<Arc<[PositionTarget]>>,
    revision: u64,
    pub(super) temporary: Option<Point>,
}

impl<M: TextMeasurer> Stage<M> {
    /// 每屏分别提供 Stage 中的范围、按本屏比例折算的桌面原点和比例。
    pub fn set_position_displays(
        &mut self,
        displays: impl IntoIterator<Item = (Rect, Point, f32)>,
    ) {
        self.positioning.displays.clear();
        self.positioning.displays.extend(displays);
    }

    pub(super) fn reset_positions(&mut self) -> bool {
        self.positioning.sent = None;
        let mut moved = self.positioning.temporary.take().is_some();
        for park in self.parks.values_mut() {
            moved |= park.temporary.take().is_some();
        }
        moved
    }

    pub(super) fn set_position_provider(&mut self, owner: Option<(Arc<str>, u64)>) {
        self.positioning.owner = owner;
        if self.reset_positions() {
            self.sync(None);
        }
    }

    fn position_targets(&self) -> impl Iterator<Item = PositionTarget> + '_ {
        std::iter::once(Anchor::Dock)
            .chain(self.parks.keys().copied().map(Anchor::Detached))
            .filter_map(|anchor| self.position_target(anchor))
    }

    fn position_target(&self, anchor: Anchor) -> Option<PositionTarget> {
        let (id, v, home, edge, taskbar, ready, dragging) = match anchor {
            Anchor::Dock => {
                let dock = self.committed_dock_position();
                let target = self.last_targets.first().filter(|t| t.id.dock());
                let size = target.map_or_else(
                    || self.idle_zone_size(),
                    |t| Size::new(t.rect.width, t.rect.height),
                );
                // 拖动预览逐像素改写 dock_position，快照只能使用松手前已提交的位置。
                let home = if self.dock_drag.is_some() {
                    self.dock_position_rect(dock, self.viewport, size)
                } else {
                    self.dock_rect(size)
                };
                (
                    0,
                    self.viewport,
                    home,
                    Some(dock.edge()),
                    dock.taskbar(),
                    target.is_some_and(|t| !t.segments.is_empty()),
                    self.dock_drag.is_some(),
                )
            }
            Anchor::Detached(id) => {
                let placement = self.saved_group(id)?.placement;
                let p = self.parks.get(&id)?;
                let v = self.anchor_viewport(anchor);
                // 使用宿主实际排好的原位，不回传策略位移或飞行中的插值坐标。
                let home = Rect::around(
                    if p.flight == Flight::Drag {
                        v.parked(placement, p.size)
                    } else {
                        p.center
                    },
                    p.size,
                );
                (
                    id.0,
                    v,
                    home,
                    placement.edge,
                    placement.taskbar,
                    p.flight == Flight::Parked,
                    p.flight == Flight::Drag,
                )
            }
            Anchor::More(..) => return None,
        };
        let monitor = v.monitor;
        let (_, origin, scale) = self
            .positioning
            .displays
            .iter()
            .find(|d| d.0 == monitor)
            .copied()
            .unwrap_or((monitor, Point::new(0., 0.), 1.));
        let local = |r: Rect| Rect::new(r.x - monitor.x, r.y - monitor.y, r.width, r.height);
        // 拖动中的轮廓追赶指针，不把弹簧反复穿过指针当作悬停切换。
        let hovered = !dragging
            && self
                .hover
                .as_ref()
                .is_some_and(|h| h.blob.moves_with(anchor));
        let pinned = taskbar || edge == Some(DockEdge::Top) && self.has_top_bar(v);
        let compact = ready
            && !self.auto_hide(anchor).is_bar()
            && !self.more_open_at(anchor)
            && self.arbiter.decision().expanded(anchor).is_none();
        // 黑条唤出后指针可能仍在原位边距里，目标不能从指针下逃开。
        let can_hide = if id == 0 {
            self.can_hide_dock()
        } else {
            self.auto_hide_dock && edge.is_some()
        };
        let near = can_hide
            && self
                .cursor
                .is_some_and(|p| home.outset(crate::TOP_MARGIN).contains(p.x, p.y));
        Some(PositionTarget {
            id,
            home: local(home),
            work_area: local(v.work),
            monitor: Rect::new(origin.x, origin.y, monitor.width, monitor.height),
            scale,
            edge,
            pinned,
            compact,
            hovered,
            dragging,
            movable: compact
                && !pinned
                && !hovered
                && !near
                && !self.dragging_blob()
                && self.preview.is_none()
                && !self.menu_open()
                && !self.holds_capsule(anchor),
        })
    }

    pub(super) fn changed_position_context(&mut self) -> Option<StageEvent> {
        let (plugin, generation) = self.positioning.owner.as_ref()?;
        if self
            .positioning
            .sent
            .as_ref()
            .is_some_and(|last| self.position_targets().eq(last.iter().copied()))
        {
            return None;
        }
        let context: Arc<[_]> = self.position_targets().collect();
        self.positioning.sent = Some(context.clone());
        self.positioning.revision += 1;
        Some(StageEvent::PositionContext {
            plugin: plugin.clone(),
            generation: *generation,
            revision: self.positioning.revision,
            context,
        })
    }

    pub(super) fn apply_positions(
        &mut self,
        generation: u64,
        revision: u64,
        points: &[(u64, Point)],
    ) {
        let Some(sent) = &self.positioning.sent else {
            return;
        };
        // 同批输入可能已经改变实际状态。整份校验后再一次重排，避免只移动半组。
        if self.positioning.owner.as_ref().map(|o| o.1) != Some(generation)
            || revision != self.positioning.revision
        {
            return;
        }
        if !self.position_targets().eq(sent.iter().copied()) {
            self.positioning.sent = None;
            return;
        }
        if points.len() > sent.len()
            || points.iter().enumerate().any(|(i, (id, p))| {
                !p.x.is_finite()
                    || !p.y.is_finite()
                    || points[..i].iter().any(|(key, _)| key == id)
                    || !sent.iter().any(|t| t.id == *id && t.movable)
            })
        {
            return;
        }
        let proposed = |ctx: &PositionTarget| {
            let v = if ctx.id == 0 {
                self.viewport
            } else {
                self.anchor_viewport(Anchor::Detached(GroupId(ctx.id)))
            };
            let moved = points.iter().find(|(id, _)| *id == ctx.id).map(|(_, p)| {
                v.fit_rect(
                    v.monitor.x + p.x,
                    v.monitor.y + p.y,
                    Size::new(ctx.home.width, ctx.home.height),
                )
            });
            let home = Rect::new(
                v.monitor.x + ctx.home.x,
                v.monitor.y + ctx.home.y,
                ctx.home.width,
                ctx.home.height,
            );
            (ctx.id, moved, home)
        };
        // 先验证整批的最终边界。锁定目标以当前布局（含展开体）为准，不能借移动邻岛挤走它。
        let proposed: Vec<_> = sent.iter().filter(|t| t.movable).map(proposed).collect();
        for &(id, moved, home) in &proposed {
            // 归位也是移动：原位可能已被当前锁定的邻岛占用。
            if moved.is_none()
                && (if id == 0 {
                    self.positioning.temporary
                } else {
                    self.parks[&GroupId(id)].temporary
                })
                .is_none()
            {
                continue;
            }
            let rect = moved.unwrap_or(home);
            // 分数 DPI 下允许边界换算末位误差。
            let margin = rect.outset(DROP_MARGIN - 0.001);
            let overlaps = |r: Rect| {
                margin.x < r.right()
                    && margin.right() > r.x
                    && margin.y < r.bottom()
                    && margin.bottom() > r.y
            };
            if proposed
                .iter()
                .any(|&(key, moved, home)| key != id && overlaps(moved.unwrap_or(home)))
                || self.last_targets.iter().any(|t| {
                    let key = match t.id {
                        BlobId::Anchor(Anchor::Dock) => 0,
                        BlobId::Anchor(Anchor::Detached(key)) => key.0,
                        _ => return overlaps(t.rect),
                    };
                    !proposed.iter().any(|p| p.0 == key) && overlaps(t.rect)
                })
            {
                return;
            }
        }
        let mut changed = false;
        for (id, moved, home) in proposed {
            // API 接收左上角，内部只保留相对原位的位移，变宽时仍沿原停靠方向生长。
            let next = moved.map(|p| Point::new(p.x - home.x, p.y - home.y));
            let slot = if id == 0 {
                &mut self.positioning.temporary
            } else {
                &mut self
                    .parks
                    .get_mut(&GroupId(id))
                    .expect("已核对活跃分组")
                    .temporary
            };
            changed |= *slot != next;
            *slot = next;
        }
        if changed {
            self.sync(None);
        }
    }
}
