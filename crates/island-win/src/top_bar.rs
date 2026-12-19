//! 外部桌面顶栏（MyDockFinder、Cairo Desktop 及 Qt/Tauri/Electron 等置顶状态栏）探测与交互礼让。
use crate::native::Desktop;
use std::mem::size_of;
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
    UI::WindowsAndMessaging::{
        GW_HWNDNEXT, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetTopWindow, GetWindow,
        GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        WINDOWINFO, WS_CAPTION, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        WS_EX_TRANSPARENT,
    },
};

const fn utf16<const N: usize>(ascii: &[u8; N]) -> [u16; N] {
    let mut out = [0; N];
    let mut i = 0;
    while i < N {
        out[i] = ascii[i] as u16;
        i += 1;
    }
    out
}

const SHELL_TRAY: [u16; 13] = utf16(b"Shell_TrayWnd");
const SHELL_SECONDARY_TRAY: [u16; 22] = utf16(b"Shell_SecondaryTrayWnd");

fn is_system_taskbar(hwnd: HWND) -> bool {
    let mut buf = [0u16; 32];
    // SAFETY: GetClassNameW only reads USER32's class table into our sized stack buffer.
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    let name = &buf[..len];
    name == SHELL_TRAY.as_slice() || name == SHELL_SECONDARY_TRAY.as_slice()
}

fn is_top_bar_ex(ex: u32) -> bool {
    (ex & (WS_EX_TOPMOST.0 | WS_EX_TRANSPARENT.0)) == WS_EX_TOPMOST.0
        && (ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0)) != 0
}

fn is_top_bar_style(hwnd: HWND, ex: u32) -> bool {
    // SAFETY: GetWindowLongPtrW 仅只读查询 USER32 窗口基本样式位。
    is_top_bar_ex(ex)
        && (unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32) & WS_CAPTION.0 != WS_CAPTION.0
        && !is_system_taskbar(hwnd)
}

pub(crate) fn is_top_bar_window(hwnd: HWND, info: WINDOWINFO) -> bool {
    is_top_bar_ex(info.dwExStyle.0)
        && !info.dwStyle.contains(WS_CAPTION)
        && !is_system_taskbar(hwnd)
}

fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: GetWindowThreadProcessId reads USER32's handle table into our stack u32.
    if unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) } == 0 {
        0
    } else {
        pid
    }
}

fn uncloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: DwmGetWindowAttribute writes only into our sized stack u32 without messaging the owner.
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked == 0
    }
}

/// 钩子线程快速初筛：仅使用只读 USER32 表查询，不打开进程句柄。
pub(crate) fn is_show_candidate(hwnd: HWND) -> bool {
    let mut r = RECT::default();
    // SAFETY: GetWindowLongPtrW / GetWindowRect 仅只读查询 USER32 窗口表，不发送同步消息。
    let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    is_top_bar_ex(ex)
        && unsafe { GetWindowRect(hwnd, &mut r) }.is_ok()
        && r.right - r.left >= 640
        && (16..=240).contains(&(r.bottom - r.top))
        && is_top_bar_style(hwnd, ex)
}

pub(crate) fn windows(desktop: &Desktop) -> Vec<(HWND, RECT)> {
    windows_excluding(std::process::id(), |r| desktop.matches_top_bar(r))
}

fn windows_excluding(
    excluded_pid: u32,
    matches_monitor: impl Fn(RECT) -> bool,
) -> Vec<(HWND, RECT)> {
    let mut bars = Vec::new();
    // SAFETY: 只遍历 USER32 顶层句柄链表并读取窗口元数据，不向外部窗口发送同步消息。
    let top = unsafe { GetTopWindow(None) }.ok();
    let next = |&hwnd: &HWND| unsafe { GetWindow(hwnd, GW_HWNDNEXT) }.ok();
    for hwnd in std::iter::successors(top, next).take(u16::MAX as usize) {
        let mut r = RECT::default();
        // SAFETY: IsWindowVisible / IsIconic / GetWindowRect / GetWindowLongPtrW 仅只读查询 USER32 窗口表。
        if !unsafe { IsWindowVisible(hwnd) }.as_bool()
            || unsafe { IsIconic(hwnd) }.as_bool()
            || unsafe { GetWindowRect(hwnd, &mut r) }.is_err()
            || !matches_monitor(r)
        {
            continue;
        }
        let pid = window_pid(hwnd);
        let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        if pid != 0 && pid != excluded_pid && is_top_bar_style(hwnd, ex) && uncloaked(hwnd) {
            bars.push((hwnd, r));
        }
    }
    bars
}

/// 顶栏进程持有前台焦点或展开下拉菜单/控制面板时暂不抢回置顶，避免点击互抢闪烁。
pub(crate) fn is_interacting(bars: &[(HWND, RECT)]) -> bool {
    if bars.is_empty() {
        return false;
    }
    let fg = crate::keyboard::foreground_window();
    let fg_pid = if fg.is_invalid() { 0 } else { window_pid(fg) };
    if fg_pid != 0 && bars.iter().any(|&(b, _)| window_pid(b) == fg_pid) {
        return true;
    }
    // SAFETY: 只遍历 USER32 顶层句柄链表并读取窗口样式属性，不向目标窗口发送同步消息。
    let top = unsafe { GetTopWindow(None) }.ok();
    let next = |&hwnd: &HWND| unsafe { GetWindow(hwnd, GW_HWNDNEXT) }.ok();
    std::iter::successors(top, next)
        .take(u16::MAX as usize)
        .any(|hwnd| {
            let mut r = RECT::default();
            // SAFETY: IsWindowVisible / IsIconic / GetWindowLongPtrW / GetWindowRect 仅只读查询 USER32 窗口表。
            if bars.iter().any(|&(b, _)| b == hwnd)
                || !unsafe { IsWindowVisible(hwnd) }.as_bool()
                || unsafe { IsIconic(hwnd) }.as_bool()
            {
                return false;
            }
            let pid = window_pid(hwnd);
            let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
            pid != 0
                && (ex & (WS_EX_TOPMOST.0 | WS_EX_TRANSPARENT.0)) == WS_EX_TOPMOST.0
                && unsafe { GetWindowRect(hwnd, &mut r) }.is_ok()
                && r.right - r.left > 16
                && r.bottom - r.top > 16
                && bars.iter().any(|&(bar, b)| {
                    r.top >= b.top
                        && r.top <= b.bottom + 48
                        && r.bottom > b.bottom
                        && window_pid(bar) == pid
                })
                && uncloaked(hwnd)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Error, keyboard,
        native::{Display, Window, init_desktop},
    };
    use windows::{
        Win32::{
            Foundation::GENERIC_ALL,
            System::{
                StationsAndDesktops::{CreateDesktopW, GetThreadDesktop, HDESK, SetThreadDesktop},
                Threading::GetCurrentThreadId,
            },
            UI::WindowsAndMessaging::{
                GWL_EXSTYLE, GWL_STYLE, HWND_NOTOPMOST, SW_MINIMIZE, SWP_NOACTIVATE, SWP_NOMOVE,
                SWP_NOSIZE, SetWindowLongPtrW, SetWindowPos, ShowWindow, WINDOW_EX_STYLE,
                WS_EX_LAYERED, WS_OVERLAPPEDWINDOW,
            },
        },
        core::{HSTRING, Owned, w},
    };

    struct DesktopScope {
        original: HDESK,
        _created: Owned<HDESK>,
    }

    impl DesktopScope {
        fn enter(tag: &str) -> Result<Self, Error> {
            // SAFETY: 新建隔离桌面不切换到物理显示器；Drop 在窗口销毁后切回原桌面再关闭句柄。
            unsafe {
                let id = GetCurrentThreadId();
                let original = GetThreadDesktop(id)?;
                let name = HSTRING::from(format!("Island-{tag}-{}-{id}", std::process::id()));
                let created = Owned::new(CreateDesktopW(
                    &name,
                    windows::core::PCWSTR::null(),
                    None,
                    Default::default(),
                    GENERIC_ALL.0,
                    None,
                )?);
                SetThreadDesktop(*created)?;
                Ok(Self {
                    original,
                    _created: created,
                })
            }
        }
    }

    impl Drop for DesktopScope {
        fn drop(&mut self) {
            // SAFETY: 所有窗口已按逆序销毁，切回原桌面后 Owned<HDESK> 即可立即关闭。
            unsafe {
                let _ = SetThreadDesktop(self.original);
            }
        }
    }

    #[test]
    fn matches_framework_top_bars_and_yields_only_for_active_popups() -> Result<(), Error> {
        std::thread::spawn(|| -> Result<(), Error> {
            let _desktop = DesktopScope::enter("topbar")?;
            let _apartment = init_desktop()?;
            let screen = Display {
                rect: RECT {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1080,
                },
                work: RECT {
                    left: 0,
                    top: 48,
                    right: 1920,
                    bottom: 1040,
                },
                scale: 1.0,
                hz: 60,
            };
            let desktop = Desktop::new(vec![(1, screen)]);
            let bar_rect = RECT {
                left: 12,
                top: 6,
                right: 1908,
                bottom: 42,
            };
            let bar = Window::new(w!("Generic bar"), WINDOW_EX_STYLE(0), bar_rect)?;
            bar.show()?;
            let click_through =
                Window::new(w!("Overlay"), WS_EX_LAYERED | WS_EX_TRANSPARENT, bar_rect)?;
            click_through.show()?;
            let meeting_bar = Window::new(
                w!("Meeting share bar"),
                WINDOW_EX_STYLE(0),
                RECT {
                    left: 570,
                    top: 0,
                    right: 1350,
                    bottom: 44,
                },
            )?;
            meeting_bar.show()?;
            let bottom_bar = Window::new(
                w!("Bottom bar"),
                WINDOW_EX_STYLE(0),
                RECT {
                    left: 0,
                    top: 1040,
                    right: 1920,
                    bottom: 1080,
                },
            )?;
            bottom_bar.show()?;
            // SAFETY: 清除底栏的 WS_EX_NOACTIVATE（模拟 Zebar/Seelen 默认底栏），验证不会误触发持续礼让。
            unsafe {
                let ex =
                    GetWindowLongPtrW(bottom_bar.0, GWL_EXSTYLE) & !(WS_EX_NOACTIVATE.0 as isize);
                SetWindowLongPtrW(bottom_bar.0, GWL_EXSTYLE, ex);
            }
            let framed = Window::new(w!("Framed"), WINDOW_EX_STYLE(0), bar_rect)?;
            framed.show()?;
            // SAFETY: 为测试窗口加上 WS_CAPTION，验证带标准标题栏的普通窗口不会被误判为顶栏。
            unsafe {
                let st = GetWindowLongPtrW(framed.0, GWL_STYLE) | (WS_OVERLAPPEDWINDOW.0 as isize);
                SetWindowLongPtrW(framed.0, GWL_STYLE, st);
            }
            assert!(windows(&desktop).is_empty());
            assert_eq!(
                windows_excluding(0, |r| desktop.matches_top_bar(r)),
                vec![(bar.0, bar_rect)]
            );

            // Bottom dock and distant WS_EX_NOACTIVATE desktop widget do not stall Z-order recovery.
            let widget = Window::new(
                w!("Desktop widget"),
                WINDOW_EX_STYLE(0),
                RECT {
                    left: 80,
                    top: 160,
                    right: 320,
                    bottom: 280,
                },
            )?;
            widget.show()?;
            let bars = [(bar.0, bar_rect)];
            let external = HWND(std::ptr::without_provenance_mut(0xDEAD));
            keyboard::tests::FOREGROUND.set(Some(external));
            assert!(!is_interacting(&bars));

            keyboard::tests::FOREGROUND.set(Some(bar.0));
            assert!(is_interacting(&bars));

            // Dropdown menu attached below the top bar yields even with WS_EX_NOACTIVATE (e.g. WPF Popup).
            keyboard::tests::FOREGROUND.set(Some(external));
            let dropdown = Window::new(
                w!("Dropdown"),
                WINDOW_EX_STYLE(0),
                RECT {
                    left: 100,
                    top: 42,
                    right: 320,
                    bottom: 260,
                },
            )?;
            dropdown.show()?;
            assert!(is_interacting(&bars));
            // SAFETY: 最小化或隐藏菜单后不再阻塞恢复。
            unsafe {
                let _ = ShowWindow(dropdown.0, SW_MINIMIZE);
            }
            assert!(!is_interacting(&bars));
            dropdown.visible(false);

            // Non-topmost background settings window does not block Z-order recovery.
            let settings = Window::new(
                w!("Settings"),
                WINDOW_EX_STYLE(0),
                RECT {
                    left: 200,
                    top: 200,
                    right: 600,
                    bottom: 500,
                },
            )?;
            settings.show()?;
            // SAFETY: 清除 WS_EX_NOACTIVATE 并降为非置顶，模拟普通后台设置窗口。
            unsafe {
                let ex =
                    GetWindowLongPtrW(settings.0, GWL_EXSTYLE) & !(WS_EX_NOACTIVATE.0 as isize);
                SetWindowLongPtrW(settings.0, GWL_EXSTYLE, ex);
                SetWindowPos(
                    settings.0,
                    Some(HWND_NOTOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE,
                )?;
            }
            assert!(!is_interacting(&bars));
            keyboard::tests::FOREGROUND.set(None);
            Ok(())
        })
        .join()
        .unwrap()
    }
}
