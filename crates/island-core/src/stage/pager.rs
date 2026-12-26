use super::*;
use crate::{
    layout::Slot,
    spring::Spring,
    view::{Key, ViewKind},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageChange {
    pub id: ActivityId,
    pub node: NodeId,
    pub path: ViewPath,
    /// 宿主从 0 计数，交给 Lua 时换算为从 1 开始的页码。
    pub index: u8,
    pub key: Option<Key>,
}

// 首显选项和回调不参与布局比较，单独修改它们无需重绘或重置页坐标。
fn pager_view<'a>(
    arbiter: &'a Arbiter,
    pin: Option<&'a transient::Pin>,
    id: &ActivityId,
    slot: Slot,
) -> Option<&'a ViewKind> {
    if slot == Slot::Root {
        return Some(&pin?.root.as_ref()?.view.kind);
    }
    let views = &arbiter.activity(id)?.views.expanded;
    let root = match slot {
        Slot::Leading => &views.leading,
        Slot::Center => &views.center,
        Slot::Trailing => &views.trailing,
        Slot::Bottom => &views.bottom,
        _ => return None,
    };
    Some(&root.as_ref()?.kind)
}

impl<M: TextMeasurer> Stage<M> {
    pub(super) fn opening_page(
        &self,
        targets: &[Target],
        open_at: Option<(BlobId, Point)>,
    ) -> HashMap<BlobId, u8> {
        targets
            .iter()
            .filter(|t| matches!(t.id, BlobId::Expanded(_)))
            .filter_map(|t| Some((t.id, self.initial_page(t, open_at)?)))
            .collect()
    }

    fn initial_page(&self, expanded: &Target, open_at: Option<(BlobId, Point)>) -> Option<u8> {
        let segment = expanded.segments.first()?;
        let pager = segment.layout.pager.as_ref()?;
        if pager.grid.is_some() {
            // 重新分组前按控件身份在目标布局找页，嵌套控件同样沿用原始路径和代次。
            let focus = &self.navigation.as_ref()?.focus;
            let (node, path) = focus.control()?;
            if focus.blob != expanded.id
                || focus.owner.as_ref() != Some(&segment.owner)
                || path.slot != pager.path.slot
            {
                return None;
            }
            return segment
                .layout
                .primitives
                .iter()
                .find(|p| &p.id == node && p.path.same_scope(path))
                .and_then(|p| p.page);
        }
        let Owner::Activity(id) = &segment.owner else {
            return None;
        };
        let ViewKind::Pager {
            initial_page,
            open_from,
            ..
        } = pager_view(&self.arbiter, self.pin.as_ref(), id, pager.path.slot)?
        else {
            return None;
        };
        // 键盘展开、未命中或目标页已移除时，都从插件指定的页开始。
        if let Some((blob, point)) = open_at
            && blob.anchor().parent() == *expanded.id.anchor()
            && let Some(key) = self.compact_page(&segment.owner, open_from, blob, point)
            && let Some(index) = pager
                .items
                .iter()
                .position(|id| matches!(id, NodeId::Stable(layout::Identity::Key(k)) if k == key))
        {
            return Some(index as u8);
        }
        Some((*initial_page).min(pager.items.len() as u8 - 1))
    }

    fn compact_page<'a>(
        &self,
        owner: &Owner,
        open_from: &'a BTreeMap<Key, Key>,
        blob: BlobId,
        point: Point,
    ) -> Option<&'a Key> {
        if open_from.is_empty() {
            return None;
        }
        // 更多行、侧边读数和锚点都能承载 Compact，以实际命中的那条为准。
        let body = self.body(&blob)?;
        let mut page = None;
        // 只让已映射的显式图元按绘制顺序覆盖命中，环中心的普通文字不挡住环。
        self.content.visit(body, self.reduced, true, |cmd| {
            if cmd.interactive
                && cmd.owner == owner
                && cmd.path.slot.presentation() == Presentation::Compact
                && let NodeId::Stable(layout::Identity::Key(key)) = cmd.node
                && let Some(target) = open_from.get(key)
            {
                // 文字按新排版宽度绕实时中心绘制，直切加位时外框弹簧还停在旧宽度。
                let rect = if matches!(cmd.paint, Paint::Text(_)) {
                    Rect::around(
                        cmd.rect.midpoint(),
                        Size::new(
                            cmd.layout_size.width * cmd.scale,
                            cmd.layout_size.height * cmd.scale,
                        ),
                    )
                } else {
                    cmd.rect
                };
                if cmd.paint.control_contains(rect, cmd.radius, point) {
                    page = Some(target);
                }
            }
        });
        page
    }

    pub(super) fn has_pages(&self, blob: BlobId) -> bool {
        self.content.pager(blob).is_some_and(|p| p.last() > 0)
    }

    pub(super) fn page_drag_blob(&self) -> Option<BlobId> {
        self.scroll_drag.map(|(blob, ..)| blob).or_else(|| {
            self.content
                .pagers
                .iter()
                .find(|p| p.drag_origin.is_some())
                .map(|p| p.blob)
        })
    }

    pub(super) fn turning_page(&self) -> bool {
        self.page_drag_blob().is_some()
    }

    pub(super) fn reset_page_input(&mut self) {
        while let Some(blob) = self.content.changed_pages.pop() {
            self.reset_page_input_at(blob);
        }
    }

    fn reset_page_input_at(&mut self, blob: BlobId) {
        // 起拖前的按压和半格滚轮也属于旧页面，不能留给重排后的内容。
        if self
            .button_press
            .as_ref()
            .is_some_and(|p| p.hit.blob == blob)
        {
            self.cancel_button();
        }
        self.pressed.take_if(|p| p.hit.blob == blob);
        if self.hover.as_ref().is_some_and(|h| h.blob == blob) {
            self.wheel_delta = 0;
        }
    }

    fn select_page(&mut self, blob: BlobId, index: u8, committed: bool) {
        let page = self.content.pager_mut(blob).expect("翻页时分页器存在");
        // 同页松手也要吸附回原位；只在用户改变目标页时通知，不跟随动画或快照刷新。
        page.position.target = f32::from(index);
        let previous = std::mem::replace(&mut page.index, index);
        if !committed || previous == index {
            return;
        }
        let layout = &page.layout;
        if layout.grid.is_none()
            && let Owner::Activity(id) = &page.owner
            && let Some(ViewKind::Pager { notify: true, .. }) =
                pager_view(&self.arbiter, self.pin.as_ref(), id, layout.path.slot)
        {
            let key = match &layout.items[usize::from(index)] {
                NodeId::Stable(layout::Identity::Key(key)) => Some(key.clone()),
                _ => None,
            };
            self.events.push(StageEvent::PageChanged(PageChange {
                id: id.clone(),
                node: layout.node.clone(),
                path: layout.path.clone(),
                index,
                key,
            }));
        }
    }

    pub(super) fn turn_page(&mut self, blob: BlobId, forward: bool) {
        let Some(page) = self.content.pager_mut(blob) else {
            return;
        };
        if page.last() == 0 {
            return;
        }
        // 连续输入累进目标页，保留当前页坐标和速度，不排队播放。
        let next = if forward {
            (page.index + 1).min(page.last())
        } else {
            page.index.saturating_sub(1)
        };
        if next == page.index && !self.reduced && page.position.is_settled() {
            let speed = if forward { 3. } else { -3. };
            page.position = Spring::with_velocity(page.position.value, page.position.target, speed);
        }
        self.select_page(blob, next, true);
        if self
            .button_press
            .as_ref()
            .is_some_and(|p| p.hit.blob == blob)
        {
            self.cancel_button();
        }
        self.reconcile_interaction();
    }

    pub(super) fn begin_page_drag(&mut self, origin: Point, point: Point) {
        // 捕获归按下时的展开体；即使拖进另一展开体也不改变目标。
        let Some(blob) = self.pressed.as_ref().map(|p| p.hit.blob) else {
            return;
        };
        if let Some(page) = self.content.pager_mut(blob).filter(|p| p.last() > 0) {
            // 打断未结束的滚轮或吸附动效时，从手指碰到的实时位置接续。
            page.drag_origin = Some((origin.y, page.position.value));
        } else {
            let Some((offset, limit)) = self.scroll_at(origin) else {
                return;
            };
            if limit == 0. || self.frame.hit(origin).is_none_or(|b| b.id != blob) {
                return;
            }
            self.scroll_drag = Some((blob, origin.y, offset));
        }
        // 横向滑块已在按下时独占指针。纵向起拖接管普通按压，松手不能误点按钮。
        self.pressed = None;
        self.hover = None;
        self.hover_at = None;
        self.hold_reading();
        self.dirty |= self.navigating();
        self.drag_page(point);
    }

    fn drag_page(&mut self, point: Point) {
        self.cursor = Some(point);
        if let Some((blob, origin, start)) = self.scroll_drag {
            self.scroll_to(blob, start + origin - point.y);
            return;
        }
        if let Some(((y, start), page)) = self
            .content
            .pagers
            .iter_mut()
            .find_map(|p| Some((p.drag_origin?, p)))
        {
            let offset = ((y - point.y) / page.travel()).clamp(-1., 1.);
            let wanted = start + offset;
            let limit = wanted.clamp(0., f32::from(page.last()));
            // 首尾越拉越紧，超出部分渐近 0.18 页，松手回到原页。
            let excess = if self.reduced { 0. } else { wanted - limit };
            page.position.target = limit + 0.18 * excess / (0.5 + excess.abs());
        }
    }

    pub(super) fn finish_page_drag(&mut self, release: Option<Point>) {
        if let Some((blob, _, start)) = self.scroll_drag {
            if let Some(point) = release {
                self.drag_page(point);
            } else {
                self.scroll_to(blob, start);
            }
            self.scroll_drag = None;
            self.resume_pointer();
            self.feedback();
            return;
        }
        let Some(((origin, start), page)) = self
            .content
            .pagers
            .iter_mut()
            .find_map(|p| Some((p.drag_origin.take()?, p)))
        else {
            return;
        };
        // 接管连续翻页时，以手指抓住的页为基准，不能再从原本排在远处的目标加减。
        let mut index = start.round();
        if let Some(point) = release {
            self.cursor = Some(point);
            let dy = origin - point.y;
            if dy.abs() >= (page.travel() * 0.25).clamp(12., 32.) {
                index += dy.signum();
            }
        }
        // 取消仍吸附到起拖时最近的页，不提交新通知。
        let next = index.clamp(0., f32::from(page.last())) as u8;
        let blob = page.blob;
        self.select_page(blob, next, release.is_some());
        // 拖回原位时弹簧可能已静止，仍需重绘刚恢复的焦点环。
        self.dirty |= self.navigating();
        self.reconcile_interaction();
        self.resume_pointer();
        self.feedback();
    }

    pub(super) fn page_input(&mut self, input: &Input) -> bool {
        if let Input::Reload(plugin) = input {
            // 重载宽限期仍显示旧内容，立即放弃该插件的手势，别处的阅读可继续。
            let blobs: Vec<_> = self
                .content
                .pagers
                .iter()
                .map(|p| (p.blob, &p.owner))
                .chain(self.content.scrolls().map(|s| (s.blob, &s.owner)))
                .filter(|(_, owner)| matches!(owner, Owner::Activity(id) if &id.plugin == plugin))
                .map(|(blob, _)| blob)
                .collect();
            for blob in blobs {
                self.reset_page_input_at(blob);
                if self.page_drag_blob() == Some(blob) {
                    self.finish_page_drag(None);
                }
            }
            return false;
        }
        if !self.turning_page() {
            return false;
        }
        match input {
            Input::Move(point) => self.drag_page(*point),
            Input::Up(point) => self.finish_page_drag(Some(*point)),
            Input::Leave | Input::Down(..) | Input::Wheel { .. } => {}
            Input::CaptureLost | Input::Key(NavigationKey::Escape) => self.finish_page_drag(None),
            Input::CancelInteraction
            | Input::EndNavigation
            | Input::OutsideDown
            | Input::Hidden(true) => {
                self.finish_page_drag(None);
                return false;
            }
            _ => return false,
        }
        true
    }
}
