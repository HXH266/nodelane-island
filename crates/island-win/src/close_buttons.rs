//! 在前台和显示环境变化时立即提交 DWM 标题栏；标签页由独立 MTA 补充。
use crate::{monitor::external_window, native::Display};
use island_core::view::Rect;
use std::{
    sync::{
        Arc, Mutex,
        mpsc::{self, SyncSender},
    },
    thread,
};
use windows::Win32::{
    Foundation::*,
    Graphics::Dwm::{DWMWA_CAPTION_BUTTON_BOUNDS, DwmGetWindowAttribute},
    System::Com::*,
    UI::WindowsAndMessaging::*,
};

mod tabs;
#[cfg(test)]
mod tests;

pub(super) const CHANGED: u32 = WM_APP + 23;

fn intersection(a: RECT, b: RECT) -> Option<RECT> {
    let r = RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    };
    (r.left < r.right && r.top < r.bottom).then_some(r)
}

// DWM 给出整组标题栏按钮相对于窗口（含不可见边框）的边界，不能按按钮数等分。
fn caption(window: RECT, local: RECT) -> Option<RECT> {
    // 部分自绘标题栏只报告右侧锚点和高度。仅对紧贴右上角的零宽矩形，
    // 用标题栏高度估算一个关闭按钮的范围；保留原生按钮组的精确边界。
    let mut local = local;
    if local.left == local.right {
        let height = local.bottom.checked_sub(local.top)?;
        let width = window.right.checked_sub(window.left)?;
        let inset = width.checked_sub(local.right)?;
        if height <= 0 || !(0..=height).contains(&inset) || !(0..=height).contains(&local.top) {
            return None;
        }
        local.left = local.right.checked_sub(height.checked_mul(2)?)?;
        local.right = width;
        local.bottom = local.bottom.checked_add(height / 2)?;
    }
    let r = RECT {
        left: window.left.checked_add(local.left)?,
        top: window.top.checked_add(local.top)?,
        right: window.left.checked_add(local.right)?,
        bottom: window.top.checked_add(local.bottom)?,
    };
    (intersection(window, r) == Some(r)).then_some(r)
}

fn project(d: Display, origin: f32, bounds: RECT) -> Option<Rect> {
    let r = intersection(d.rect, bounds)?;
    Some(Rect::new(
        origin + (r.left - d.rect.left) as f32 / d.scale,
        (r.top - d.rect.top) as f32 / d.scale,
        (r.right - r.left) as f32 / d.scale,
        (r.bottom - r.top) as f32 / d.scale,
    ))
}

#[derive(Clone, Copy, PartialEq)]
struct Source {
    hwnd: usize,
    pid: u32,
    window: RECT,
}

impl Source {
    fn current(d: Display) -> Option<Self> {
        Self::lookup_for(d, crate::keyboard::foreground_window().0 as usize)
    }

    fn lookup(handle: usize) -> Option<Self> {
        Self::inspect(handle).map(|(source, _)| source)
    }

    fn lookup_for(d: Display, handle: usize) -> Option<Self> {
        let (source, info) = Self::inspect(handle)?;
        let hwnd = HWND(handle as *mut _);
        if d.matches_top_bar(source.window) && crate::top_bar::is_top_bar_window(hwnd, info) {
            return None;
        }
        Some(source)
    }

    fn inspect(handle: usize) -> Option<(Self, WINDOWINFO)> {
        let hwnd = HWND(handle as *mut _);
        let (pid, info) = external_window(hwnd)?;
        if info.dwExStyle.contains(WS_EX_LAYERED | WS_EX_TRANSPARENT) {
            return None;
        }
        Some((
            Self {
                hwnd: hwnd.0 as usize,
                pid,
                window: info.rcWindow,
            },
            info,
        ))
    }

    fn caption(self) -> Option<RECT> {
        let mut local = RECT::default();
        // SAFETY: DWM 只写入调用方的 RECT；窗口已销毁时丢弃结果。
        unsafe {
            DwmGetWindowAttribute(
                HWND(self.hwnd as *mut _),
                DWMWA_CAPTION_BUTTON_BOUNDS,
                (&raw mut local).cast(),
                size_of::<RECT>() as u32,
            )
            .ok()?;
        }
        caption(self.window, local)
    }
}

#[derive(Default)]
struct Mailbox {
    generation: u64,
    sources: Vec<Source>,
    ready: Vec<(Source, Vec<RECT>)>,
    posted: bool,
}

impl Mailbox {
    fn request(&mut self, sources: Vec<Source>) {
        self.generation = self.generation.wrapping_add(1);
        self.sources = sources;
        self.ready.clear();
    }

    fn clear(&mut self) -> bool {
        let active = !self.sources.is_empty() || !self.ready.is_empty();
        self.request(Vec::new());
        self.posted = false;
        active
    }

    fn publish(
        &mut self,
        generation: u64,
        source: Source,
        tabs: Vec<RECT>,
        post: impl FnOnce() -> bool,
    ) {
        if self.generation == generation && self.sources.contains(&source) {
            self.ready.retain(|(s, _)| *s != source);
            self.ready.push((source, tabs));
            self.posted = self.posted || post();
        }
    }

    fn take(&mut self) -> Vec<(Source, Vec<RECT>)> {
        self.posted = false;
        std::mem::take(&mut self.ready)
    }
}

struct Owner {
    source: Source,
    caption: Option<RECT>,
    tabs: Vec<RECT>,
}

#[derive(Default)]
pub(super) struct Watcher {
    mailbox: Arc<Mutex<Mailbox>>,
    signal: Option<Arc<SyncSender<()>>>,
    owners: Vec<Owner>,
    sent: Vec<Rect>,
}

impl Watcher {
    pub fn start(target: HWND) -> Self {
        let mut watcher = Self::default();
        let mailbox = watcher.mailbox.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let signal = Arc::new(tx);
        let wake = Arc::downgrade(&signal);
        let target = target.0 as usize;
        let worker = thread::Builder::new()
            .name("Island tab buttons".into())
            .spawn(move || {
                // SAFETY: COM 接口仅在这个 MTA 内使用并在 CoUninitialize 前释放。
                unsafe {
                    if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
                        return;
                    }
                    if let Err(error) = tabs::watch(mailbox, wake, rx, HWND(target as *mut _)) {
                        tracing::warn!(%error, "tab button detection unavailable");
                    }
                    CoUninitialize();
                }
            });
        match worker {
            Ok(_) => watcher.signal = Some(signal),
            Err(error) => tracing::warn!(%error, "tab button worker unavailable"),
        }
        watcher
    }

    // Stage 在工作区变更时清空避让快照，即使按钮投影没变也要重新提交。
    pub fn viewport_changed(&mut self) {
        self.sent.clear();
    }

    pub fn clear(&mut self) -> bool {
        let had_state = !self.owners.is_empty() || !self.sent.is_empty();
        self.owners.clear();
        self.sent.clear();
        let active = self
            .mailbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        if active {
            if let Some(signal) = &self.signal {
                let _ = signal.try_send(());
            }
            return true;
        }
        had_state
    }

    // 焦点变化只增加候选，不表示原窗口已消失。按 HWND 和 PID 分别复核。
    fn reconcile(
        &mut self,
        focus: Option<Source>,
        screen: RECT,
        lookup: impl Fn(usize) -> Option<Source>,
        caption: impl Fn(Source) -> Option<RECT>,
    ) {
        let relevant = |s: &Source| {
            intersection(screen, s.window).is_some()
                && s.window.top < screen.top.saturating_add(256)
        };
        let focus = focus.filter(relevant);
        self.owners.retain_mut(|owner| {
            let old = owner.source;
            let Some(now) = focus
                .filter(|s| s.hwnd == old.hwnd)
                .or_else(|| lookup(old.hwnd))
                .filter(relevant)
            else {
                return false;
            };
            if old.pid != now.pid {
                return false;
            }
            if old.window != now.window {
                // 平移已有按钮，在异步重测期间避免先发空快照。裁掉移出窗口的旧坐标。
                let dx = now.window.left.saturating_sub(old.window.left);
                let dy = now.window.top.saturating_sub(old.window.top);
                owner.tabs.retain_mut(|r| {
                    r.left = r.left.saturating_add(dx);
                    r.right = r.right.saturating_add(dx);
                    r.top = r.top.saturating_add(dy);
                    r.bottom = r.bottom.saturating_add(dy);
                    intersection(*r, now.window).is_some()
                });
            }
            owner.source = now;
            owner.caption = caption(now);
            true
        });
        if let Some(s) = focus {
            let entry = if let Some(i) = self.owners.iter().position(|o| o.source == s) {
                self.owners.remove(i)
            } else {
                Owner {
                    source: s,
                    caption: caption(s),
                    tabs: Vec::new(),
                }
            };
            self.owners.insert(0, entry);
        }
    }

    pub fn handles(&self) -> impl Iterator<Item = usize> + '_ {
        self.owners.iter().map(|o| o.source.hwnd)
    }

    fn accept(&mut self, source: Source, tabs: Vec<RECT>) {
        if let Some(owner) = self.owners.iter_mut().find(|o| o.source == source) {
            owner.tabs = tabs;
        }
    }

    fn buttons(&self) -> impl Iterator<Item = RECT> + Clone + '_ {
        self.owners.iter().enumerate().flat_map(move |(i, o)| {
            o.caption
                .into_iter()
                .chain(o.tabs.iter().copied())
                .filter(move |b| {
                    !self.owners[..i]
                        .iter()
                        .any(|top| intersection(top.source.window, *b) == Some(*b))
                })
        })
    }

    pub fn refresh(&mut self, d: Display) {
        self.reconcile(
            Source::current(d),
            d.rect,
            |h| Source::lookup_for(d, h),
            Source::caption,
        );
        // 全部被上层窗口盖住的标签行暂不遍历；保留缓存，露出时重新核验。
        let sources = self
            .owners
            .iter()
            .enumerate()
            .filter(|(i, o)| {
                if *i == 0 {
                    return true;
                }
                let mut band = o.source.window;
                band.bottom = band.bottom.min(band.top.saturating_add(256));
                !self.owners[..*i]
                    .iter()
                    .any(|upper| intersection(upper.source.window, band) == Some(band))
            })
            .map(|(_, o)| o.source)
            .collect();
        self.mailbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .request(sources);
        if let Some(signal) = &self.signal {
            let _ = signal.try_send(());
        }
    }

    pub fn receive(&mut self) {
        let ready = self
            .mailbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        for (source, tabs) in ready {
            if Source::lookup(source.hwnd) == Some(source) {
                self.accept(source, tabs);
            }
        }
    }

    pub fn snapshot(&mut self, d: Display, origin: f32) -> Option<Vec<Rect>> {
        let buttons = self.buttons().filter_map(|r| project(d, origin, r));
        if buttons.clone().eq(self.sent.iter().copied()) {
            return None;
        }
        let result = buttons.collect();
        self.sent = result;
        Some(self.sent.clone())
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // 不等待可能卡在第三方提供程序中的线程。撤销发布资格后才销毁目标 HWND。
        self.mailbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .request(Vec::new());
    }
}
