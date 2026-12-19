use super::*;
use crate::{
    layout::{NodeId, Paint, Primitive, Slot, ViewPath},
    view::{CanvasOp, Color},
};
use std::mem::size_of_val;

pub(crate) struct PendingAlert {
    pub id: AlertId,
    pub channel: Arc<str>,
    pub serial: u64,
    pub ink: Vec<Primitive>,
    pub accent: Option<Color>,
    image_bytes: usize,
}

fn canvas_bytes(ops: &[CanvasOp]) -> usize {
    size_of_val(ops)
        + ops
            .iter()
            .map(|op| match op {
                CanvasOp::Path { points, .. } => size_of_val(&**points),
                CanvasOp::Clip { ops, .. } => canvas_bytes(ops),
                _ => 0,
            })
            .sum::<usize>()
}

impl Alert {
    pub(super) fn remember(
        &self,
        layout: Arc<Layout>,
        serial: u64,
        at: Duration,
        inbox: &mut VecDeque<PendingAlert>,
    ) {
        const LIMIT: usize = 32;
        const IMAGE_LIMIT: usize = 32 * 1024 * 1024;
        // 另给每条的文字和矢量数据 1 MiB；画布可包含任意长度的路径。
        let mut room = IMAGE_LIMIT / LIMIT;
        let mut ink = Vec::new();
        let mut image_bytes = 0;
        let mut labels = std::collections::HashMap::new();
        for p in &layout.primitives {
            if p.opacity > 0.
                && matches!(&p.paint, Paint::Text(t) if !t.text.content.trim().is_empty())
            {
                *labels.entry(p.parent_button.as_ref()).or_insert(0) += 1;
            }
        }
        for p in &layout.primitives {
            if room < size_of::<Primitive>() {
                break;
            }
            // 有正文时省去单一动作的文案和图标，保留含多段内容的可点击消息行。
            if p.opacity <= 0.
                || p.path.slot == Slot::Background
                || matches!(p.paint, Paint::Button(_) | Paint::ScrollText(_))
                || p.parent_button.is_some()
                    && labels.contains_key(&None)
                    && labels.get(&p.parent_button.as_ref()).copied().unwrap_or(0) < 2
            {
                continue;
            }
            // 待阅保留到期读数。再次打开不会按新的帧时间推进，也不重播滚动。
            let mut p = p.clone();
            let freeze = |value: &mut f32, binding: &mut Option<crate::clock::ProgressBinding>| {
                if let Some(b) = binding.take() {
                    *value = b.sample(at);
                }
            };
            match &mut p.paint {
                Paint::Text(t) => {
                    t.cells = Arc::default();
                    t.spans = None;
                    t.full_spans = None;
                    t.text.transition = None;
                    t.text.scroll = None;
                    // 排版中省略的原文可能远大于展示区域，不保留整段缓冲。
                    let s = &t.text.content;
                    if s.len() > 4096 {
                        t.text.content = format!(
                            "{}…{}",
                            &s[..s.floor_char_boundary(2048)],
                            &s[s.ceil_char_boundary(s.len() - 2048)..]
                        )
                        .into();
                        t.text.spans = Arc::default();
                    } else if t.text.spans.iter().any(|s| s.progress.is_some()) {
                        for span in Arc::make_mut(&mut t.text.spans) {
                            span.progress = span
                                .progress
                                .map(|b| crate::clock::ProgressBinding::fixed(b.sample(at)));
                        }
                    }
                }
                Paint::Progress(p) => freeze(&mut p.value, &mut p.binding),
                Paint::ProgressBar(b) => freeze(&mut b.progress.value, &mut b.progress.binding),
                Paint::Ring(r) => freeze(&mut r.value, &mut r.binding),
                Paint::Series(s) => freeze(&mut s.progress, &mut s.binding),
                Paint::Image(image, _) => {
                    if image.bgra.len() > IMAGE_LIMIT - image_bytes {
                        continue;
                    }
                    image_bytes += image.bgra.len();
                }
                Paint::Slider(v) => p.paint = Paint::Progress(*v),
                Paint::Toggle(t) => t.interactive = false,
                Paint::Choice(c) => c.disabled = true,
                Paint::Canvas(c) => c.hover = false,
                _ => {}
            }
            let data = size_of::<Primitive>()
                + match &p.paint {
                    Paint::Text(t) => t.text.content.len() + size_of_val(&*t.text.spans),
                    Paint::Choice(c) => c.label.len(),
                    Paint::Canvas(c) => canvas_bytes(&c.ops),
                    Paint::Series(s) => size_of_val(&*s.samples),
                    _ => 0,
                };
            if data > room {
                continue;
            }
            room -= data;
            // 只保留墨迹，插件 Key 与交互路径不进入待阅。
            p.path = ViewPath {
                slot: Slot::Bottom,
                children: [ink.len()].into(),
                generation: serial,
            };
            p.id = NodeId::Path(p.path.clone());
            p.parent_button = None;
            ink.push(p);
        }
        if ink.is_empty() {
            return;
        }
        let mut bytes = inbox.iter().map(|p| p.image_bytes).sum::<usize>() + image_bytes;
        while inbox.len() >= LIMIT || bytes > IMAGE_LIMIT {
            bytes -= inbox
                .pop_back()
                .expect("超出待阅容量时存在旧条目")
                .image_bytes;
        }
        inbox.push_front(PendingAlert {
            id: self.snapshot.id.clone(),
            channel: self.channel.clone(),
            serial,
            ink,
            accent: self.snapshot.accent,
            image_bytes,
        });
    }
}

impl Arbiter {
    // 仅实际出过墨迹的展开体可待阅。排队、零时长、同批次被替换的快照都不会通过。
    pub(crate) fn record_alert_frame(
        &mut self,
        layout: &Arc<Layout>,
        visible: impl FnOnce() -> bool,
    ) -> Option<Arc<str>> {
        if let Some(Owner::Alert(id)) = &self.decision.expanded
            && let Some(a) = self.alerts.iter_mut().find(|a| a.snapshot.id == *id)
            && !a.shown.as_ref().is_some_and(|old| Arc::ptr_eq(old, layout))
            && !a.handled
            && !id.id.starts_with(PREVIEW_ALERT_PREFIX)
            && visible()
        {
            // 宿主只需要首次呈现回执，重排、抢占后恢复都不重复报告。
            if a.shown.replace(layout.clone()).is_none() && id.plugin.as_ref() == HOST_ALERT_CHANNEL
            {
                return Some(id.id.clone());
            }
        }
        None
    }

    pub(crate) fn mark_adjusted(&mut self, owner: &Owner) {
        if let Owner::Alert(id) = owner
            && let Some(a) = self.alerts.iter_mut().find(|a| a.snapshot.id == *id)
        {
            a.handled = true;
            a.shown = None;
        }
    }

    pub(crate) fn open_inbox(&mut self, now: Duration) {
        if self.allows_anchor_click() && !self.inbox.is_empty() {
            self.user_expanded = Some(Owner::Inbox);
            self.reconcile(now);
        }
    }
}
