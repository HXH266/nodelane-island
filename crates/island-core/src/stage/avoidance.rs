use super::*;
use crate::TOP_MARGIN;

const GAP: f32 = 6.;
const RETURN_DELAY: Duration = Duration::from_secs(1);

/// 只记临时落点，不改 DockPosition。横移固定左端，向下避让固定右端，
/// 因此短文本换成长文本时，靠近关闭按钮的一端不会来回移动。
#[derive(Default)]
pub(super) struct Avoidance {
    buttons: Vec<Rect>,
    destination: Option<Point>,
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
        self.return_at = None;
    }

    pub(super) fn place(&self, home: Rect, viewport: Viewport) -> Rect {
        let Some(p) = self.destination else {
            return home;
        };
        let x = if p.y > home.y {
            viewport.work.right() - TOP_MARGIN - home.width
        } else {
            p.x
        };
        let mut rect = viewport.fit_rect(x, p.y, Size::new(home.width, home.height));
        if p.y <= home.y {
            rect.y = home.y;
        }
        rect
    }

    fn blocker(&self, r: Rect) -> Option<&Rect> {
        self.buttons.iter().find(|b| {
            r.x < b.right() + GAP
                && r.right() > b.x - GAP
                && r.y < b.bottom() + GAP
                && r.bottom() > b.y - GAP
        })
    }

    fn escape(&self, mut r: Rect, work: Rect) -> Option<Point> {
        let right = work.right() - TOP_MARGIN - r.width;
        let bottom = work.bottom() - TOP_MARGIN - r.height;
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
                break;
            }
            r.x = b.right() + GAP;
        }
        Some(Point::new(r.x, r.y))
    }
}

impl<M: TextMeasurer> Stage<M> {
    /// 在布局或交互状态改变后检查目标尺寸，不跟踪插值中的轮廓或指针位置。
    pub(super) fn review_avoidance(&mut self, due: bool) {
        let state = &self.avoidance;
        if state.destination.is_none() && state.buttons.is_empty() {
            return;
        }
        if self.dock_position.edge() != DockEdge::Top
            || self.dock_bar
            || self.preview.is_some()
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
