use super::*;
use crate::{
    theme::palette::{Role, Usage},
    view::{Text, TextReveal},
};

struct CapsuleBudget {
    threshold: f32,
    limit: f32,
    vertical: bool,
    metrics: CapsuleMetrics,
}

impl CapsuleBudget {
    // Minimal 可为非正方形，预算取决于所在胶囊的方向，不能从单元呈现推断。
    fn length(&self, size: Size) -> f32 {
        if self.vertical {
            size.height
        } else {
            size.width
        }
    }

    fn spacing(&self, count: usize) -> f32 {
        2. * self.metrics.segment_inset + count.saturating_sub(1) as f32 * self.metrics.segment_gap
    }

    fn total(&self, plans: &[SegmentPlan]) -> f32 {
        let mut count = 0;
        let mut length = 0.;
        for plan in plans {
            let n = self.length(plan.layout.size);
            if n > 0. {
                length += n;
                count += 1;
            }
        }
        length + self.spacing(count)
    }
}

impl<M: TextMeasurer> Stage<M> {
    fn text_has_ink(&self, text: &Text, accent: Color) -> bool {
        let theme = self.theme.as_deref();
        let visible = |c: Color| c.resolve(theme, Usage::Text).a > 0;
        let base = visible(text.style.color(text.color));
        let fill = text.fill_color.unwrap_or(accent);
        // 片段按 UTF-16 顺序排列，间隙才使用整行原色。空白即使有宽度也不算字形。
        let mut chars = text.content.chars();
        let mut offset = 0;
        let mut has_glyph = |end| {
            let mut found = false;
            while offset < end {
                let Some(ch) = chars.next() else { break };
                offset += ch.len_utf16() as u32;
                found |= !ch.is_whitespace();
            }
            found
        };
        for span in &*text.spans {
            if has_glyph(span.range.start) && base {
                return true;
            }
            let ink = span.color.map_or(base, visible);
            if ink && span.highlight {
                return true;
            }
            if !has_glyph(span.range.end) {
                continue;
            }
            let p = span.progress.map_or(0., |b| b.sample(self.now));
            // 布局不逐帧重选，仍会显色的绑定须保留，否则整段将失去首次唤醒。
            if ink && (p == 0. || text.reveal == TextReveal::Sweep && p < 1.)
                || span
                    .progress
                    .is_some_and(|b| (p > 0. || b.deadline(1.).is_some()) && visible(fill))
            {
                return true;
            }
        }
        base && !chars.as_str().trim().is_empty()
    }

    // 只在选择竖排或 Minimal 时检查前景；空画布和透明文字也会生成占位图元。
    fn visible(&self, layout: &Layout) -> bool {
        let theme = self.theme.as_deref();
        layout.primitives.iter().any(|p| {
            !p.path.slot.is_background()
                && p.opacity > 0.
                && p.rect.width > 0.
                && p.rect.height > 0.
                && match &p.paint {
                    Paint::Canvas(c) => {
                        c.scale_to(p.rect).is_some() && crate::content::canvas_has_ink(c, theme)
                    }
                    Paint::Text(t) => self.text_has_ink(&t.text, p.accent),
                    Paint::Symbol(s) => {
                        let color = s.color.unwrap_or(Color::semantic(Role::Icon));
                        color.resolve(theme, Usage::Icon).a > 0
                            || s.badge
                                .is_some_and(|bg| bg.resolve(theme, Usage::Fill).a > 0)
                    }
                    Paint::Series(s) => {
                        s.color.unwrap_or(p.accent).resolve(theme, Usage::Series).a > 0
                    }
                    Paint::Template(_, _, color) => color.resolve(theme, Usage::Icon).a > 0,
                    Paint::Surface(color) => color.resolve(theme, Usage::Fill).a > 0,
                    Paint::Button(b) if b.plain => false,
                    _ => true,
                }
        })
    }

    /// 按主轴顺序返回实时命中框；外轮廓仍由整条 Blob 绘制。
    pub fn segments(&self, blob: &BlobId) -> impl Iterator<Item = Segment<'_>> {
        self.body(blob).into_iter().flat_map(move |b| {
            b.segments.iter().map(move |s| {
                let mut segment = b.segment(s, self.reduced);
                if matches!(s.owner, Owner::Overflow(_)) {
                    // 更多入口只有点组自身变亮，任何模式都不绘制按钮底。
                    segment.surface_alpha = 0.;
                }
                segment
            })
        })
    }

    /// Full motion moves one hover surface between Segments. Reduced motion
    /// changes brightness in place so the pressed surface stays under the pointer.
    pub fn segment_surfaces(&self, blob: &BlobId, mut draw: impl FnMut(Rect, f32)) {
        if self.reduced
            && let Some(b) = self.body(blob)
            && b.surface_alpha.value > 0.
        {
            let rect = b.contour(self.reduced).rect();
            draw(
                rect.outset(-self.metrics().segment_inset.min(rect.capsule_radius())),
                b.surface_alpha.value * (b.hidden.value * b.opacity.value).clamp(0., 1.),
            );
        }
        let mut alpha = 0.;
        let mut rect = Rect::default();
        for s in self
            .segments(blob)
            .filter(|s| s.surface_alpha > 0. && s.rect.width.min(s.rect.height) > 0.)
        {
            let r = crate::motion::scaled(s.rect, s.rect.midpoint(), s.scale);
            if self.reduced {
                draw(r, s.surface_alpha);
                continue;
            }
            alpha += s.surface_alpha;
            let weight = s.surface_alpha / alpha;
            rect.x += (r.x - rect.x) * weight;
            rect.y += (r.y - rect.y) * weight;
            rect.width += (r.width - rect.width) * weight;
            rect.height += (r.height - rect.height) * weight;
        }
        if alpha > 0. {
            draw(rect, alpha.min(f32::from(Color::SURFACE_PRESSED.a) / 255.));
        }
    }

    pub fn anchor_for(&self, id: &ActivityId) -> Option<Anchor> {
        for (&anchor, selector) in &self.selectors {
            if let Some(row) = selector.rows().iter().position(|v| v == id) {
                return Some(anchor.row(row as u8));
            }
        }
        self.parks
            .iter()
            .find(|(_, p)| p.members.contains(id))
            .map(|(&key, _)| Anchor::Detached(key))
            .or_else(|| {
                self.arbiter
                    .decision()
                    .dock
                    .contains(&Owner::Activity(id.clone()))
                    .then_some(Anchor::Dock)
            })
    }

    pub(super) fn owners(&self, a: Anchor) -> Vec<Owner> {
        if let Anchor::More(_, row) = a {
            let s = &self.selectors[&a.parent()];
            return vec![Owner::Activity(s.rows()[usize::from(row)].clone())];
        }
        // 竖排的 peek 在内侧单独附着，不参与胶囊的密度和轮换焦点计算。
        let members = self.arbiter.decision().members(a);
        let skip = self.vertical(a) && matches!(members.first(), Some(Owner::Alert(_)));
        members[usize::from(skip)..].to_vec()
    }

    fn segment_plan(&mut self, owner: Owner, form: Form, c: &CapsuleMetrics) -> SegmentPlan {
        let mut plan = SegmentPlan {
            layout: self.layout_for(&owner, form, None, c),
            accent: self.accent(&owner),
            owner,
            form,
            rect: Rect::default(),
        };
        let vertical = matches!(form, Form::Vertical(_));
        if vertical && !self.visible(&plan.layout) {
            self.change_form(&mut plan, Form::Minimal, c);
        }
        // 从侧边撕出后，断桥前也要保留图标；显式 Minimal 预览仍只看插件提供的内容。
        if plan.form == Form::Minimal
            && (vertical || self.drag.is_some())
            && !self.visible(&plan.layout)
        {
            self.change_form(&mut plan, Form::Icon, c);
        }
        plan
    }

    fn change_form(&mut self, p: &mut SegmentPlan, form: Form, c: &CapsuleMetrics) {
        p.layout = self.layout_for(&p.owner, form, None, c);
        p.form = form;
    }

    fn focus_index(&self, anchor: Anchor, owners: &[Owner], expanded: Option<&Owner>) -> usize {
        let minimal = expanded.is_some_and(|owner| {
            self.segments(&BlobId::Anchor(anchor))
                .any(|s| s.owner == owner && s.kind == SegmentKind::Minimal)
        });
        let hover = self
            .density_hover
            .as_ref()
            .filter(|_| !self.vertical(anchor))
            .filter(|(blob, _)| *blob == BlobId::Anchor(anchor))
            .map(|(_, owner)| owner)
            .filter(|owner| !minimal || Some(*owner) != expanded);
        let demand = (anchor == Anchor::Dock)
            .then(|| self.arbiter.on_demand().last())
            .flatten();
        // 显式唤出的来源优先。仍在展开的按需单元由 fold_tail 单独保留。
        let focus = self
            .focus
            .get(&anchor)
            .or(demand)
            .cloned()
            .map(Owner::Activity);
        // 展开单元由 fold_tail 保留；轮换时仍须把完整单元的位置让给新焦点。
        hover
            .into_iter()
            .chain(focus.as_ref())
            .chain(expanded.filter(|_| !minimal))
            .find_map(|o| owners.iter().position(|v| v == o))
            .unwrap_or_else(|| {
                (0..owners.len())
                    .max_by_key(|&i| (self.arbiter.priority(&owners[i]), std::cmp::Reverse(i)))
                    .expect("nonempty capsule")
            })
    }

    /// Rects are local to the capsule center. Pure translation never relays out the ink.
    pub(super) fn capsule(
        &mut self,
        anchor: Anchor,
        mut owners: Vec<Owner>,
        expanded: Option<(&Owner, ExpandedSize)>,
    ) -> (Vec<SegmentPlan>, Size) {
        let viewport = self.anchor_viewport(anchor);
        let work = viewport.work;
        let edge = self.edge(anchor);
        let side = edge.is_some_and(DockEdge::vertical);
        let c = self.metrics();
        let available = |span: f32| (span - 2. * crate::TOP_MARGIN).max(1.);
        let (span, limit, cross) = if side {
            (work.height, available(work.height), available(work.width))
        } else if let Some((_, slot)) = self.anchor_taskbar(anchor) {
            (work.width, slot.width, slot.height)
        } else {
            // 省略时保留原来的窄屏预算；显式预留按总量扣一次，零也只保留工作区边距。
            let limit = match anchor {
                Anchor::Dock => c
                    .dock_reserve
                    .map_or(viewport.dock_limit(), |r| work.width - r),
                Anchor::Detached(_) => c
                    .detached_reserve
                    .map_or(viewport.detached_limit(), |r| work.width - r),
                Anchor::More(..) => viewport.dock_limit(),
            };
            let mut limit = limit.max(c.minimum().width).min(available(work.width));
            if matches!(anchor, Anchor::More(..)) && self.vertical(anchor.parent()) {
                // 侧边更多列表仍横排，但不能侵占竖向锚点及其附着净距。
                limit = limit
                    .min((available(work.width) - c.compact_height - c.attachment_gap).max(1.));
            }
            (work.width, limit, available(work.height))
        };
        let threshold = self
            .minimal_threshold
            .percent()
            .map_or(limit, |p| limit.min(span * f32::from(p) / 100.));
        let mut budget = CapsuleBudget {
            threshold,
            limit,
            vertical: side,
            metrics: c.constrained(limit, cross, side),
        };
        // 三点紧跟按需项；展开正文时移除入口，避免妨碍锚点吸收。
        let selector = if anchor == Anchor::Dock
            && self.arbiter.allows_anchor_click(anchor)
            && self.arbiter.demand_candidates().len() > self.arbiter.on_demand().len()
            && let Some(id) = self.arbiter.on_demand().last()
            && !matches!(expanded, Some((Owner::Activity(owner), _)) if owner == id)
        {
            owners
                .iter()
                .position(|o| matches!(o, Owner::Activity(a) if a == id))
        } else {
            None
        };
        // 撕出的单元在断桥前保留原 Minimal，换向也不提前撑开。
        let minimal = self.preview == Some(Presentation::Minimal)
            || self
                .drag
                .as_ref()
                .is_some_and(|d| anchor == Anchor::Detached(d.id) && d.minimal);
        if !side && owners.len() == 1 {
            self.single_compact(
                owners.pop().expect("单个单元"),
                expanded,
                &budget.metrics,
                selector.map(|_| anchor),
                minimal,
            )
        } else {
            let peek = self.peek_origin.filter(|_| {
                !side
                    && expanded.is_none()
                    && self
                        .density_hover
                        .as_ref()
                        .is_some_and(|(id, _)| *id == BlobId::Anchor(anchor))
            });
            let mut plans = Vec::with_capacity(owners.len() + usize::from(selector.is_some()));
            let mut pointed = None;
            if !owners.is_empty() {
                let opened = expanded.map(|(o, _)| o);
                let mut focus = self.focus_index(anchor, &owners, opened);
                pointed = peek.map(|origin| (origin, owners[focus].clone()));
                let count = owners.len();
                for (i, owner) in owners.into_iter().enumerate() {
                    let form = if minimal {
                        Form::Minimal
                    } else if side {
                        Form::vertical(budget.limit - 2. * budget.metrics.segment_inset)
                    } else {
                        Form::segment(i == 0, i + 1 == count && selector != Some(i), budget.limit)
                    };
                    plans.push(self.segment_plan(owner, form, &budget.metrics));
                    if selector == Some(i) {
                        plans.push(self.segment_plan(
                            Owner::Overflow(anchor),
                            Form::Selector,
                            &budget.metrics,
                        ));
                        focus += usize::from(i < focus);
                    }
                }
                if plans.len() > 1 {
                    self.fit_segments(anchor, &mut plans, focus, &budget, peek.is_some(), opened);
                    self.fit_protected(&mut plans, &mut budget);
                }
            }
            if side {
                return self.vertical_capsule(plans, expanded, &budget);
            }
            self.horizontal_capsule(plans, expanded, pointed, &budget)
        }
    }

    fn vertical_capsule(
        &mut self,
        mut plans: Vec<SegmentPlan>,
        expanded: Option<(&Owner, ExpandedSize)>,
        budget: &CapsuleBudget,
    ) -> (Vec<SegmentPlan>, Size) {
        let c = &budget.metrics;
        if plans.is_empty() {
            return (plans, Size::new(c.idle_height, c.idle_width));
        }
        let length = budget.total(&plans);
        let mut y = c.segment_inset - length * 0.5;
        for p in &mut plans {
            let Size { width, height } = p.layout.size;
            let width = if matches!(p.owner, Owner::Overflow(_)) {
                c.segment_cross()
            } else {
                width
            };
            p.rect = Rect::new(-width * 0.5, y, width, height);
            y += height + c.segment_gap;
            // 按完整单元保留热区，迁移同 Key 的墨迹不带动上下邻居。
            if let Some((owner, tier)) = expanded
                && &p.owner == owner
            {
                p.layout = self.layout_for(owner, p.form, Some(tier), c);
            }
        }
        // 单个 Minimal 也保留竖向胶囊的轮廓。
        (
            plans,
            Size::new(c.compact_height, length.max(c.vertical_min_height)),
        )
    }

    fn single_compact(
        &mut self,
        owner: Owner,
        expanded: Option<(&Owner, ExpandedSize)>,
        c: &CapsuleMetrics,
        selector: Option<Anchor>,
        minimal: bool,
    ) -> (Vec<SegmentPlan>, Size) {
        let mut entry = selector.map(|a| self.segment_plan(Owner::Overflow(a), Form::Selector, c));
        let max_width = c.compact_max_width;
        let mut gap = c.segment_gap;
        if let Some(e) = &mut entry {
            if e.layout.size.width >= max_width {
                e.layout = Arc::new(layout::more(&self.measurer, max_width * 0.5));
            }
            // 按需项与三点都是入口，极大间隔不能把正文挤成点击收起用的零宽接缝。
            gap = gap.min((max_width - 2. * c.segment_inset - e.layout.size.width - 1.).max(0.));
        }
        let form = if minimal {
            Form::Minimal
        } else {
            // 单项仍用原 Compact 留白；先给尾部入口留位，再截断正文。
            let extra = entry.as_ref().map_or(0., |e| e.layout.size.width + gap);
            Form::compact(CompactKind::Single, max_width - extra)
        };
        let mut p = self.segment_plan(owner, form, c);
        if let Some((_, tier)) = expanded {
            p.layout = self.layout_for(&p.owner, p.form, Some(tier), c);
        }
        let size = p.layout.size;
        if let Some(mut entry) = entry {
            let width = size.width + gap + entry.layout.size.width;
            // 正文内容按单项居中，热区和入口使用相同的外缘。
            let inset = c.segment_inset.min((size.width - 1.).max(0.) * 0.5);
            let h = c.segment_cross();
            p.rect = Rect::new(inset - width * 0.5, -h * 0.5, size.width - 2. * inset, h);
            entry.rect = Rect::new(p.rect.right() + gap, -h * 0.5, entry.layout.size.width, h);
            return (vec![p, entry], Size::new(width, c.compact_height));
        }
        p.rect = Rect::around(Point::default(), size);
        // 预览只展示一个同舱单元，仍保留胶囊两侧的外缘。
        let capsule = if self.preview == Some(Presentation::Minimal) {
            Size::new(size.width + 2. * c.segment_inset, c.compact_height)
        } else {
            size
        };
        (vec![p], capsule)
    }

    fn horizontal_capsule(
        &mut self,
        mut plans: Vec<SegmentPlan>,
        expanded: Option<(&Owner, ExpandedSize)>,
        peek: Option<(PeekOrigin, Owner)>,
        budget: &CapsuleBudget,
    ) -> (Vec<SegmentPlan>, Size) {
        let c = &budget.metrics;
        if plans.is_empty() {
            return (plans, Size::new(c.idle_width, c.idle_height));
        }
        // Density comes from the intact capsule. Optical padding comes from the
        // visible ends after the opened Segment has given up its migrated ink.
        if let Some((owner, tier)) = expanded
            && let Some(p) = plans.iter_mut().find(|p| p.owner == *owner)
        {
            self.omit_migrated(p, tier, c);
        }
        let first = plans.iter().position(|p| p.layout.size.width > 0.);
        let last = plans.iter().rposition(|p| p.layout.size.width > 0.);
        for (i, p) in plans.iter_mut().enumerate() {
            if let Form::Compact(_, limit) = p.form
                && p.layout.size.width > 0.
            {
                let form = Form::segment(Some(i) == first, Some(i) == last, f32::from_bits(limit));
                if form != p.form {
                    self.change_form(p, form, c);
                    if let Some((owner, tier)) = expanded
                        && p.owner == *owner
                    {
                        self.omit_migrated(p, tier, c);
                    }
                }
            }
        }
        let natural = budget.total(&plans);
        let width = peek.as_ref().map_or(natural, |(origin, _)| {
            natural.max(origin.width.min(budget.limit))
        });
        let slack = width - natural;
        let mut x = c.segment_inset - width * 0.5;
        let mut visible = false;
        for (i, p) in plans.iter_mut().enumerate() {
            let w = p.layout.size.width;
            let h = if matches!(p.owner, Owner::Overflow(_)) {
                c.segment_cross()
            } else {
                p.layout.size.height
            };
            if w == 0. {
                let seam = x + if visible && last.is_some_and(|last| i < last) {
                    c.segment_gap * 0.5
                } else {
                    0.
                };
                p.rect = Rect::new(seam, -h * 0.5, 0., h);
                continue;
            }
            if visible {
                x += c.segment_gap;
            }
            visible = true;
            if let Some((origin, pointed)) = &peek
                && &p.owner == pointed
            {
                // Keep the old Minimal interval inside the tight hover surface.
                // Any surplus left by its neighbours stays black, outside the slot.
                let left = if first == Some(i) {
                    0.
                } else if last == Some(i) {
                    slack
                } else {
                    (origin.center_x - w * 0.5 - x).clamp(0., slack)
                };
                p.rect = Rect::new(x + left, -h * 0.5, w, h);
                x += slack + w;
            } else {
                p.rect = Rect::new(x, -h * 0.5, w, h);
                x += w;
            }
        }
        (plans, Size::new(width, c.compact_height))
    }

    fn omit_migrated(&mut self, p: &mut SegmentPlan, tier: ExpandedSize, c: &CapsuleMetrics) {
        p.layout = self.layout_for(&p.owner, p.form, Some(tier), c);
        if p.form == Form::Minimal && !p.layout.has_elements() {
            Arc::make_mut(&mut p.layout).size.width = 0.;
        }
    }

    fn shrink_segment(&mut self, plan: &mut SegmentPlan, budget: &CapsuleBudget) -> f32 {
        let c = &budget.metrics;
        let saved = budget.length(plan.layout.size)
            - budget.length(Size::new(c.minimal_width, c.minimal_height));
        if saved <= 0. {
            return 0.;
        }
        let minimal = self.layout_for(&plan.owner, Form::Minimal, None, c);
        if !self.visible(&minimal) {
            return 0.;
        }
        plan.layout = minimal;
        plan.form = Form::Minimal;
        saved
    }

    fn fit_segments(
        &mut self,
        anchor: Anchor,
        plans: &mut Vec<SegmentPlan>,
        focus: usize,
        budget: &CapsuleBudget,
        peeking: bool,
        expanded: Option<&Owner>,
    ) {
        let mut width = budget.total(plans);
        if width <= budget.threshold {
            return;
        }
        let mut order: Vec<_> = (0..plans.len())
            .filter(|&i| i != focus && matches!(plans[i].owner, Owner::Activity(_)))
            .collect();
        order.sort_unstable_by_key(|&i| {
            (self.arbiter.priority(&plans[i].owner), std::cmp::Reverse(i))
        });
        if peeking {
            for &i in &order {
                let p = &mut plans[i];
                if self.body(&BlobId::Anchor(anchor)).is_some_and(|b| {
                    b.segments
                        .iter()
                        .any(|s| s.owner == p.owner && s.kind == SegmentKind::Minimal)
                }) {
                    width -= self.shrink_segment(p, budget);
                }
            }
        }
        for i in order {
            if width <= budget.threshold {
                break;
            }
            width -= self.shrink_segment(&mut plans[i], budget);
        }
        // 用户只指定何时开始精简，真正超出可用长度才把队尾移入更多。
        if width > budget.limit {
            self.fold_tail(anchor, plans, focus, width, budget, expanded);
        }
    }

    fn fold_tail(
        &mut self,
        anchor: Anchor,
        plans: &mut Vec<SegmentPlan>,
        focus: usize,
        mut width: f32,
        budget: &CapsuleBudget,
        expanded: Option<&Owner>,
    ) {
        let c = &budget.metrics;
        let limit = budget.limit;
        let protected = plans[focus].owner.clone();
        let temporary = (anchor == Anchor::Dock)
            .then(|| self.arbiter.on_demand().last())
            .flatten()
            .cloned()
            .map(Owner::Activity);
        let removable = |p: &SegmentPlan| {
            // 悬停其他 Minimal 时按需项可以收窄，但始终保留它的独立命中区。
            p.owner != protected
                && Some(&p.owner) != expanded
                && Some(&p.owner) != temporary.as_ref()
                && matches!(p.owner, Owner::Activity(_))
        };
        if let Some(i) = plans.iter().position(|p| p.form == Form::Selector) {
            let extra = budget.length(plans[i].layout.size) + c.segment_gap;
            let body = &mut plans[i - 1];
            let room = budget.length(body.layout.size) - (width - limit);
            if width - extra <= limit
                && room >= c.segment_min_width
                && matches!(body.form, Form::Compact(..))
            {
                // 原来无需折叠时先截断正文，始终给更多入口留足宽度。
                self.change_form(body, Form::segment(i == 1, false, room), c);
                return;
            }
            let entry = plans.remove(i);
            width -= extra;
            if !plans.iter().any(removable) {
                // 仅剩不可折叠的单元（如 peek 和当前项），在入口以外平分空间。
                self.share_length(plans, budget, extra);
                plans.insert(i, entry);
                return;
            }
            // 已有折叠时只保留右端三点，移出的入口和待命项不计入折叠数。
        }
        let mut end = plans.len();
        let mut count = 0;
        while let Some(i) = plans[..end].iter().rposition(removable) {
            let removed = plans.remove(i);
            width -= budget.length(removed.layout.size) + c.segment_gap;
            end = i;
            count += 1;
            // 右端留给三点，最后一个正文不再占用端盖。
            let last = plans.len() - 1;
            for i in [Some(0), (last != 0).then_some(last)].into_iter().flatten() {
                let p = &mut plans[i];
                let form = Form::segment(i == 0, false, limit);
                if matches!(p.form, Form::Compact(..)) && p.form != form {
                    width -= p.layout.size.width;
                    self.change_form(p, form, c);
                    width += p.layout.size.width;
                }
            }
            if width + self.more.size.width.min(c.segment_cross()) + c.segment_gap <= limit {
                break;
            }
        }
        let entry = (count > 0)
            .then(|| self.segment_plan(Owner::Overflow(anchor), Form::Overflow(count), c));
        let extra = entry
            .as_ref()
            .map_or(0., |p| budget.length(p.layout.size) + c.segment_gap);
        if width + extra > limit {
            self.share_length(plans, budget, extra);
        }
        plans.extend(entry);
    }

    fn share_length(&mut self, plans: &mut [SegmentPlan], budget: &CapsuleBudget, extra: f32) {
        let n = plans.len();
        let fixed = plans
            .iter()
            .filter(|p| matches!(p.form, Form::Minimal | Form::Icon))
            .map(|p| budget.length(p.layout.size));
        let minimal = fixed.clone().count();
        if n > minimal {
            // 焦点和已展开单元都不能折叠；扣除固定热区和间距后，按主轴重排剩余内容。
            let share = (budget.limit - extra - budget.spacing(n) - fixed.sum::<f32>())
                / (n - minimal) as f32;
            if share <= 0. {
                return;
            }
            for (i, p) in plans.iter_mut().enumerate() {
                let form = match p.form {
                    Form::Compact(..) => Form::segment(i == 0, i + 1 == n && extra == 0., share),
                    Form::Vertical(_) => Form::vertical(share),
                    _ => continue,
                };
                self.change_form(p, form, &budget.metrics);
            }
        }
    }

    // 仅当固定单元和留白已占满屏幕时，收紧它们并重排，保证不可折叠的入口仍留在胶囊内。
    fn fit_protected(&mut self, plans: &mut [SegmentPlan], budget: &mut CapsuleBudget) {
        // 按份重排后，小数舍入不应触发再次均分。
        if budget.total(plans) <= budget.limit * (1. + 4. * f32::EPSILON) {
            return;
        }
        let count = plans.len() as f32;
        let space = budget.limit / (2. * count + 1.);
        budget.metrics.segment_gap = budget.metrics.segment_gap.min(space);
        budget.metrics.segment_inset = budget.metrics.segment_inset.min(space);
        let share = (budget.limit - budget.spacing(plans.len())) / count;
        let c = &mut budget.metrics;
        if budget.vertical {
            c.minimal_height = c.minimal_height.min(share);
        } else {
            c.minimal_width = c.minimal_width.min(share);
        }
        for p in plans {
            let form = match p.form {
                Form::Compact(kind, _) => Form::compact(kind, share),
                Form::Vertical(_) => Form::vertical(share),
                Form::Overflow(_) | Form::Selector => {
                    if p.layout.size.width > share {
                        p.layout = Arc::new(layout::more(&self.measurer, share));
                    }
                    continue;
                }
                form => form,
            };
            self.change_form(p, form, c);
        }
    }

    /// 侧边读数不占仲裁展开位；与其他锚点的展开体一起交给宿主判断阅读保护。
    pub fn reading_owners(&self) -> impl Iterator<Item = &Owner> {
        let expanded = self.arbiter.decision().expansions().map(|(_, owner)| owner);
        expanded.chain(self.last_targets.iter().filter_map(|t| {
            let BlobId::Expanded(_) = t.id else {
                return None;
            };
            let slot = t.segments.first()?;
            matches!(slot.form, Form::Compact(..)).then_some(&slot.owner)
        }))
    }

    fn crossing_readout(&self) -> bool {
        let (Some(p), Some((blob, owner))) = (self.cursor, &self.density_hover) else {
            return false;
        };
        if self.arbiter.decision().expanded(*blob.anchor()).is_some() {
            return false;
        }
        let Some(card) = self
            .body(&BlobId::Expanded(*blob.anchor()))
            .filter(|b| b.presence == Presence::Live && b.owner.as_ref() == Some(owner))
        else {
            return false;
        };
        if self.hover.as_ref().is_some_and(|hit| hit.blob == card.id) {
            return true;
        }
        // 只保护原单元至读数之间的通道，包含内沿及降低动态时没有液桥的空隙。
        self.segments(blob).any(|s| {
            let x = s.rect.midpoint().x;
            let end = card.geom.center().x;
            s.owner == owner
                && (x.min(end)..=x.max(end)).contains(&p.x)
                && (s.rect.y..=s.rect.bottom()).contains(&p.y)
        })
    }

    pub(super) fn update_density(&mut self, allow_preview: bool) {
        // 指针经过液桥进入横向读数时维持原单元，不来回收展。
        if self.menu_open() || !self.capturing() && self.crossing_readout() {
            return;
        }
        let new = self
            .hover
            .as_ref()
            .filter(|h| {
                self.hover_at.is_none()
                    // 防抖到期或窗口区域变化产生的同坐标移动，不能把轮换焦点抢回去。
                    && !self.stationary_wheel
                    && !self.dragging_blob()
                    && !self.more_open_at(*h.blob.anchor())
                    && self.arbiter.allows_anchor_click(*h.blob.anchor())
                    && self.stationary_click.is_none_or(|(id, _)| id != h.blob)
                    && !matches!(h.owner, Some(Owner::Overflow(_)))
                    && matches!(h.blob, BlobId::Anchor(_))
            })
            .and_then(|h| h.owner.as_ref().map(|o| (h.blob, o.clone())));
        if new != self.density_hover || allow_preview && self.peek_origin.is_none() {
            let peek = new.as_ref().and_then(|(id, owner)| {
                let b = self.body(id)?;
                let s = b
                    .segments
                    .iter()
                    .find(|s| s.owner == *owner && s.kind == SegmentKind::Minimal)?;
                Some(PeekOrigin {
                    width: b.geom.width.value,
                    center_x: s.geom.x.value,
                })
            });
            // 尚未停稳时只移动浅底，保留原单元的位置，避免舒展先把目标推离指针。
            if peek.is_some() && !allow_preview {
                return;
            }
            self.peek_origin = peek;
            self.density_hover = new;
            if !self.placements.is_empty() {
                self.update_parking();
            }
            self.sync(None);
        }
    }

    pub(super) fn rotate(&mut self, anchor: Anchor, reverse: bool) {
        let overflow = self
            .segments(&BlobId::Anchor(anchor))
            .any(|s| matches!(s.kind, SegmentKind::Overflow(_)));
        let mut residents = Vec::new();
        let mut current = None;
        if overflow {
            let owners = self.owners(anchor);
            if owners.is_empty() {
                return;
            }
            let focus = self.focus_index(anchor, &owners, None);
            if let Owner::Activity(id) = &owners[focus] {
                current = Some(id.clone());
            }
            residents.extend(owners.into_iter().filter_map(|o| match o {
                Owner::Activity(id)
                    if anchor != Anchor::Dock || !self.arbiter.on_demand().contains(&id) =>
                {
                    Some(id)
                }
                _ => None,
            }));
        }
        let Some(seat) =
            self.arbiter
                .select_seat(anchor, residents, current.as_ref(), reverse, self.now)
        else {
            return;
        };
        self.hold_wheel(anchor);
        if !self.reduced
            && let Some(b) = self.body_mut(&BlobId::Anchor(anchor))
        {
            b.nudge.target = if reverse { -6. } else { 6. };
        }
        self.focus_seat(anchor, seat);
        self.sync(Some(anchor));
    }

    pub(super) fn focus_seat(&mut self, anchor: Anchor, seat: WheelSeat) {
        self.stationary_wheel = true;
        self.density_hover = None;
        self.peek_origin = None;
        match seat {
            // 临时单元的焦点随 Arbiter 归还，不能在切回常驻后复活。
            WheelSeat::Activity(id) if !self.arbiter.on_demand().contains(&id) => {
                self.focus.insert(anchor, id);
            }
            _ => {
                self.focus.remove(&anchor);
            }
        }
        if !self.placements.is_empty() {
            self.update_parking();
        }
    }
}

impl Form {
    pub(super) fn segment_kind(self) -> SegmentKind {
        match self {
            Self::Compact(..) | Self::Vertical(_) => SegmentKind::Compact,
            Self::Minimal | Self::Icon => SegmentKind::Minimal,
            Self::Overflow(n) => SegmentKind::Overflow(n),
            Self::Selector => SegmentKind::Selector,
            Self::Expanded(_) => unreachable!("only anchors have Segments"),
        }
    }
    fn segment(first: bool, last: bool, limit: f32) -> Self {
        Self::compact(CompactKind::Segment { first, last }, limit)
    }

    fn vertical(limit: f32) -> Self {
        Self::Vertical(limit.max(0.).to_bits())
    }

    pub(super) fn compact(kind: CompactKind, limit: f32) -> Self {
        Self::Compact(kind, limit.to_bits())
    }
}
