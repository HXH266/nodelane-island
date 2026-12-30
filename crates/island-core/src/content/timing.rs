//! 自主滚动只累计可见时间；进度绑定始终按绝对时刻采样。两者共用可见性和唤醒判断。
use super::{Arbiter, Body, Content, Owner, Paint, Track};
use crate::{
    clock::ProgressBinding,
    layout::SpanRun,
    scene::BlobId,
    theme::palette::Usage,
    view::{ScrollMode, TextReveal, TextScroll, TextSpan},
};
use std::{ops::Range, sync::Arc, time::Duration};

pub(super) struct PausedScroll {
    blob: BlobId,
    content: Arc<str>,
    scroll: TextScroll,
    elapsed: f64,
}

impl Content {
    // 隐藏更新、收回展开体和锚点收成黑条都会销毁轨道。只保存滚动身份和时间，
    // 不保留旧快照的画刷、图像或交互状态，也不让已经结束的单元继承进度。
    pub fn pause_scroll(&mut self, arbiter: &Arbiter, now: Duration, bar: impl Fn(BlobId) -> bool) {
        for t in &mut self.tracks {
            // 穿透期间别处刷新快照，不能截断仍可见的单行文字已累计的阅读时间。
            let pause = if arbiter.hidden() {
                !t.blob.fullscreen_visible(arbiter.decision())
                    || !t.current_owner(arbiter.decision())
            } else {
                bar(t.blob)
            };
            if !t.live || !pause {
                continue;
            }
            t.finish_visible_interval(now);
            if t.scroll_phase > 0.
                && let Paint::Text(run) = &t.item.paint
                && let Some(scroll @ TextScroll::Auto { .. }) = run.text.scroll
            {
                self.paused_scroll.insert(
                    (t.owner.clone(), t.item.id.clone()),
                    PausedScroll {
                        blob: t.blob,
                        content: run.text.content.clone(),
                        scroll,
                        elapsed: t.scroll_phase,
                    },
                );
            }
        }
        self.paused_scroll.retain(|(owner, _), _| match owner {
            Owner::Activity(id) => arbiter.enabled(id),
            Owner::Alert(id) => arbiter.alert(id).is_some(),
            _ => false,
        });
    }

    // 全屏期间各锚点可分别恢复。先按本轮可见目标交还进度，未露出的记录继续保留。
    pub(super) fn resume_visible_scroll(&mut self, bodies: &[Body]) {
        if self.paused_scroll.is_empty() {
            return;
        }
        for t in &mut self.tracks {
            if t.live
                && let Paint::Text(run) = &t.item.paint
                && bodies
                    .iter()
                    .any(|b| b.id == t.blob && b.hidden.target > 0.)
                && let Some(saved) = self
                    .paused_scroll
                    .remove(&(t.owner.clone(), t.item.id.clone()))
                && run.text.content == saved.content
                && run.text.scroll == Some(saved.scroll)
            {
                t.scroll_phase = saved.elapsed;
                t.scroll_since = None;
                t.text_offset = None;
            }
        }
    }

    pub fn resume_scroll(&mut self, bar: impl Fn(BlobId) -> bool) {
        // 已恢复的锚点丢弃未匹配的旧记录，仍收成黑条的胶囊继续保留阅读进度。
        self.paused_scroll.retain(|_, saved| bar(saved.blob));
    }
}

#[derive(Default)]
pub(super) struct Sampling {
    pub now: Duration,
    pub next: Option<Duration>,
    pub cycling: bool,
    pub reduced: bool,
    previous: Duration,
}

impl Sampling {
    pub fn begin(&mut self, now: Duration, reduced: bool) {
        *self = Self {
            now,
            previous: self.now,
            reduced,
            ..Self::default()
        };
    }

    fn wait_until(&mut self, at: Duration) {
        self.next = Some(self.next.map_or(at, |old| old.min(at)));
    }

    // 路程很长、速度很慢的读数只在墨迹能移动 1/4 DIP 时唤醒。短于一帧则交给合成时钟。
    fn move_until(&mut self, next: Duration, end: Duration) {
        let next = if self.reduced {
            next.max(self.now.saturating_add(Duration::from_millis(100)))
        } else {
            next
        };
        let at = next.min(end);
        if at.saturating_sub(self.now) <= Duration::from_millis(16) {
            self.cycling = true;
        } else {
            self.wait_until(at);
        }
    }

    fn step(&mut self, binding: ProgressBinding) -> bool {
        // 读数舍入为 f32 后才判正。极长区间在半个最小正数之前仍为零，不能从起点一直空转。
        const ZERO_EDGE: f64 = f32::from_bits(1) as f64 * 0.5;
        let filled = binding.sample(self.now) > 0.;
        if !filled && let Some(start) = binding.deadline(ZERO_EDGE) {
            if self.now < start {
                self.wait_until(start);
            } else {
                self.cycling = true;
            }
        }
        filled != (binding.sample(self.previous) > 0.)
    }

    fn watch(&mut self, binding: ProgressBinding, distance: f32, visible: Range<f32>) -> bool {
        let value = binding.sample(self.now);
        let last = binding.sample(self.previous);
        if value < visible.end
            && let Some(end) = binding.deadline(f64::from(visible.end))
        {
            if let Some(start) = binding.deadline(f64::from(visible.start))
                && self.now < start
            {
                self.wait_until(start);
            } else {
                let next = (f64::from(value) + 0.25 / f64::from(distance.max(1.)))
                    .min(f64::from(visible.end));
                self.move_until(binding.deadline(next).unwrap_or(end), end);
            }
        }
        // 跳过整个可见区间也要提交最后一次变化。
        value.clamp(visible.start, visible.end) != last.clamp(visible.start, visible.end)
    }

    fn watch_viewport(
        &mut self,
        binding: ProgressBinding,
        step: bool,
        runs: &[SpanRun],
        offset: f32,
        width: f32,
    ) -> bool {
        // 画刷按原文顺序累计区间宽度。反算视口对应的进度，只在硬边进入后续帧。
        let total = runs.iter().map(|r| r.width).sum::<f32>();
        let mut before = 0.;
        let mut dirty = false;
        for r in runs {
            let left = (offset - r.left).max(0.);
            let right = (offset + width - r.left).min(r.width);
            if right > left {
                if step {
                    return self.step(binding);
                }
                let (start, end) = if r.rtl {
                    (r.width - right, r.width - left)
                } else {
                    (left, right)
                };
                dirty |= self.watch(
                    binding,
                    total,
                    (before + start) / total..(before + end) / total,
                );
            }
            before += r.width;
        }
        dirty
    }

    fn after(&self, seconds: f64) -> Duration {
        self.now.saturating_add(
            Duration::try_from_secs_f64(seconds)
                .unwrap_or(Duration::MAX)
                .max(Duration::from_nanos(1)),
        )
    }

    fn scroll(&mut self, scroll: TextScroll, elapsed: &mut f64, natural: f32, width: f32) -> f32 {
        let overflow = natural - width;
        let (mode, speed, duration_ms, delay_ms, end_delay_ms, gap) = match scroll {
            TextScroll::Progress(binding) => {
                self.watch(binding, overflow, 0. ..1.);
                return binding.sample(self.now) * overflow;
            }
            TextScroll::Auto {
                mode,
                speed,
                duration_ms,
                delay_ms,
                end_delay_ms,
                gap,
            } => (mode, speed, duration_ms, delay_ms, end_delay_ms, gap),
        };
        let distance = if mode == ScrollMode::Loop {
            natural + gap
        } else {
            overflow
        };
        let travel = duration_ms.map_or_else(
            || f64::from(distance) / f64::from(speed),
            |ms| f64::from(ms) / 1000.,
        );
        let delay = f64::from(delay_ms) / 1000.;
        let hold = f64::from(end_delay_ms) / 1000.;
        // 一次只走到末尾；循环走过全文与间隔；往返在两端分别停留。
        match mode {
            ScrollMode::Loop => *elapsed %= delay + travel,
            ScrollMode::Bounce => *elapsed %= delay + 2. * travel + hold,
            ScrollMode::Once => {}
        }
        let t = *elapsed - delay;
        if t < 0. {
            self.wait_until(self.after(-t));
            return 0.;
        }
        let reverse = t >= travel;
        if reverse {
            if mode != ScrollMode::Bounce {
                return distance;
            }
            if t < travel + hold {
                self.wait_until(self.after(travel + hold - t));
                return distance;
            }
        }
        let t = if reverse { t - travel - hold } else { t };
        let p = (t / travel).clamp(0., 1.) as f32;
        let offset = distance * if reverse { 1. - p } else { p };
        // 两份文字都不在视口内时，直接睡到下一份的起点入场；空白期间保持同一绘制位置。
        if mode == ScrollMode::Loop && offset >= natural && offset < distance - width {
            let enter = travel * f64::from(distance - width) / f64::from(distance);
            if enter > t {
                self.wait_until(self.after(enter - t));
                return natural;
            }
        }
        self.move_until(
            self.after(travel * 0.25 / f64::from(distance)),
            self.after(travel - t),
        );
        offset
    }
}

impl Paint {
    pub(super) fn binding(&self) -> Option<ProgressBinding> {
        match self {
            Paint::Progress(p) => p.binding,
            Paint::ProgressBar(b) => b.progress.binding,
            Paint::Ring(r) => r.binding,
            Paint::Series(s) => s.binding,
            _ => None,
        }
    }
}

impl Track {
    // 停留和循环空白期间可能整段没有帧。以真正隐藏、熄屏或下一次采样为界，
    // 只结算上次可见以来的时间；连续隐藏和重提交不能重复计算。
    pub(super) fn finish_visible_interval(&mut self, now: Duration) {
        if let Some(since) = self.scroll_since.take() {
            self.scroll_phase += now.saturating_sub(since).as_secs_f64();
        }
    }

    pub(super) fn timed(&self) -> bool {
        match &self.item.paint {
            Paint::Text(run) => {
                run.text.scroll.is_some() || run.text.spans.iter().any(|s| s.progress.is_some())
            }
            p => p.binding().is_some(),
        }
    }

    pub(super) fn sync_scroll(&mut self, next: &Paint) {
        // 字号、颜色、外框和片段进度的变化都不重播开头停留。
        let reset = match (&self.item.paint, next) {
            (Paint::Text(a), Paint::Text(b)) => {
                a.text.content != b.text.content || a.text.scroll != b.text.scroll
            }
            (Paint::Text(_), _) | (_, Paint::Text(_)) => true,
            _ => false,
        };
        if reset {
            self.scroll_phase = 0.;
            self.scroll_since = None;
            self.text_offset = None;
        }
    }

    pub(super) fn sample_time(
        &mut self,
        time: &mut Sampling,
        theme: Option<&super::Theme>,
    ) -> bool {
        self.finish_visible_interval(time.now);
        let width = self.item.rect.width;
        let Paint::Text(run) = &self.item.paint else {
            let (color, distance) = match &self.item.paint {
                Paint::Ring(r) => (
                    r.color,
                    width.min(self.item.rect.height)
                        * std::f32::consts::PI
                        * if r.gauge { 0.75 } else { 1. },
                ),
                Paint::Progress(p) => (p.color, width),
                Paint::ProgressBar(b) => (b.progress.color, width),
                Paint::Series(s) => (s.color, width),
                _ => return false,
            };
            let start = if super::fill_visible(
                &self.item,
                color.unwrap_or(self.item.accent),
                theme,
                &mut self.ink_visible,
            ) {
                0.
            } else if let Some(buffer) = self.buffer
                && buffer.value < 1.
                && let Some(surface) = theme.and_then(|t| t.controls.progress.buffer.as_ref())
                && super::surface_visible(surface, self.item.rect, theme, &mut self.buffer_visible)
            {
                // 缓冲默认沿用前景。仅缓冲可见时，进度超过缓冲弹簧的当前端点才改变绘制长度。
                buffer.value.max(0.)
            } else {
                return false;
            };
            return self
                .item
                .paint
                .binding()
                .is_some_and(|b| time.watch(b, distance, start..1.));
        };
        let text = &run.text;
        let base = text.style.color(text.color).resolve(theme, Usage::Text);
        // 普通滚动文字没有进度片段，逐帧只需解析正文前景。
        let fill = if text.spans.is_empty() {
            base
        } else {
            text.fill_color
                .unwrap_or(self.item.accent)
                .resolve(theme, Usage::Text)
        };
        let span_color =
            |span: &TextSpan| span.color.map_or(base, |c| c.resolve(theme, Usage::Text));
        let last = self.text_offset;
        let mut wait_for_ink = false;
        self.text_offset = if let Some(scroll) = text.scroll
            && !time.reduced
            && run.natural_width > width
            && width > 0.
        {
            let visible = run.has_plain_text && base.a > 0
                || text.spans.iter().any(|span| {
                    let ink = span_color(span);
                    let p = span.progress.map_or(0., |b| b.sample(time.now));
                    p > 0. && fill.a > 0
                        || ink.a > 0
                            && (span.highlight
                                || p == 0.
                                || text.reveal == TextReveal::Sweep && p < 1.)
                });
            // 全行透明时保留整行排版，避免回退省略号；下一次显色不补算不可见时长。
            if visible {
                if matches!(scroll, TextScroll::Auto { .. }) {
                    self.scroll_since = Some(time.now);
                }
                Some(time.scroll(scroll, &mut self.scroll_phase, run.natural_width, width))
            } else {
                // 绑定定位与墨迹可见性独立。视口还会移动时，首次显色也可能让滚动恢复。
                match scroll {
                    TextScroll::Progress(b) => {
                        wait_for_ink = b.deadline(1.).is_some_and(|at| at > time.now);
                        Some(b.sample(time.now) * (run.natural_width - width))
                    }
                    TextScroll::Auto { .. } => {
                        wait_for_ink = true;
                        Some(last.unwrap_or(0.))
                    }
                }
            }
        } else {
            None
        };
        let mut dirty = self.text_offset != last;
        let mut sample = |span: &TextSpan, runs: &[SpanRun]| {
            let Some(b) = span.progress else { return false };
            let ink = span_color(span);
            // 填色前后完全相同，或两端都透明时，没有可见边界需要推进。
            if ink == fill || ink.a == 0 && fill.a == 0 {
                return false;
            }
            if wait_for_ink && fill.a > 0 {
                return time.step(b);
            }
            let step = text.reveal == TextReveal::Step;
            // 只看当前排版真正露出的片段。循环时第二份文字也可能已经进入视口。
            if let Some(offset) = self.text_offset
                && !runs.is_empty()
            {
                let mut changed = time.watch_viewport(b, step, runs, offset, width);
                if let Some(TextScroll::Auto {
                    mode: ScrollMode::Loop,
                    gap,
                    ..
                }) = text.scroll
                    && offset + width > run.natural_width + gap
                {
                    changed |= time.watch_viewport(
                        b,
                        step,
                        runs,
                        offset - (run.natural_width + gap),
                        width,
                    );
                }
                return changed;
            }
            if step {
                time.step(b)
            } else {
                let distance = if runs.is_empty() {
                    run.natural_width.max(width)
                } else {
                    runs.iter().map(|r| r.width).sum()
                };
                time.watch(b, distance, 0. ..1.)
            }
        };
        let bounds = if self.text_offset.is_some() {
            &run.full_spans
        } else {
            &run.spans
        };
        if let Some(bounds) = bounds {
            for runs in bounds.chunk_by(|a, b| a.span == b.span) {
                dirty |= sample(&text.spans[runs[0].span], runs);
            }
        } else {
            for span in &*text.spans {
                dirty |= sample(span, &[]);
            }
        }
        dirty
    }
}
