use super::*;
use crate::TOP_MARGIN;

const GAP: f32 = 6.;
const RETURN_DELAY: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Destination {
    Right(f32),
    Down(f32),
}

/// 只记临时落点，不改 DockPosition。横移固定左端，向下避让固定右端，
/// 因此短文本换成长文本时，靠近关闭按钮的一端不会来回移动。
#[derive(Default)]
pub(super) struct Avoidance {
    buttons: Vec<Rect>,
    destination: Option<Destination>,
    reveal_hold: bool,
    pub(super) return_at: Option<Duration>,
}

impl Avoidance {
    pub(super) fn observe(&mut self, mut buttons: Vec<Rect>) {
        buttons.retain(|b| {
            b.width > 0.
                && b.height > 0.
                && b.x.is_finite()
                && b.y.is_finite()
                && b.right().is_finite()
                && b.bottom().is_finite()
        });
        self.buttons = buttons;
    }

    pub(super) fn reset_position(&mut self) {
        self.destination = None;
        self.reveal_hold = false;
        self.return_at = None;
    }

    pub(super) fn hold_reveal(&mut self) {
        self.reveal_hold = true;
    }

    pub(super) fn clear_reveal(&mut self) {
        self.reveal_hold = false;
    }

    pub(super) fn place(&self, home: Rect, viewport: Viewport) -> Rect {
        let size = Size::new(home.width, home.height);
        match self.destination {
            None => home,
            Some(Destination::Right(x)) => {
                let mut rect = viewport.fit_rect(x, home.y, size);
                rect.y = home.y;
                rect
            }
            Some(Destination::Down(y)) => {
                let x = viewport.work.right() - TOP_MARGIN - home.width;
                let mut rect = viewport.fit_rect(x, y, size);
                rect.y = y.clamp(
                    home.y,
                    (viewport.work.bottom() - TOP_MARGIN - home.height).max(home.y),
                );
                rect
            }
        }
    }

    fn blocker(&self, r: Rect) -> Option<&Rect> {
        self.buttons.iter().find(|b| {
            r.x < b.right() + GAP
                && r.right() > b.x - GAP
                && r.y < b.bottom() + GAP
                && r.bottom() > b.y - GAP
        })
    }

    fn escape(&self, mut r: Rect, work: Rect) -> Option<Destination> {
        let right = work.right() - TOP_MARGIN - r.width;
        let bottom = work.bottom() - TOP_MARGIN - r.height;
        if right < work.x + TOP_MARGIN || bottom < r.y {
            return None;
        }
        // 每次跨过一个阻挡区间；跳过的区间内不存在可用落点，快照无需排序。
        while let Some(b) = self.blocker(r) {
            if b.right() + GAP > right {
                r.x = right;
                while let Some(b) = self.blocker(r) {
                    r.y = b.bottom() + GAP;
                    if r.y > bottom {
                        return None;
                    }
                }
                return Some(Destination::Down(r.y));
            }
            r.x = b.right() + GAP;
        }
        Some(Destination::Right(r.x))
    }
}

impl<M: TextMeasurer> Stage<M> {
    /// 在布局或交互状态改变后检查目标尺寸，不跟踪插值中的轮廓或指针位置。
    pub(super) fn review_avoidance(&mut self, due: bool) {
        if self.dock_position.edge() != DockEdge::Top || self.dock_bar {
            self.avoidance.reset_position();
            return;
        }
        if !self.can_hide_dock() {
            self.avoidance.clear_reveal();
        }
        let state = &self.avoidance;
        if state.destination.is_none() && state.buttons.is_empty() {
            return;
        }
        if self.preview.is_some()
            || !self.dock_can_switch()
            || self.editing()
            || self
                .hover
                .as_ref()
                .is_some_and(|h| h.blob.moves_with(Anchor::Dock))
        {
            self.avoidance.return_at = None;
            return;
        }
        let Some(target) = self.last_targets.first().filter(|t| t.id.dock()) else {
            self.avoidance.return_at = None;
            return;
        };
        let size = Size::new(target.rect.width, target.rect.height);
        let home = self.dock_position_rect(self.dock_position, self.viewport, size);
        if self
            .cursor
            .is_some_and(|p| !home.outset(TOP_MARGIN).contains(p.x, p.y))
        {
            self.avoidance.clear_reveal();
        }
        if self.avoidance.reveal_hold {
            self.avoidance.return_at = None;
            return;
        }
        let state = &self.avoidance;
        let next = if target.segments.is_empty() {
            None
        } else if state.blocker(home).is_some() {
            state.escape(home, self.viewport.work)
        } else if !due && state.destination.is_some() && state.blocker(target.rect).is_none() {
            self.avoidance
                .return_at
                .get_or_insert(self.now.saturating_add(RETURN_DELAY));
            return;
        } else {
            None
        };
        self.avoidance.return_at = None;
        if self.avoidance.destination != next {
            self.avoidance.destination = next;
            self.retry_displaced();
            self.sync_parking();
        }
    }
}
