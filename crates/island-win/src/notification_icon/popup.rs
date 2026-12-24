use super::{NotificationMenuItem, Requests, shell};
use crate::{
    Error,
    native::{Display, Window},
};
use std::{cell::Cell, num::NonZeroU16, time::Instant};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            Dwm::{
                DWM_WINDOW_CORNER_PREFERENCE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
                DwmSetWindowAttribute,
            },
            Gdi::*,
        },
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
const WIDTH: i32 = 240;
const HEADER: i32 = 44;
const ROW: i32 = 34;
const QUICK: i32 = 48;
const PAD: i32 = 6;
const GAP: i32 = 4;
const SEP: i32 = 12;
const LAST_GAP: i32 = 8;
const RADIUS: i32 = 12;
const MARGIN: i32 = 8;
const ANCHOR_GAP: i32 = 4;
const TIMER: usize = 1;
const ANIM_MS: u64 = 140;
const SLIDE: f32 = 8.;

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

fn animations_enabled() -> bool {
    let mut enabled = 1i32;
    // SAFETY: 只读取一个 BOOL 系统参数；查询失败时按允许动画处理。
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut enabled).cast()),
            Default::default(),
        )
        .is_err()
            || enabled != 0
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
    pressed: Cell<HWND>,
    keyboard: Cell<bool>,
    x: i32,
    y: i32,
    slide_x: f32,
    slide_y: f32,
    start: Cell<Instant>,
}

impl State {
    fn px(&self, n: i32) -> i32 {
        (n as f32 * self.scale).round() as i32
    }
}

// 命令下标：0 主操作，1/2 快捷磁贴，其后为普通项；返回 DIP 下的 [x, y, w, h]。
fn layout(index: usize, count: usize) -> [i32; 4] {
    let w = WIDTH - 2 * PAD;
    let half = (w - GAP) / 2;
    match index {
        0 => [PAD, HEADER, w, ROW],
        1 | 2 => [
            PAD + if index == 2 { half + GAP } else { 0 },
            HEADER + ROW + GAP,
            half,
            QUICK,
        ],
        _ => {
            let rest = index as i32 - 3;
            let extra = if rest >= 1 && count > 4 { LAST_GAP } else { 0 };
            [
                PAD,
                HEADER + ROW + GAP + QUICK + SEP + rest * (ROW + 2) + extra,
                w,
                ROW,
            ]
        }
    }
}

fn height(count: usize) -> i32 {
    let last = layout(count - 1, count);
    last[1] + last[3] + PAD
}

// 以锚点（鼠标或托盘图标中心）为基准，优先放在其右上方，空间不足时向内夹取或翻到下方。
// 返回最终左上角与入场滑动方向（单位向量）。
fn place(display: &Display, anchor: POINT, width: i32, height: i32) -> (i32, i32, f32, f32) {
    let work = display.work;
    let gap = ANCHOR_GAP;
    let min_x = work.left + MARGIN;
    let max_x = (work.right - width - MARGIN).max(work.left);
    let x = anchor.x.clamp(min_x.min(max_x), max_x);
    let bottom = anchor.y.min(work.bottom) - gap;
    let above = bottom - height;
    if above >= work.top + MARGIN {
        (x, above, 0., 1.)
    } else {
        let y = (anchor.y.max(work.top) + gap).min((work.bottom - height - MARGIN).max(work.top));
        (x, y, 0., -1.)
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
    let width = (WIDTH as f32 * display.scale).round() as i32;
    let total = (height(commands.len()) as f32 * display.scale).round() as i32;
    let work = display.work;
    if width > work.right - work.left || total > work.bottom - work.top {
        return Err(Error::Check("tray menu exceeds work area"));
    }
    let (x, y, dir_x, dir_y) = place(&display, anchor, width, total);
    let animated = animations_enabled();
    let start_x = if animated {
        x + (dir_x * SLIDE * display.scale).round() as i32
    } else {
        x
    };
    let start_y = if animated {
        y + (dir_y * SLIDE * display.scale).round() as i32
    } else {
        y
    };
    let state = State {
        count: commands.len(),
        scale: display.scale,
        dark: dark(),
        paused,
        icon: shell::application_icon((24. * display.scale).round() as i32)?,
        done: Cell::default(),
        selected: Cell::default(),
        hover: Cell::default(),
        pressed: Cell::default(),
        keyboard: Cell::default(),
        x,
        y,
        slide_x: dir_x,
        slide_y: dir_y,
        start: Cell::new(Instant::now()),
    };
    let data = (&raw const state) as usize;
    // SAFETY: 本线程独占父子窗口。Window 在 state 之前销毁，子类回调仅在此期间借用 state。
    unsafe {
        let win = Window(CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
            w!("STATIC"),
            w!("NodeLane Island"),
            WS_POPUP | WS_THICKFRAME | WS_CLIPCHILDREN,
            start_x,
            start_y,
            width,
            total,
            Some(owner),
            None,
            None,
            None,
        )?);
        SetWindowSubclass(win.0, Some(proc), 0, data).ok()?;
        // Win11 由 DWM 提供抗锯齿圆角与阴影；旧系统退回硬裁剪区域。
        let corner = DWMWCP_ROUND;
        let rounded = DwmSetWindowAttribute(
            win.0,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const corner).cast(),
            size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        )
        .is_ok();
        if !rounded {
            let r = state.px(RADIUS * 2);
            let region = CreateRoundRectRgn(0, 0, width + 1, total + 1, r, r);
            if !region.is_invalid() && SetWindowRgn(win.0, Some(region), false) == 0 {
                let _ = DeleteObject(region.into());
            }
        }
        let mut buttons = Vec::new();
        for (i, (id, label)) in commands.iter().enumerate() {
            let [x, y, w, h] = layout(i, commands.len()).map(|n| state.px(n));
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
        if animated {
            let _ = SetLayeredWindowAttributes(win.0, COLORREF(0), 0, LWA_ALPHA);
        }
        if requests.interrupted() {
            return Ok(None);
        }
        state.start.set(Instant::now());
        let _ = ShowWindow(win.0, SW_SHOW);
        if animated {
            SetTimer(Some(win.0), TIMER, 10, None);
        }
        let _ = SetForegroundWindow(win.0);
        if GetActiveWindow() != win.0 {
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
                state.keyboard.set(true);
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
            WM_NCCALCSIZE if index == 0 && w.0 != 0 => return LRESULT(0),
            WM_NCHITTEST if index == 0 => return LRESULT(HTCLIENT as isize),
            WM_TIMER if index == 0 && w.0 == TIMER => {
                let elapsed = state.start.get().elapsed().as_millis() as f32;
                let t = (elapsed / ANIM_MS as f32).clamp(0., 1.);
                let eased = 1. - (1. - t).powi(3);
                let _ = SetLayeredWindowAttributes(
                    hwnd,
                    COLORREF(0),
                    (eased * 255.).round() as u8,
                    LWA_ALPHA,
                );
                let remain = (1. - eased) * SLIDE * state.scale;
                let x = state.x + (state.slide_x * remain).round() as i32;
                let y = state.y + (state.slide_y * remain).round() as i32;
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
                if t >= 1. {
                    let _ = KillTimer(Some(hwnd), TIMER);
                }
                return LRESULT(0);
            }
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
                state.keyboard.set(false);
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
                state.pressed.set(HWND::default());
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            WM_LBUTTONDOWN if index != 0 => {
                state.pressed.set(hwnd);
                state.keyboard.set(false);
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            WM_SETFOCUS | WM_KILLFOCUS | WM_LBUTTONDOWN | WM_LBUTTONUP if index != 0 => {
                let result = DefSubclassProc(hwnd, msg, w, l);
                if msg == WM_LBUTTONUP {
                    state.pressed.set(HWND::default());
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn display(rect: [i32; 4], work: [i32; 4]) -> Display {
        let r = |[l, t, r, b]: [i32; 4]| RECT {
            left: l,
            top: t,
            right: r,
            bottom: b,
        };
        Display {
            rect: r(rect),
            work: r(work),
            scale: 1.,
            hz: 60,
        }
    }

    #[test]
    fn menu_geometry_stays_compact_and_does_not_overlap() {
        for count in 4..=5 {
            let total = height(count);
            assert!(total <= 226, "menu height {total} for {count} commands");
            let mut previous = 0;
            for i in 0..count {
                let [x, y, w, h] = layout(i, count);
                assert!(x >= PAD && x + w <= WIDTH - PAD, "row {i} out of bounds");
                if i != 2 {
                    assert!(y >= previous, "row {i} overlaps previous");
                }
                previous = y + h;
            }
            assert_eq!(previous + PAD, total);
        }
    }

    #[test]
    fn menu_opens_above_right_of_anchor_and_clamps() {
        let (w, h) = (240, 226);
        let bottom = display([0, 0, 1920, 1080], [0, 0, 1920, 1040]);
        // 右下角托盘图标：贴右边缘并向图标上方展开。
        assert_eq!(
            place(&bottom, POINT { x: 1900, y: 1050 }, w, h),
            (1672, 810, 0., 1.)
        );
        assert_eq!(
            place(&bottom, POINT { x: 960, y: 1050 }, w, h),
            (960, 810, 0., 1.)
        );
        // 溢出面板里的图标：弹层底边贴在指针上方，不盖住鼠标。
        assert_eq!(
            place(&bottom, POINT { x: 1500, y: 900 }, w, h),
            (1500, 670, 0., 1.)
        );
        // 顶部任务栏上方放不下时翻到指针下方。
        let top = display([0, 0, 1920, 1080], [0, 40, 1920, 1080]);
        assert_eq!(
            place(&top, POINT { x: 960, y: 20 }, w, h),
            (960, 44, 0., -1.)
        );
        let left = display([0, 0, 1920, 1080], [60, 0, 1920, 1080]);
        assert_eq!(
            place(&left, POINT { x: 30, y: 500 }, w, h),
            (68, 270, 0., 1.)
        );
        let right = display([0, 0, 1920, 1080], [0, 0, 1860, 1080]);
        assert_eq!(
            place(&right, POINT { x: 1900, y: 1000 }, w, h),
            (1612, 770, 0., 1.)
        );
        assert_eq!(
            place(&bottom, POINT { x: 500, y: 100 }, w, h),
            (500, 104, 0., -1.)
        );
    }
}
