use super::{NotificationMenuItem, Requests, shell};
use crate::{
    Error,
    native::{Display, Window},
};
use std::{cell::Cell, num::NonZeroU16};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::Registry::*,
        UI::{
            Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
            Input::KeyboardAndMouse::*,
            Shell::{DefSubclassProc, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, w},
};

mod paint;
const WIDTH: i32 = 308;
const HEADER: i32 = 78;
const ROW: i32 = 46;
const QUICK: i32 = 70;
const PAD: i32 = 10;
const GAP: i32 = 8;

pub(super) fn high_contrast() -> bool {
    let mut hc = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as _,
        ..Default::default()
    };
    // SAFETY: 结构大小与输出缓冲区一致，查询失败则沿用系统菜单。
    unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            Some((&raw mut hc).cast()),
            Default::default(),
        )
        .is_err()
            || hc.dwFlags.contains(HCF_HIGHCONTRASTON)
    }
}

fn dark() -> bool {
    let mut light = 1u32;
    let mut size = 4;
    // SAFETY: 只读取当前用户的 DWORD，长度与目标变量一致。
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut light).cast()),
            Some(&mut size),
        )
        .is_ok()
            && light == 0
    }
}

struct State {
    scale: f32,
    dark: bool,
    paused: bool,
    count: usize,
    icon: windows::core::Owned<HICON>,
    done: Cell<bool>,
    selected: Cell<Option<NonZeroU16>>,
    hover: Cell<HWND>,
}

impl State {
    fn px(&self, n: i32) -> i32 {
        (n as f32 * self.scale).round() as i32
    }
}

fn layout(index: usize) -> [i32; 4] {
    let w = WIDTH - 2 * PAD;
    let half = (w - GAP) / 2;
    match index {
        0 => [PAD, HEADER + 4, w, ROW],
        1 | 2 => [
            PAD + if index == 2 { half + GAP } else { 0 },
            HEADER + ROW + 8,
            half,
            QUICK,
        ],
        _ => [
            PAD,
            HEADER + ROW + QUICK + 14 + (index as i32 - 3) * ROW,
            w,
            ROW,
        ],
    }
}

pub(super) fn show(
    owner: HWND,
    anchor: POINT,
    items: &[NotificationMenuItem],
    paused: bool,
    requests: &Requests,
) -> Result<Option<NonZeroU16>, Error> {
    let commands: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            NotificationMenuItem::Command { id, label, .. } => Some((*id, HSTRING::from(label))),
            _ => None,
        })
        .collect();
    if !(4..=5).contains(&commands.len()) {
        return Err(Error::Check("unexpected tray commands"));
    }
    // SAFETY: 由托盘位置选择当前显示器，失败交回原生菜单。
    let display = Display::on(unsafe { MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST) })?;
    let state = State {
        count: commands.len(),
        scale: display.scale,
        dark: dark(),
        paused,
        icon: shell::application_icon((38. * display.scale).round() as i32)?,
        done: Cell::default(),
        selected: Cell::default(),
        hover: Cell::default(),
    };
    let work = display.work;
    let width = state.px(WIDTH);
    let height = state.px(layout(commands.len() - 1)[1] + ROW + PAD);
    if width > work.right - work.left || height > work.bottom - work.top {
        return Err(Error::Check("tray menu exceeds work area"));
    }
    let x = (anchor.x - width / 2).clamp(work.left, work.right - width);
    let y = if anchor.y - height >= work.top {
        anchor.y - height
    } else {
        anchor.y.clamp(work.top, work.bottom - height)
    };
    let data = (&raw const state) as usize;
    // SAFETY: 本线程独占父子窗口。Window 在 state 之前销毁，子类回调仅在此期间借用 state。
    unsafe {
        let win = Window(CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("STATIC"),
            w!("NodeLane Island"),
            WS_POPUP | WS_CLIPCHILDREN,
            x,
            y,
            width,
            height,
            Some(owner),
            None,
            None,
            None,
        )?);
        SetWindowSubclass(win.0, Some(proc), 0, data).ok()?;
        let mut buttons = Vec::new();
        for (i, (id, label)) in commands.iter().enumerate() {
            let [x, y, w, h] = layout(i).map(|n| state.px(n));
            let button = CreateWindowExW(
                Default::default(),
                w!("BUTTON"),
                label,
                WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                x,
                y,
                w,
                h,
                Some(win.0),
                Some(HMENU(id.get() as _)),
                None,
                None,
            )?;
            SetWindowSubclass(button, Some(proc), i + 1, data).ok()?;
            buttons.push(button);
        }
        let r = state.px(20);
        let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, r, r);
        if !region.is_invalid() && SetWindowRgn(win.0, Some(region), false) == 0 {
            let _ = DeleteObject(region.into());
        }
        if requests.interrupted() {
            return Ok(None);
        }
        let _ = ShowWindow(win.0, SW_SHOW);
        let _ = SetForegroundWindow(win.0);
        if GetForegroundWindow() != win.0 {
            return Err(Error::Check("tray activation failed"));
        }
        let _ = SetFocus(Some(buttons[0]));
        let mut msg = MSG::default();
        while !state.done.get() && !requests.interrupted() {
            match GetMessageW(&mut msg, None, 0, 0).0 {
                -1 => return Err(windows::core::Error::from_thread().into()),
                0 => {
                    PostQuitMessage(msg.wParam.0 as i32);
                    break;
                }
                _ => {}
            }
            if state.done.get() || requests.interrupted() {
                break;
            }
            if msg.message == WM_KEYDOWN {
                let i = buttons.iter().position(|&b| b == GetFocus()).unwrap_or(0);
                let key = VIRTUAL_KEY(msg.wParam.0 as u16);
                let n = buttons.len();
                let next = match key {
                    VK_ESCAPE => break,
                    VK_RETURN => {
                        state.selected.set(Some(commands[i].0));
                        break;
                    }
                    VK_HOME => Some(0),
                    VK_END => Some(n - 1),
                    VK_TAB if GetKeyState(VK_SHIFT.0 as i32) < 0 => Some((i + n - 1) % n),
                    VK_UP | VK_LEFT => Some((i + n - 1) % n),
                    VK_TAB | VK_DOWN | VK_RIGHT => Some((i + 1) % n),
                    _ => None,
                };
                if let Some(next) = next {
                    let _ = SetFocus(Some(buttons[next]));
                    continue;
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        Ok(state.selected.get())
    }
}

unsafe extern "system" fn proc(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    index: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: 子类只在 show 的局部 Window 存活期间注册。可重入字段经 Cell 更新。
    unsafe {
        let state = &*(data as *const State);
        match msg {
            WM_ERASEBKGND => return LRESULT(1),
            WM_PRINTCLIENT if w.0 != 0 => {
                paint::draw(state, hwnd, index, HDC(w.0 as _));
                return LRESULT(0);
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                paint::draw(state, hwnd, index, dc);
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            WM_MOUSEMOVE if index != 0 && state.hover.replace(hwnd) != hwnd => {
                let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as _,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    ..Default::default()
                });
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            windows::Win32::UI::Controls::WM_MOUSELEAVE if state.hover.get() == hwnd => {
                // WM_MOUSELEAVE
                state.hover.set(HWND::default());
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            WM_SETFOCUS | WM_KILLFOCUS | WM_LBUTTONDOWN | WM_LBUTTONUP if index != 0 => {
                let result = DefSubclassProc(hwnd, msg, w, l);
                let _ = InvalidateRect(Some(hwnd), None, false);
                return result;
            }
            WM_COMMAND if index == 0 && l.0 != 0 && w.0 >> 16 == 0 => {
                state.selected.set(NonZeroU16::new(w.0 as u16));
                state.done.set(true);
                let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
                return LRESULT(0);
            }
            WM_CLOSE | WM_CANCELMODE | WM_DPICHANGED | WM_ACTIVATE
                if index == 0 && (msg != WM_ACTIVATE || w.0 as u16 == 0) =>
            {
                state.done.set(true);
                let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
                return LRESULT(0);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}
