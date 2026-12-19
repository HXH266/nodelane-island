//! 单步读取窗口顶部的容器和标签栏；不进入网页文档，不按窗口标题或进程匹配。
use super::{CHANGED, Mailbox, Source, intersection};
use crate::taskbar::Changed;
use std::{
    sync::{
        Arc, Mutex, Weak,
        mpsc::{Receiver, SyncSender},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        System::Com::*,
        UI::{Accessibility::*, WindowsAndMessaging::PostMessageW},
    },
    core::{Interface, Result},
};

pub(super) fn container(kind: UIA_CONTROLTYPE_ID) -> bool {
    [
        UIA_PaneControlTypeId,
        UIA_GroupControlTypeId,
        UIA_CustomControlTypeId,
        UIA_TitleBarControlTypeId,
        UIA_ToolBarControlTypeId,
        UIA_WindowControlTypeId,
        UIA_TabControlTypeId,
    ]
    .contains(&kind)
}

pub(super) fn tab_close(tab: RECT, button: RECT, label: &str) -> bool {
    if intersection(tab, button) != Some(button) || tab == button {
        return false;
    }
    let width = button.right.saturating_sub(button.left);
    let height = button.bottom.saturating_sub(button.top);
    if width > height.saturating_mul(2) || height > width.saturating_mul(2) {
        return false;
    }
    let label = label.trim();
    [
        "Close",
        "Close tab",
        "CloseTab",
        "TabCloseButton",
        "关闭",
        "关闭标签页",
        "关闭选项卡",
        "關閉",
        "關閉分頁",
        "關閉索引標籤",
    ]
    .iter()
    .any(|name| label.eq_ignore_ascii_case(name))
}

/// 有些文档栏只把当前文档的关闭按钮暴露在普通分组中。
/// 按右侧内距为同排相邻的等宽分组留位，避免读取文档名或依赖悬停。
#[derive(Default)]
pub(super) struct DocumentRow {
    groups: Vec<RECT>,
    sample: Option<(RECT, RECT)>,
}

impl DocumentRow {
    pub(super) fn group(&mut self, band: RECT, r: RECT, button: Option<RECT>) {
        let h = r.bottom.saturating_sub(r.top);
        let w = r.right.saturating_sub(r.left);
        if !(18..=128).contains(&h)
            || !(2 * h..=12 * h).contains(&w)
            || !(0..=h / 2).contains(&r.top.saturating_sub(band.top))
            || intersection(band, r) != Some(r)
        {
            return;
        }
        self.groups.push(r);
        let Some(b) = button.filter(|&b| intersection(r, b) == Some(b)) else {
            return;
        };
        let size = b.right - b.left;
        if (h / 4..=h / 2).contains(&size)
            && (b.bottom - b.top - size).abs() <= 2
            && r.right - b.right <= h / 2
            && ((b.top - r.top) - (r.bottom - b.bottom)).abs() <= h / 5
        {
            self.sample = Some((r, b));
        }
    }
    pub(super) fn collect(&mut self, out: &mut Vec<RECT>) -> bool {
        let Some((tab, b)) = self.sample else {
            return false;
        };
        self.groups.retain(|t| {
            t.top == tab.top
                && t.bottom == tab.bottom
                && ((t.right - t.left) - (tab.right - tab.left)).abs() <= 2
        });
        self.groups.sort_unstable_by_key(|r| r.left);
        let Some(i) = self.groups.iter().position(|&t| t == tab) else {
            return false;
        };
        let mut start = i;
        let mut end = i + 1;
        while start > 0
            && self.groups[start]
                .left
                .abs_diff(self.groups[start - 1].right)
                <= 2
        {
            start -= 1;
        }
        while end < self.groups.len()
            && self.groups[end].left.abs_diff(self.groups[end - 1].right) <= 2
        {
            end += 1;
        }
        for t in &self.groups[start..end] {
            let right = t.right - (tab.right - b.right);
            out.push(RECT {
                left: right - (b.right - b.left),
                right,
                ..b
            });
        }
        true
    }
}

struct Scan<'a> {
    walker: &'a IUIAutomationTreeWalker,
    cache: &'a IUIAutomationCacheRequest,
    band: RECT,
    remaining: usize,
    deadline: Instant,
    strip: Option<IUIAutomationElement>,
    buttons: Vec<RECT>,
}

impl Scan<'_> {
    fn children(
        &mut self,
        parent: &IUIAutomationElement,
        depth: u8,
        tab: Option<RECT>,
    ) -> Option<RECT> {
        if depth == 0 {
            return None;
        }
        let mut previous: Option<IUIAutomationElement> = None;
        let mut row = DocumentRow::default();
        let mut direct = None;
        // SAFETY: 逐个读取当前 MTA 的元素；只有标签内的按钮才读标识和名称。
        unsafe {
            while self.remaining > 0 && Instant::now() < self.deadline {
                self.remaining -= 1;
                let next = if let Some(prev) = &previous {
                    self.walker
                        .GetNextSiblingElementBuildCache(prev, self.cache)
                } else {
                    self.walker
                        .GetFirstChildElementBuildCache(parent, self.cache)
                };
                let Ok(node) = next else {
                    break;
                };
                let node = &*previous.insert(node);
                let (Ok(kind), Ok(bounds)) =
                    (node.CachedControlType(), node.CachedBoundingRectangle())
                else {
                    continue;
                };
                if node.CachedIsOffscreen().is_ok_and(|v| v.as_bool())
                    || (bounds != RECT::default() && intersection(self.band, bounds).is_none())
                {
                    continue;
                }
                if kind == UIA_TabItemControlTypeId && intersection(self.band, bounds).is_some() {
                    self.children(node, depth - 1, Some(bounds));
                } else if kind == UIA_ButtonControlTypeId {
                    direct = Some(bounds);
                    if let Some(tab) = tab
                        && intersection(self.band, bounds) == Some(bounds)
                        && (node
                            .CurrentAutomationId()
                            .is_ok_and(|id| tab_close(tab, bounds, &id.to_string()))
                            || node
                                .CurrentName()
                                .is_ok_and(|name| tab_close(tab, bounds, &name.to_string())))
                    {
                        self.buttons.push(bounds);
                    }
                } else if container(kind) {
                    if kind == UIA_TabControlTypeId {
                        self.strip.get_or_insert_with(|| node.clone());
                    }
                    let child = self.children(node, depth - 1, tab);
                    if tab.is_none() && kind == UIA_GroupControlTypeId {
                        row.group(self.band, bounds, child);
                    }
                }
            }
        }
        if row.collect(&mut self.buttons) {
            self.strip.get_or_insert_with(|| parent.clone());
        }
        direct
    }
}

pub(super) fn watch(
    mailbox: Arc<Mutex<Mailbox>>,
    wake: Weak<SyncSender<()>>,
    rx: Receiver<()>,
    target: HWND,
) -> Result<()> {
    // SAFETY: 订阅与释放均在此 MTA 内完成；回调只唤醒容量为一的通道。
    unsafe {
        let uia: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        uia.SetConnectionTimeout(300)?;
        uia.SetTransactionTimeout(200)?;
        let walker = uia.RawViewWalker()?;
        let cache = uia.CreateCacheRequest()?;
        for id in [
            UIA_ControlTypePropertyId,
            UIA_BoundingRectanglePropertyId,
            UIA_IsOffscreenPropertyId,
        ] {
            cache.AddProperty(id)?;
        }
        let structure: IUIAutomationStructureChangedEventHandler = Changed(wake.clone()).into();
        let property: IUIAutomationPropertyChangedEventHandler = structure.cast()?;
        let remove = |strip: &IUIAutomationElement| {
            let _ = uia.RemoveStructureChangedEventHandler(strip, &structure);
            let _ = uia.RemovePropertyChangedEventHandler(strip, &property);
        };
        let mut subscribed: Vec<((usize, u32), IUIAutomationElement)> = Vec::new();
        let mut rechecked = None;
        while rx.recv().is_ok() {
            // 仅事件到达后在工作线程合并 100 ms 内的变更，避免拖动窗口或标签时连续遍历。
            // 通道容量为一；读取最新快照前最多再消费一次，不因事件持续到达而饿死。
            std::thread::sleep(Duration::from_millis(100));
            let _ = rx.try_recv();
            let (generation, sources) = {
                let state = mailbox.lock().unwrap_or_else(|e| e.into_inner());
                (state.generation, state.sources.clone())
            };
            subscribed.retain(|(owner, strip)| {
                if sources.iter().any(|s| (s.hwnd, s.pid) == *owner) {
                    return true;
                }
                remove(strip);
                false
            });
            for source in sources {
                if mailbox.lock().unwrap_or_else(|e| e.into_inner()).generation != generation {
                    break;
                }
                if Source::lookup(source.hwnd) != Some(source) {
                    continue;
                }
                let hwnd = HWND(source.hwnd as *mut _);
                let mut band = source.window;
                band.bottom = band.bottom.min(band.top.saturating_add(256));
                let mut scan = Scan {
                    walker: &walker,
                    cache: &cache,
                    band,
                    remaining: 384,
                    deadline: Instant::now() + Duration::from_millis(500),
                    strip: None,
                    buttons: Vec::new(),
                };
                let Ok(root) = uia.ElementFromHandle(hwnd) else {
                    continue;
                };
                scan.children(&root, 12, None);
                // 超时或预算用尽不代表已确认标签消失。
                if scan.buttons.is_empty()
                    && (scan.remaining == 0 || Instant::now() >= scan.deadline)
                {
                    continue;
                }
                if mailbox.lock().unwrap_or_else(|e| e.into_inner()).generation != generation {
                    continue;
                }
                let owner = (source.hwnd, source.pid);
                let slot = subscribed.iter().position(|(s, _)| *s == owner);
                let same = slot
                    .map(|i| &subscribed[i].1)
                    .zip(scan.strip.as_ref())
                    .is_some_and(|(a, b)| uia.CompareElements(a, b).is_ok_and(|v| v.as_bool()));
                if !same {
                    if let Some(i) = slot {
                        remove(&subscribed.swap_remove(i).1);
                    }
                    if let Some(strip) = scan.strip {
                        let changes = uia.AddStructureChangedEventHandler(
                            &strip,
                            TreeScope_Subtree,
                            None,
                            &structure,
                        );
                        let geometry = uia.AddPropertyChangedEventHandlerNativeArray(
                            &strip,
                            TreeScope_Subtree,
                            None,
                            &property,
                            &[UIA_BoundingRectanglePropertyId, UIA_IsOffscreenPropertyId],
                        );
                        if changes.is_ok() || geometry.is_ok() {
                            subscribed.push((owner, strip));
                            // 首次订阅后复核，覆盖遍历到订阅之间关闭标签的竞态。
                            // 部分提供程序每次返回新的元素身份；同一代最多主动复核一次。
                            if rechecked != Some(generation)
                                && let Some(tx) = wake.upgrade()
                            {
                                rechecked = Some(generation);
                                let _ = tx.try_send(());
                            }
                        }
                    }
                }
                if Source::lookup(source.hwnd) == Some(source) {
                    mailbox.lock().unwrap_or_else(|e| e.into_inner()).publish(
                        generation,
                        source,
                        scan.buttons,
                        || PostMessageW(Some(target), CHANGED, WPARAM(0), LPARAM(0)).is_ok(),
                    );
                }
            }
        }
        for (_, strip) in subscribed {
            remove(&strip);
        }
    }
    Ok(())
}
