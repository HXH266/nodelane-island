use super::*;
use crate::{
    geometry::{Contour, Polygon},
    scene::FocusRing,
    spring::Spring,
    theme::palette::{Role, SurfaceId, Usage},
    view::Button,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavigationKey {
    Tab,
    BackTab,
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Enter,
    Space,
    Escape,
    Preferences,
    ContextMenu,
}

pub(super) struct Navigation {
    pub(super) focus: Hit,
    pub(super) anchor_button: Option<Button>,
    opacity: Spring,
}

impl Navigation {
    pub(super) fn advance(&mut self, dt: f32, style: &Motion<'_>) {
        self.opacity.advance_scaled(
            dt,
            if style.reduced {
                style.springs.reduced_micro
            } else {
                style.springs.focus
            },
            style.normalized,
        );
    }

    pub(super) fn settled(&self) -> bool {
        self.opacity.is_settled()
    }
}

pub(super) fn cycle(current: Option<usize>, count: usize, reverse: bool) -> usize {
    if reverse {
        current.unwrap_or(0).checked_sub(1).unwrap_or(count - 1)
    } else {
        current.map_or(0, |i| (i + 1) % count)
    }
}

pub(super) fn contour_hit<'a>(
    contour: Contour,
    hit: impl Fn(Point) -> Option<bool>,
    polygon: impl FnOnce() -> Option<(&'a Polygon, Contour)>,
) -> bool {
    // 中心被上层拦截时直接拒绝；只有落在轮廓外（None）才补查同一热区。
    if let Some(reachable) = hit(contour.center) {
        return reachable;
    }
    let visible = |p| hit(p) == Some(true);
    inset_hit(contour, visible)
        || polygon().is_some_and(|(shape, card)| polygon_hit(contour, shape, card, visible))
}

// 四边中点和圆角 45° 处也用于提醒本体的可见性检查。
fn inset_hit(contour: Contour, visible: impl Fn(Point) -> bool) -> bool {
    let rect = contour.rect();
    let inset = rect.capsule_radius().min(1.);
    let Point { x, y } = contour.center;
    let inner = rect.outset(-inset);
    let radius = (contour.blob.radius - inset).max(0.);
    let corners = inner.outset(-radius * (1. - std::f32::consts::FRAC_1_SQRT_2));
    visible(Point::new(inner.x, y))
        || visible(Point::new(inner.right(), y))
        || visible(Point::new(x, inner.y))
        || visible(Point::new(x, inner.bottom()))
        || [corners.x, corners.right()]
            .into_iter()
            .any(|x| visible(Point::new(x, corners.y)) || visible(Point::new(x, corners.bottom())))
}

// 中心在多边形外时，只要有面积相交，就有一条边穿过热区内部，两个端点都可能在外面。
fn polygon_hit(
    control: Contour,
    shape: &Polygon,
    card: Contour,
    visible: impl Fn(Point) -> bool,
) -> bool {
    let vertex = |v: Point| {
        Point::new(
            card.center.x + (v.x - 0.5) * card.blob.width,
            card.center.y + (v.y - 0.5) * card.blob.height,
        )
    };
    let rect = control.rect();
    let radius = control.blob.radius;
    let bounds = card.rect();
    let step = 2.
        * rounding_error(bounds.x, bounds.right()).max(rounding_error(bounds.y, bounds.bottom()));
    // 每次真实命中都要重算整个多边形，限制复核次数，避免密集边界被遮挡时出现平方开销。
    // shortcut: 只复核前八条穿入热区的边，若需识别多层遮挡间的任意细缝，再细分可见线段。
    let mut remaining = 8;
    let points = shape.points();
    let mut prev = vertex(points[points.len() - 1]);
    for &v in points {
        let a = prev;
        let b = vertex(v);
        prev = b;
        if a.x.max(b.x) <= rect.x
            || a.x.min(b.x) >= rect.right()
            || a.y.max(b.y) <= rect.y
            || a.y.min(b.y) >= rect.bottom()
        {
            continue;
        }
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let len = dx.hypot(dy);
        if len == 0. {
            continue;
        }
        // 沿边法线取圆角矩形的支撑点（内框角点加半径，整框半径为零）。
        // 两侧支撑点的连线穿过每条相交的平行线。交点超出线段时，取较近端点即可。
        let (nx, ny) = (-dy / len, dx / len);
        let sx = nx.signum() * (rect.width * 0.5 - radius) + nx * radius;
        let sy = ny.signum() * (rect.height * 0.5 - radius) + ny * radius;
        let t = (((control.center.x - a.x) * sy - (control.center.y - a.y) * sx)
            / (dx * sy - dy * sx))
            .clamp(0., 1.);
        let p = Point::new(a.x + t * dx, a.y + t * dy);
        let depth = -control.sdf(p);
        if depth <= 0. {
            continue;
        }
        if visible(p) {
            return true;
        }
        // 边界换算可能向外舍入。避开端点后沿法线试两侧，步长受热区内余量限制。
        let d = step.min(depth * 0.25);
        let along = ((0.5 - t) * len).clamp(-d, d);
        let x = p.x + ny * along;
        let y = p.y - nx * along;
        if visible(Point::new(x + nx * d, y + ny * d))
            || visible(Point::new(x - nx * d, y - ny * d))
        {
            return true;
        }
        remaining -= 1;
        if remaining == 0 {
            break;
        }
    }
    false
}

impl<M: TextMeasurer> Stage<M> {
    pub fn navigating(&self) -> bool {
        self.navigation.is_some() || self.editor.is_some()
    }

    /// 菜单、正文编辑或键盘导航当前保护的常驻胶囊，供宿主判断其他岛是否仍需跟踪指针。
    pub fn focus_anchor(&self) -> Option<Anchor> {
        self.menu
            .as_ref()
            .map(|menu| &menu.target)
            .or_else(|| self.editor.as_ref().map(|(hit, _)| hit))
            .or_else(|| self.navigation.as_ref().map(|nav| &nav.focus))
            .map(|hit| hit.blob.anchor().parent())
    }

    /// 临时岛已接管键盘时，撤销桌面上尚未兑现的编辑授权，保留已展开的正文。
    pub fn cancel_autofocus(&mut self) {
        self.pending_editor = None;
    }

    pub fn focus_ring(&self) -> Option<FocusRing> {
        let nav = self.navigation.as_ref()?;
        if self.page_drag_blob() == Some(nav.focus.blob) {
            return None;
        }
        let (target, outline_of, surface, bounds) = self.focus_contour(&nav.focus, true)?;
        let theme = self.theme.as_deref();
        let style = crate::theme::controls::Controls::get(theme).focus;
        let monitor = self.monitor_at(target.center).1.monitor;
        // 超出整屏的部分不可见。先按屏幕尺寸求等价描边，避免极大参数使轮廓坐标溢出。
        let span = monitor.width + monitor.height;
        let width = style.width.unwrap_or(2.).min(span);
        let offset = style.offset.unwrap_or(2.);
        if offset > span {
            return None;
        }
        let centerline = offset + width * 0.5;
        // 只有显式整框按钮外扩后仍为方角，普通主题的零半径和岛外框沿用原偏移。
        let radius = if bounds {
            0.
        } else {
            target.blob.radius + centerline
        };
        Some(FocusRing {
            monitor,
            taskbar_slot: self
                .body(&outline_of.unwrap_or(nav.focus.blob))?
                .taskbar_slot,
            contour: Contour::new(
                target.rect().outset(centerline),
                radius,
                target.blob.exponent,
            ),
            outline_of,
            color: match style.color {
                Some(color) => color.themed(theme.filter(|t| t.palette.is_none())),
                None => Color {
                    surface,
                    ..Color::semantic(Role::Focus)
                }
                .resolve(theme, Usage::Stroke),
            },
            width,
            opacity: nav.opacity.value.clamp(0., 1.),
        })
    }

    pub(super) fn focus_contour(
        &self,
        hit: &Hit,
        allow_pending: bool,
    ) -> Option<(Contour, Option<BlobId>, SurfaceId, bool)> {
        let body = self.body(&hit.blob)?;
        if let Some((node, path)) = hit.control() {
            // 重载宽限期可继续显示焦点，旧快照不能接收新动作。
            if !allow_pending
                && let Some(Owner::Activity(id)) = &hit.owner
                && !self.arbiter.activity_live(id)
            {
                return None;
            }
            // 从同一图元取得整框声明和底面，焦点环逐帧采样无需再查布局。
            let control = |paint: &Paint, rect, radius, surface| {
                let (rect, radius) = paint.control_bounds(rect, radius);
                let bounds = matches!(paint, Paint::Button(b) if b.bounds);
                (Contour::new(rect, radius, 2.), None, surface, bounds)
            };
            let mut visible = None;
            // 焦点环随外观缩放；激活和长按复核使用与指针一致的按压前热区。
            self.content.visit(body, self.reduced, !allow_pending, |cmd| {
                if cmd.node == node
                    && cmd.path == path
                    && Some(cmd.owner) == hit.owner.as_ref()
                    && cmd.paint.interactive()
                {
                    // 同一开关原地淡换时沿用旧轮廓，保持焦点环连续；旧墨迹不能接收键盘操作。
                    let fading = allow_pending
                        && self.reduced
                        && visible.is_none()
                        && matches!((hit.toggle, cmd.paint.toggle_request()), (Some(a), Some(b)) if a != b);
                    if !cmd.interactive && !fading {
                        return;
                    }
                    visible = Some(control(cmd.paint, cmd.rect, cmd.radius, cmd.accent.surface));
                }
            });
            if let Some((contour, ..)) = visible {
                // 激活、调值和长按到期均复核本帧的最上层命中，不能穿过刚换入的遮挡。
                if !allow_pending
                    && !contour_hit(
                        contour,
                        |p| self.hit_test(p).map(|front| front == *hit),
                        || {
                            let b = self.frame.blobs.iter().find(|b| b.id == hit.blob)?;
                            Some((b.shape.as_ref()?, b.contour))
                        },
                    )
                {
                    return None;
                }
                return visible;
            }
            // 目标布局只能预定位焦点环；开关可能正在换 Key，须等待当前墨迹可交互。
            if !allow_pending || hit.toggle.is_some() {
                return None;
            }
            let slot = self
                .last_targets
                .iter()
                .find(|t| t.id == hit.blob)?
                .segments
                .first()?;
            let button = slot.layout.primitives.iter().find(|p| {
                &p.id == node && p.paint.interactive() && self.content.current_page(&slot.owner, p)
            })?;
            if button.page.is_some() {
                // 页内容还没到位时不能把焦点环画在上一页的操作上。
                return None;
            }
            let (center, sx, sy) = body.transform(self.reduced);
            let rect = Rect::new(
                center.x + (slot.rect.x + button.rect.x) * sx,
                center.y + (slot.rect.y + button.rect.y) * sy,
                button.rect.width * sx,
                button.rect.height * sy,
            );
            return Some(control(
                &button.paint,
                rect,
                button.radius * sy,
                button.accent.surface,
            ));
        }
        if let BlobId::Anchor(anchor) = hit.blob {
            let segment = self
                .segments(&hit.blob)
                .find(|s| Some(s.owner) == hit.owner.as_ref());
            if (body.presence == Presence::Absorbed
                || segment.is_some_and(|s| s.rect.width.min(s.rect.height) <= 0.))
                && let Some(expanded) = self.body(&BlobId::Expanded(anchor))
                && expanded.owner == hit.owner
            {
                return Some((
                    expanded.contour(self.reduced),
                    Some(expanded.id),
                    SurfaceId::Root,
                    false,
                ));
            }
            if body.segments.len() > 1
                && let Some(segment) = segment
            {
                let rect =
                    crate::motion::scaled(segment.rect, segment.rect.midpoint(), segment.scale);
                return Some((
                    Contour::new(rect, rect.capsule_radius(), 2.),
                    None,
                    SurfaceId::Root,
                    false,
                ));
            }
        }
        Some((
            body.contour(self.reduced),
            Some(body.id),
            SurfaceId::Root,
            false,
        ))
    }

    fn keyboard_ready(&self, hit: &Hit) -> bool {
        if hit.control().is_some() {
            // 翻页内容还没到位时，只有目标布局，没有可交互的墨迹。
            return self.focus_contour(hit, false).is_some();
        }
        if !matches!(hit.owner, Some(Owner::Alert(_))) {
            return true;
        }
        let Some((contour, ..)) = self.focus_contour(hit, false) else {
            return false;
        };
        if contour.rect().capsule_radius() <= 0. || !self.alert_ready(hit) {
            return false;
        }
        let visible = |p| {
            // 本条的可用子控件也能证明提醒可见，实际激活仍交给原本体焦点。
            self.hit_test(p).is_some_and(|front| {
                !front.blocked && front.blob == hit.blob && front.owner == hit.owner
            })
        };
        visible(contour.center) || inset_hit(contour, visible)
    }

    /// 只在输入或重排时按布局顺序生成。展开体和更多只接管各自锚点的导航。
    fn navigation_targets(&self) -> Vec<Hit> {
        let mut targets = Vec::new();
        let mut idle = None;
        let visible = |t: &&Target| {
            (!self.arbiter.hidden() || t.id.fullscreen_visible(self.arbiter.decision()))
                && self.body(&t.id).is_some_and(|b| b.hidden.target != 0.)
        };
        for t in self.last_targets.iter().filter(visible) {
            let BlobId::Expanded(anchor) = t.id else {
                continue;
            };
            let start = targets.len();
            let slot = &t.segments[0];
            let hit = Hit {
                blob: t.id,
                owner: Some(slot.owner.clone()),
                button: None,
                toggle: None,
                slider: None,
                blocked: false,
            };
            let items = &slot.layout.primitives;
            let blob = self.frame.blobs.iter().find(|b| b.id == t.id);
            let placed = self
                .body(&t.id)
                .filter(|b| b.geom.settled() && blob.is_some())
                .map(|b| b.transform(self.reduced));
            // 布局坐标以展开体左上角为原点，预定位和求交都按目标尺寸还原多边形。
            let polygon = || {
                let card = Rect::new(0., 0., t.rect.width, t.rect.height);
                Some((blob?.shape.as_ref()?, Contour::new(card, t.radius, 2.)))
            };
            let layout_hit = |index: usize, point: Point| {
                if let Some((center, sx, sy)) = placed {
                    let at = Point::new(
                        center.x + (slot.rect.x + point.x) * sx,
                        center.y + (slot.rect.y + point.y) * sy,
                    );
                    if self.frame.hit(at)?.id != t.id {
                        return Some(false);
                    }
                } else if let Some((shape, card)) = polygon()
                    && shape.sdf(card, point) > 0.
                {
                    return None;
                }
                // 后绘制的禁用和加载按钮也拦截输入，每个候选点都要复核。
                let blocked = items[index + 1..].iter().any(|front| {
                    (front.paint.interactive() || front.paint.blocks_input())
                        && front.opacity > 0.
                        && self.content.current_page(&slot.owner, front)
                        && front
                            .paint
                            .control_contains(front.rect, front.radius, point)
                });
                Some(!blocked)
            };
            targets.extend(
                items
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| {
                        p.paint.interactive()
                            && self.content.current_page(&slot.owner, p)
                            && p.opacity > 0.
                            && p.rect.width > 0.
                            && p.rect.height > 0.
                    })
                    .filter(|(i, p)| {
                        let (rect, radius) = p.paint.control_bounds(p.rect, p.radius);
                        contour_hit(
                            Contour::new(rect, radius, 2.),
                            |at| layout_hit(*i, at),
                            polygon,
                        )
                    })
                    .map(|(_, p)| Hit {
                        button: (!matches!(p.paint, Paint::Slider(_)))
                            .then(|| (p.id.clone(), p.path.clone())),
                        toggle: p.paint.toggle_request(),
                        slider: matches!(p.paint, Paint::Slider(_))
                            .then(|| (p.id.clone(), p.path.clone())),
                        ..hit.clone()
                    }),
            );
            // 只读翻页区和有主操作的提醒本体也能承接焦点。
            if slot.layout.pager.is_some() && !targets[start..].iter().any(|h| self.page_focus(h))
                || hit.alert_action(&self.arbiter).is_some()
                || targets.len() == start
                    && (matches!(slot.owner, Owner::Alert(_))
                        || !self.arbiter.allows_anchor_click(anchor))
            {
                targets.push(hit);
            }
        }
        let expanded = targets.len();
        for target in self.last_targets.iter().filter(visible) {
            let BlobId::Anchor(anchor) = target.id else {
                continue;
            };
            if !self.arbiter.allows_anchor_click(anchor)
                || self.more_open_at(anchor) && !target.id.more()
            {
                continue;
            }
            let hit = Hit {
                blob: target.id,
                owner: None,
                button: None,
                toggle: None,
                slider: None,
                blocked: false,
            };
            if target.segments.is_empty() && !target.anchor {
                // 黑条按原布局顺序占一位；没有常驻或可唤出单元的 Dock 仍按 Idle 排最后。
                if self.auto_hide(anchor).is_bar()
                    && (!self.arbiter.decision().members(anchor).is_empty()
                        || target.id.dock() && self.arbiter.can_summon_on_demand())
                {
                    targets.push(hit);
                } else {
                    idle.get_or_insert(hit);
                }
                continue;
            }
            // 控件接管本岛的导航时仍能打开更多；无操作的 banner 不遮掉普通单元。
            let controls = targets[..expanded].iter().any(|h| {
                *h.blob.anchor() == anchor
                    && (h.control().is_some()
                        || h.alert_action(&self.arbiter).is_some()
                        || self.page_focus(h))
            });
            targets.extend(
                target
                    .segments
                    .iter()
                    .filter(|s| !controls || matches!(s.owner, Owner::Overflow(_)))
                    .map(|s| Hit {
                        owner: Some(s.owner.clone()),
                        ..hit.clone()
                    }),
            );
        }
        targets.extend(idle);
        targets
    }

    fn initial_focus(&mut self, targets: &[Hit]) -> Option<Hit> {
        let previous = self.focus_anchor();
        let hovered = self.hover.as_ref().map(|h| h.blob.anchor().parent());
        targets
            .iter()
            .min_by_key(|h| {
                let anchor = h.blob.anchor().parent();
                let owner = self.arbiter.decision().expanded(anchor);
                let expanded = h.blob.more() || owner.is_some() && h.owner.as_ref() == owner;
                // 同岛换主优先留在原锚点。新会话优先当前阅读的展开体，避免其他岛的提醒抢焦点。
                (
                    previous != Some(anchor),
                    !expanded,
                    expanded && hovered != Some(anchor),
                    matches!(owner, Some(Owner::Alert(_))),
                )
            })
            .and_then(|hit| self.resolve_navigation_target(hit, false))
    }

    fn navigation_blocked(&self) -> bool {
        self.navigating() || self.concealed() || self.capturing() || self.pressed.is_some()
    }

    /// Whether the window host can start a new navigation session in the current scene.
    pub fn can_navigate(&self) -> bool {
        !self.navigation_blocked() && !self.navigation_targets().is_empty()
    }

    pub(super) fn begin_navigation(&mut self) {
        if self.navigation_blocked() {
            return;
        }
        if let Some(focus) = self.initial_focus(&self.navigation_targets()) {
            self.focus_navigation(focus);
        }
    }

    // 选中占位后才唤出该组。按新布局的首尾移焦，不能沿用收起前的单元或下标。
    fn resolve_navigation_target(&mut self, hit: &Hit, reverse: bool) -> Option<Hit> {
        let anchor = hit.blob.anchor().parent();
        if !self.auto_hide(anchor).is_bar() {
            return Some(hit.clone());
        }
        self.wake_anchor(anchor);
        if anchor == Anchor::Dock && self.arbiter.can_summon_on_demand() {
            self.arbiter.click_idle(self.now);
        }
        self.sync(None);
        let mut group = self
            .navigation_targets()
            .into_iter()
            .filter(|h| h.blob.moves_with(anchor));
        if reverse {
            group.next_back()
        } else {
            group.next()
        }
    }

    // 只在选取或重新解析焦点时构建读屏名称，避免逐帧格式化和朗读活动正文。
    fn focus_navigation(&mut self, focus: Hit) {
        let anchor = focus.blob.anchor().parent();
        let name: Option<Arc<str>> = match (focus.blob, focus.owner.as_ref()) {
            // 键盘展开会在正文淡入前确定焦点。读屏名称取目标图元，激活仍须复核实时命中。
            (BlobId::Expanded(_), Some(owner @ Owner::Activity(_)))
                if let Some((node, path)) = &focus.button
                    && let Some(t) = self.content.scroll(owner)
                    && t.item.id == *node
                    && t.item.path == *path
                    && let Some(options) = t.item.paint.editor() =>
            {
                Some(
                    if options.readonly {
                        "只读正文"
                    } else {
                        "编辑正文"
                    }
                    .into(),
                )
            }
            (_, Some(Owner::Alert(id))) if focus.alert_action(&self.arbiter).is_some() => {
                Some(format!("打开{}提醒", self.arbiter.plugin_name(&id.plugin)).into())
            }
            (BlobId::Anchor(_), Some(Owner::Overflow(_))) => Some("更多活动".into()),
            (BlobId::Anchor(Anchor::More(_, row)), Some(owner))
                if let Some(more) = self.selectors.get(&anchor) =>
            {
                self.arbiter.channel(owner).map(|(id, _)| {
                    let index = more.top + usize::from(row) + 1;
                    let name = self.arbiter.plugin_name(&id.plugin);
                    let channel = self.arbiter.channel_label(&id);
                    if channel == name || channel.as_ref() == DEFAULT_ACTIVITY_CHANNEL {
                        format!("第 {index} 项，{name}").into()
                    } else {
                        format!("第 {index} 项，{name}，{channel}").into()
                    }
                })
            }
            _ => None,
        };
        let previous = self.navigation.take();
        self.dirty |= previous.as_ref().is_none_or(|nav| nav.focus != focus);
        self.navigation = Some(Navigation {
            focus,
            anchor_button: name.map(|accessible_name| Button {
                accessible_name: Some(accessible_name),
                ..Default::default()
            }),
            opacity: previous.map_or_else(|| Spring::with_velocity(0., 1., 0.), |nav| nav.opacity),
        });
        self.hold_reading();
    }

    fn page_focus(&self, hit: &Hit) -> bool {
        self.content.pager(hit.blob).is_some_and(|pager| {
            hit.owner.as_ref() == Some(&pager.owner)
                && hit
                    .control()
                    .is_none_or(|(_, path)| path.slot == pager.layout.path.slot)
        })
    }

    pub(super) fn reconcile_interaction(&mut self) {
        self.reconcile_menu();
        // 等待挂载期间目标也可能换文档，即使尚无可见内容变化也要撤销旧授权。
        if let Some(hit) = &self.pending_editor
            && self.autofocus(hit.blob.anchor().parent()) != self.pending_editor
        {
            self.pending_editor = None;
        }
        // 编辑焦点不能像导航焦点一样回退到相邻目标。
        if self.editor.is_some() && self.editor_view().is_none() {
            self.exit_interaction();
        }
        // 同一对象上报读数不能压过正在拖动的手指；也在这里撤销失效的捕获。
        if self.slider.is_some()
            && let Some(p) = self.cursor
        {
            self.scrub_slider(p);
        }
        if let Some(nav) = &self.navigation {
            let targets = self.navigation_targets();
            // Re-resolve a stable Button's latest callback path, including after
            // its siblings reorder or its Detached Blob returns to the Dock.
            let next = targets
                .iter()
                .find(|h| h.same_target(&nav.focus))
                // 分页器换成普通内容时也优先留在原 Slot，不能跳到固定的快捷动作。
                .or_else(|| {
                    targets.iter().find(|h| {
                        h.owner == nav.focus.owner
                            && (self.page_focus(&nav.focus) && self.page_focus(h)
                                || matches!((nav.focus.control(), h.control()),
                                    (Some((_, a)), Some((_, b))) if a.slot == b.slot))
                    })
                })
                .or_else(|| {
                    targets
                        .iter()
                        .find(|h| h.owner.is_some() && h.owner == nav.focus.owner)
                })
                .cloned()
                .or_else(|| self.initial_focus(&targets));
            if let Some(next) = next {
                self.focus_navigation(next);
            } else {
                self.exit_interaction();
            }
        }
        self.reconcile_button();
        if self.navigation.is_none() && (self.menu_open() || self.editing()) {
            self.hold_reading();
        }
    }

    pub(super) fn resume_pointer(&mut self) {
        if self.cursor.is_some() {
            self.track_pointer();
        } else {
            self.leave();
        }
        self.update_density(false);
    }

    pub(super) fn exit_interaction(&mut self) {
        self.pending_editor = None;
        let menu = self.menu.take();
        let navigation = self.navigation.take();
        let editor = self.editor.take();
        if let Some((hit, _)) = &editor {
            self.invalidate_scroll(hit.blob);
        }
        if editor.is_some() || menu.is_some() || navigation.is_some() {
            self.dirty = true;
            self.resume_pointer();
        }
    }

    /// 切换前台时结束所有「更多」，普通 Esc 仍由当前交互所在组处理。
    pub fn dismiss_more(&mut self) {
        if !self.arbiter.close_user_expansions(true, self.now) {
            return;
        }
        self.stationary_click
            .take_if(|(blob, _)| self.selectors.contains_key(&blob.anchor().parent()));
        self.sync(None);
    }

    fn focus_more(&mut self, key: NavigationKey) -> bool {
        use NavigationKey::*;
        let Some(nav) = self.navigation.as_ref().filter(|n| n.focus.blob.more()) else {
            return false;
        };
        let anchor = nav.focus.blob.anchor().parent();
        // 只有一岛时 Tab 在全部候选间循环。多岛先逐行滚动，到列表两端才转入桌面环。
        let step = match key {
            Tab | BackTab if self.last_targets.iter().any(|t| !t.id.moves_with(anchor)) => {
                if key == Tab { Right } else { Left }
            }
            _ => key,
        };
        let previous = (step != key).then(|| nav.focus.clone());
        let Some(row) = self.navigate_more(step) else {
            return false;
        };
        // 行号只在所属列表内有效，滚动后同一行的 Activity 也可能已变。
        if self.navigating()
            && let Some(next) = self
                .navigation_targets()
                .into_iter()
                .find(|h| h.blob == BlobId::Anchor(anchor.row(row as u8)))
        {
            if previous.as_ref() == Some(&next) {
                return false;
            }
            self.focus_navigation(next);
        }
        true
    }

    pub(super) fn navigation_key(&mut self, key: NavigationKey, at: Duration) {
        if let Some((hit, _)) = &self.editor
            && key == NavigationKey::Escape
        {
            let anchor = hit.blob.anchor().parent();
            self.exit_interaction();
            self.close_at(anchor);
            return;
        }
        // 按下到松手或失去捕获期间，菜单不能截走手势的结束事件；Esc 仍可退出导航。
        if key != NavigationKey::Escape && (self.pressed.is_some() || self.capturing()) {
            return;
        }
        let Some(anchor) = self.focus_anchor() else {
            return;
        };
        if self.focus_more(key) {
            return;
        }
        let Some(nav) = &self.navigation else { return };
        if nav.focus.blob.more()
            && matches!(
                key,
                NavigationKey::Enter | NavigationKey::Space | NavigationKey::ContextMenu
            )
            && !self.more_ready(nav.focus.blob)
        {
            return;
        }
        let reading = nav.focus.owner.as_ref() == self.arbiter.decision().expanded(anchor)
            && nav.focus.owner.is_some();
        let key = if !reading && matches!(nav.focus.blob, BlobId::Anchor(a) if self.vertical(a)) {
            match key {
                NavigationKey::Up => NavigationKey::Left,
                NavigationKey::Down => NavigationKey::Right,
                other => other,
            }
        } else {
            key
        };
        match key {
            NavigationKey::Escape => {
                self.exit_interaction();
                self.close_at(anchor);
            }
            NavigationKey::Preferences => {
                // Ctrl+, 和应用键定位当前渠道；菜单首项则直达插件设置。
                let target = self
                    .menu
                    .as_ref()
                    .map_or(&nav.focus, |menu| &menu.target)
                    .owner
                    .as_ref()
                    .and_then(|o| self.arbiter.channel(o))
                    .map_or(PreferencesTarget::Home, |(id, _)| {
                        PreferencesTarget::Channel(id)
                    });
                self.host_action(MenuAction::Preferences(target), anchor);
            }
            NavigationKey::ContextMenu => {
                if let Some((contour, ..)) = self.focus_contour(&nav.focus, false) {
                    self.open_menu(
                        nav.focus.clone(),
                        Point::new(contour.center.x, contour.rect().bottom()),
                        true,
                    );
                }
            }
            NavigationKey::Enter | NavigationKey::Space => {
                if !self.keyboard_ready(&nav.focus) {
                    return;
                }
                let hit = nav.focus.clone();
                if self.begin_button_press(&hit, Some(key), at) {
                    self.feedback();
                } else {
                    self.activate_hit(hit, None, true);
                }
            }
            NavigationKey::Left
            | NavigationKey::Right
            | NavigationKey::Up
            | NavigationKey::Down
                if nav.focus.slider.is_some() =>
            {
                let step = if matches!(key, NavigationKey::Left | NavigationKey::Down) {
                    -0.01
                } else {
                    0.01
                };
                if self.keyboard_ready(&nav.focus) {
                    self.step_slider(nav.focus.clone(), step);
                }
            }
            NavigationKey::Tab
            | NavigationKey::BackTab
            | NavigationKey::Left
            | NavigationKey::Right => {
                let targets = self.navigation_targets();
                if !targets.is_empty() {
                    let index = targets.iter().position(|h| h == &nav.focus);
                    let reverse = matches!(key, NavigationKey::BackTab | NavigationKey::Left);
                    let next = &targets[cycle(index, targets.len(), reverse)];
                    if let Some(focus) = self.resolve_navigation_target(next, reverse) {
                        self.focus_navigation(focus);
                    }
                }
            }
            NavigationKey::Up
            | NavigationKey::Down
            | NavigationKey::PageUp
            | NavigationKey::PageDown => {
                if !reading {
                    return;
                }
                // 没有控件的正文由其单元承接焦点，滚动仍交给对应展开体。
                let blob = BlobId::Expanded(anchor);
                let down = matches!(key, NavigationKey::Down | NavigationKey::PageDown);
                if self.has_pages(blob) {
                    self.turn_page(blob, down);
                } else {
                    self.scroll_by(
                        blob,
                        if down { 1. } else { -1. },
                        matches!(key, NavigationKey::PageUp | NavigationKey::PageDown),
                    );
                }
            }
        }
    }
}
