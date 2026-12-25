use super::*;
use crate::{content::Track, layout::ScrollRun, view::ScrollStyle};
use std::ops::Range;

/// 每个展开体只保留另一篇正文的阅读起点，不留存原文。
pub(super) struct Bookmark {
    owner: Owner,
    generation: u64,
    node: NodeId,
    target: Target,
}

pub(super) struct Pending {
    pub target: Target,
    width: f32,
    style: ScrollStyle,
    content: Arc<str>,
}

#[derive(Clone, Copy)]
pub(super) enum Target {
    Offset(f32),
    Anchor { byte: usize, fraction: f32 },
}

impl Target {
    fn offset(self, run: &ScrollRun) -> f32 {
        match self {
            Self::Offset(y) => y,
            Self::Anchor { byte, fraction } => {
                let row = run
                    .lines
                    .partition_point(|&start| start <= byte)
                    .saturating_sub(1);
                (row as f32 + fraction) * run.style.line_height()
            }
        }
    }
}

impl Track {
    fn run(&self) -> &ScrollRun {
        let Paint::ScrollText(run) = &self.item.paint else {
            unreachable!("滚动状态只借用正文图元")
        };
        run
    }

    fn bookmark(&self) -> Bookmark {
        Bookmark {
            owner: self.owner.clone(),
            generation: self.item.path.generation,
            node: self.item.id.clone(),
            target: self.anchor(),
        }
    }

    fn anchor(&self) -> Target {
        let run = self.run();
        let row = self.scroll_y / run.style.line_height();
        Target::Anchor {
            byte: run.lines.get(row as usize).copied().unwrap_or_default(),
            fraction: row.fract(),
        }
    }

    fn same_publication(&self, mark: &Bookmark) -> bool {
        self.owner == mark.owner && self.item.path.generation == mark.generation
    }

    // 同时覆盖当前位置、目标与反向打断的弹簧余量。
    fn range(&self, a: f32, b: f32) -> Range<usize> {
        let line = self.run().style.line_height();
        let first = (a.min(b) / line) as usize;
        let end = ((a.max(b) + self.item.rect.height) / line).ceil() as usize;
        // 极小字号可能让可见行数超过 usize，精排时再按实际行表取交集。
        first.saturating_sub(4)..end.saturating_add(4)
    }
}

impl<M: TextMeasurer> Stage<M> {
    // 排队恢复时正文轨道尚未生成，先从目标布局锁定文档及代次，实际获焦仍须通过实时命中。
    pub(super) fn autofocus(&mut self, anchor: Anchor) -> Option<Hit> {
        let anchor = anchor.parent();
        let owner = self.arbiter.decision().expanded(anchor)?.clone();
        let Owner::Activity(id) = &owner else {
            return None;
        };
        if !self.arbiter.activity_live(id) {
            return None;
        }
        let size = self.arbiter.activity(id)?.views.expanded.size;
        let layout = self.layout(&owner, Form::Expanded(size), None);
        let item = layout
            .primitives
            .iter()
            .find(|p| p.paint.editor().is_some_and(|e| e.autofocus))?;
        Some(Hit {
            blob: BlobId::Expanded(anchor),
            owner: Some(owner),
            button: Some((item.id.clone(), item.path.clone())),
            toggle: None,
            slider: None,
            blocked: false,
        })
    }

    pub fn editing(&self) -> bool {
        self.editor.is_some()
    }

    pub(super) fn begin_editing(&mut self, hit: Hit, point: Option<Point>) {
        self.invalidate_scroll(hit.blob);
        self.navigation = None;
        self.editor = Some((hit, point));
        self.hold_reading();
    }

    /// 使用实时墨迹而非目标布局；同 Key 刷新只调整位置，不重置平台持有的草稿。
    pub fn editor_view(&self) -> Option<(DrawCommand<'_>, Option<Point>)> {
        let (hit, point) = self.editor.as_ref()?;
        let Owner::Activity(id) = hit.owner.as_ref()? else {
            return None;
        };
        if !self.arbiter.activity_live(id) {
            return None;
        }
        Some((self.editor_target(hit)?, *point))
    }

    pub(super) fn editor_target(&self, hit: &Hit) -> Option<DrawCommand<'_>> {
        let (node, path) = hit.button.as_ref()?;
        if !matches!(path.slot, layout::Slot::Bottom | layout::Slot::Root) {
            return None;
        }
        // 显式唤出的临时岛首帧就要接字；编辑框随轮廓淡入，指针仍按实际热区命中。
        let reserved = self
            .editor
            .as_ref()
            .is_some_and(|(active, _)| active == hit)
            || self.is_transient() && self.pending_editor.as_ref() == Some(hit);
        let mut result = None;
        self.content
            .visit(self.body(&hit.blob)?, self.reduced, true, |cmd| {
                // 已获焦的同一文档不重复走淡入阈值。退场、隐藏或撤回后不再保留热区。
                if (cmd.interactive || reserved && cmd.blocks_input)
                    && cmd.node == node
                    // 自由根在同一文档前增删兄弟节点时，仍由稳定 Key 和文档代次续接。
                    && cmd.path.same_scope(path)
                    && Some(cmd.owner) == hit.owner.as_ref()
                    && cmd.paint.editor().is_some()
                {
                    result = Some(cmd);
                }
            });
        result
    }

    pub fn editor_event(&mut self, edit: TextEdit) {
        if self.arbiter.activity_live(&edit.id) {
            self.events.push(StageEvent::TextEditor(edit));
        }
    }

    pub(super) fn clear_pending_scroll(&mut self) {
        self.pending_scroll.clear();
    }

    pub(super) fn clear_scroll(&mut self) {
        self.scroll_drag = None;
        self.bookmark.clear();
        self.clear_pending_scroll();
    }

    pub(super) fn scroll_bookmarks(&self) -> HashMap<BlobId, Bookmark> {
        self.content
            .scrolls()
            .map(|s| (s.blob, s.bookmark()))
            .collect()
    }

    pub(super) fn sync_scroll(&mut self, mut previous: HashMap<BlobId, Bookmark>) {
        // 关闭或被抢占只清理该展开体；复用同一 Blob 的新主人还要逐项核对发布身份。
        let blobs: Vec<_> = self.content.scrolls().map(|s| s.blob).collect();
        self.scroll_drag.take_if(|(blob, ..)| !blobs.contains(blob));
        self.bookmark.retain(|blob, _| blobs.contains(blob));
        self.pending_scroll.retain(|blob, _| blobs.contains(blob));
        for blob in blobs {
            self.sync_document(blob, previous.remove(&blob));
        }
    }

    fn sync_document(&mut self, blob: BlobId, mut old: Option<Bookmark>) {
        let pending = self.pending_scroll.remove(&blob);
        let s = self.content.scroll_in(blob).expect("正文轨道来自当前布局");
        // 连续切换或重排时保留原文位置，不能把临时显示的首屏存成书签。
        if let Some(b) = &mut old
            && let Some(anchor @ Target::Anchor { .. }) = pending.as_ref().map(|p| p.target)
        {
            b.target = anchor;
        }
        let mark = match old {
            Some(mark) if s.same_publication(&mark) && mark.node == s.item.id => {
                // 标题刷新和尾部追加不能打断尚未完成的跳转或书签恢复。
                if let Some(pending) = pending.filter(|p| {
                    matches!(p.target, Target::Offset(_))
                        && p.width == s.item.rect.width
                        && p.style == s.run().style
                        && s.run().content.starts_with(&*p.content)
                }) {
                    self.pending_scroll.insert(blob, pending);
                }
                Some(mark)
            }
            previous => {
                self.scroll_drag.take_if(|(id, ..)| *id == blob);
                let mark = self
                    .bookmark
                    .remove(&blob)
                    .filter(|b| s.same_publication(b) && s.item.id == b.node);
                if let Some(previous) = previous.filter(|b| s.same_publication(b)) {
                    self.bookmark.insert(blob, previous);
                }
                // 视口可以复用，但精排新文档时不能拿上一篇的行号校正偏移。
                s.scroll_y = 0.;
                s.progress.snap(0.);
                mark
            }
        };
        self.position_scroll(blob, mark.map_or(Target::Offset(0.), |b| b.target), true);
    }

    pub(super) fn scroll_at(&self, point: Point) -> Option<(f32, f32)> {
        let body = self
            .frame
            .hit(point)
            .filter(|b| matches!(b.id, BlobId::Expanded(_)))
            .and_then(|b| self.body(&b.id))?;
        let mut hit = None;
        self.content.visit(body, self.reduced, true, |cmd| {
            if let Paint::ScrollText(run) = cmd.paint
                && cmd.interactive
                && cmd.rect.contains(point.x, point.y)
            {
                hit = Some((cmd.scroll_y, run.max_scroll(cmd.layout_size.height)));
            }
        });
        hit
    }

    pub(super) fn scroll_by(&mut self, blob: BlobId, lines: f32, page: bool) {
        let Some(s) = self.content.scroll_in(blob) else {
            return;
        };
        let line = s.run().style.line_height();
        let step = if page {
            (s.item.rect.height - line).max(line)
        } else {
            line
        };
        let base = match self.pending_scroll.get(&blob).map(|p| p.target) {
            Some(Target::Offset(y)) if (y - s.scroll_y) * lines > 0. => y,
            _ => s.scroll_y,
        };
        let y = base + lines * step;
        self.scroll_to(blob, y);
    }

    pub(super) fn scroll_to(&mut self, blob: BlobId, y: f32) {
        self.pending_scroll.remove(&blob);
        self.position_scroll(blob, Target::Offset(y), false);
    }

    pub(super) fn position_scroll(&mut self, blob: BlobId, mut target: Target, sync: bool) {
        let Some(s) = self.content.scroll_in(blob) else {
            return;
        };
        let drag = self.scroll_drag.as_mut().filter(|(id, ..)| *id == blob);
        let dragging = drag.is_some();
        let rect = s.item.rect;
        let run = s.run();
        let line = run.style.line_height();
        let mut y = target.offset(run).clamp(0., run.max_scroll(rect.height));
        let current = s.scroll_y + s.progress.value;
        let near = (current - y).abs() <= rect.height;
        let range = s.range(y, if near { current } else { y });
        let (lines, pending) = self.measurer.refine_scroll(run, range.clone());
        if let Some(lines) = lines {
            let anchor = s.anchor();
            if let Paint::ScrollText(run) = &mut s.item.paint {
                run.lines = lines;
            }
            // 当前图元已精排，避免后续无关重排将它退回旧的硬换行索引。
            self.cache
                .retain(|k, _| k.owner != s.owner || !matches!(k.form, Form::Expanded(_)));
            let change = anchor.offset(s.run()) - s.scroll_y;
            s.scroll_y += change;
            if let Target::Offset(v) = &mut target {
                *v += change;
                if let Some((_, _, start)) = drag {
                    *start += change;
                }
            }
            y = target
                .offset(s.run())
                .clamp(0., s.run().max_scroll(rect.height));
            // 无换行的巨段只能从上一条真实行首续排。远跳时让出消息泵，保留已读区域。
            if pending && y + rect.height > range.end as f32 * line {
                self.pending_scroll.insert(
                    blob,
                    Pending {
                        target,
                        width: rect.width,
                        style: s.run().style.clone(),
                        content: s.run().content.clone(),
                    },
                );
                if !sync {
                    return;
                }
                y = range.start as f32 * line;
            }
        }
        if !sync && s.scroll_y == y && (!dragging || s.progress.is_settled()) {
            return;
        }
        let offset = s.scroll_y + s.progress.value - y;
        let moved = s.scroll_y != y;
        s.scroll_y = y;
        if self.reduced || dragging || offset.abs() > rect.height || sync && moved {
            s.progress.snap(0.);
        } else {
            s.progress.value = offset;
        }
        self.measurer
            .prepare_scroll(s.run(), s.range(y, y + s.progress.value));
        if sync {
            return;
        }
        self.invalidate_scroll(blob);
    }

    // 滚动和借还编辑焦点都会改变正文层，沿用所属 Blob 的光栅缓存失效机制。
    pub(super) fn invalidate_scroll(&mut self, blob: BlobId) {
        if let Some(body) = self.body_mut(&blob) {
            body.invalidate_content();
        }
        self.dirty = true;
    }
}
