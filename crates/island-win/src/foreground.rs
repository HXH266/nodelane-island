//! 同一组前台事件驱动全屏、最大化和置顶顺序检查。
use crate::{Error, monitor::external_window, native::Window};
use island_core::stage::{Foreground as Context, HidePolicy, WindowMode};
use std::{
    cell::OnceCell,
    ffi::c_void,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering},
        mpsc,
    },
    thread,
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::Threading::{
            GetCurrentThreadId, OpenProcess, PROCESS_NAME_NATIVE,
            PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        },
        UI::{Accessibility::*, Shell::*, WindowsAndMessaging::*},
    },
    core::{Owned, PWSTR, w},
};

const CHECK: u32 = WM_APP + 12;
const APPBAR_CALLBACK: u32 = WM_APP + 13;
const REGISTER_APPBAR: u32 = WM_APP + 14;

#[derive(Default)]
struct HookState {
    pending: AtomicBool,
    check_order: AtomicBool,
    switched: AtomicBool,
    // Only compare HWND identity; a hide or destroy callback can arrive after it is gone.
    sampled_foreground: AtomicPtr<c_void>,
    top_bar_owner: AtomicU64,
    taskbar_menu_thread: AtomicU32,
    button_owners: std::sync::Mutex<Vec<usize>>,
}

thread_local! {
    static DESTINATION: OnceCell<(HWND, Arc<HookState>)> = const { OnceCell::new() };
}

fn covers(window: RECT, monitor: RECT) -> bool {
    monitor.left < monitor.right
        && monitor.top < monitor.bottom
        && window.left <= monitor.left
        && window.top <= monitor.top
        && window.right >= monitor.right
        && window.bottom >= monitor.bottom
}

struct Foreground {
    style: WINDOW_STYLE,
    ex_style: WINDOW_EX_STYLE,
    layered_attributes: Option<(LAYERED_WINDOW_ATTRIBUTES_FLAGS, u8)>,
    frame: RECT,
    client: RECT,
}

impl Foreground {
    fn transparent(&self) -> bool {
        self.ex_style.contains(WS_EX_LAYERED | WS_EX_TRANSPARENT)
            || matches!(self.layered_attributes, Some((flags, 0)) if flags.contains(LWA_ALPHA))
    }

    fn fullscreen(
        &self,
        target: HMONITOR,
        bounds: RECT,
        state: Option<QUERY_USER_NOTIFICATION_STATE>,
    ) -> bool {
        if self.transparent() || target.is_invalid() || !covers(self.frame, bounds) {
            return false;
        }
        // 任务栏隐藏时最大化外框也可能盖满屏幕。若标题栏仍占用客户区之外的空间，
        // 不能仅凭系统级的忙碌状态把它当成全屏。无边框游戏也可能带 WS_MAXIMIZE。
        let framed_maximized =
            self.style.contains(WS_MAXIMIZE) && (self.style & (WS_CAPTION | WS_THICKFRAME)).0 != 0;
        let full_client = covers(self.client, bounds);
        if framed_maximized && !full_client {
            return false;
        }
        matches!(
            state,
            Some(QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE)
        ) || !framed_maximized && full_client
    }

    fn maximized(&self, target: HMONITOR, monitor: HMONITOR) -> bool {
        // 系统最大化按所属屏判定，跨屏的不可见边框和手动拉满工作区都不算。
        !target.is_invalid()
            && target == monitor
            && self.style.contains(WS_MAXIMIZE)
            && !self.transparent()
    }
}

fn mode(hwnd: HWND, window: WINDOWINFO, bounds: RECT) -> Option<WindowMode> {
    // SAFETY: All queries use caller-owned buffers on the PMv2 UI thread.
    // A disappearing foreground HWND can fail any individual query.
    unsafe {
        let target = MonitorFromRect(&bounds, MONITOR_DEFAULTTONULL);
        if target.is_invalid() {
            return None;
        }
        let mut frame = RECT::default();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut frame).cast(),
            size_of::<RECT>() as u32,
        )
        .is_err()
        {
            frame = window.rcWindow;
        }
        let covering = covers(frame, bounds);
        if !covering && !window.dwStyle.contains(WS_MAXIMIZE) {
            return None;
        }
        let front = Foreground {
            style: window.dwStyle,
            ex_style: window.dwExStyle,
            layered_attributes: if window.dwExStyle.contains(WS_EX_LAYERED) {
                let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS::default();
                let mut alpha = 0;
                GetLayeredWindowAttributes(hwnd, None, Some(&raw mut alpha), Some(&raw mut flags))
                    .ok()
                    .map(|()| (flags, alpha))
            } else {
                None
            },
            frame,
            client: window.rcClient,
        };
        // 无边框全屏也可以带 WS_MAXIMIZE；即使关闭全屏隐藏，也不能降级套用最大化规则。
        if covering && front.fullscreen(target, bounds, SHQueryUserNotificationState().ok()) {
            Some(WindowMode::Fullscreen)
        } else if front.maximized(target, MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL)) {
            Some(WindowMode::Maximized)
        } else {
            None
        }
    }
}

fn process_name(pid: u32) -> Option<String> {
    // 只查内核已记录的映像名，不解析盘符、不访问磁盘。进程退出或拒绝查询时按未匹配处理。
    let mut path = [0u16; 32768];
    let mut len = path.len() as u32;
    // SAFETY: 进程句柄仅有有限查询权限，Owned 负责关闭；长度以 UTF-16 单元计。
    unsafe {
        let process = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        QueryFullProcessImageNameW(
            *process,
            PROCESS_NAME_NATIVE,
            PWSTR(path.as_mut_ptr()),
            &mut len,
        )
        .ok()?;
    }
    let name = path[..len as usize].rsplit(|&c| c == b'\\' as u16).next()?;
    Some(String::from_utf16(name).ok()?.to_lowercase())
}

fn classify(mode: WindowMode, policy: &HidePolicy, pid: u32) -> Context {
    let (enabled, list) = match mode {
        WindowMode::Fullscreen => (policy.fullscreen, &policy.fullscreen_allowlist),
        WindowMode::Maximized => (policy.maximized, &policy.maximized_allowlist),
    };
    if enabled && !list.is_empty() && process_name(pid).is_some_and(|name| list.contains(&name)) {
        return Context::Normal;
    }
    match mode {
        WindowMode::Fullscreen => Context::Fullscreen,
        WindowMode::Maximized => Context::Maximized,
    }
}

pub(super) fn observe(hwnd: HWND, bounds: RECT, policy: &HidePolicy) -> (Context, bool) {
    let Some((pid, window)) = external_window(hwnd) else {
        return (Context::Normal, false);
    };
    let context =
        mode(hwnd, window, bounds).map_or(Context::Normal, |mode| classify(mode, policy, pid));
    (context, !window.dwExStyle.contains(WS_EX_TOPMOST))
}

const EVENTS: [u32; 12] = [
    EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MENUEND,
    EVENT_SYSTEM_MENUPOPUPEND,
    EVENT_SYSTEM_MINIMIZESTART,
    EVENT_SYSTEM_MINIMIZEEND,
    EVENT_SYSTEM_MOVESIZEEND,
    EVENT_OBJECT_LOCATIONCHANGE,
    EVENT_OBJECT_CLOAKED,
    EVENT_OBJECT_UNCLOAKED,
    EVENT_OBJECT_HIDE,
    EVENT_OBJECT_SHOW,
    EVENT_OBJECT_DESTROY,
];

fn window_event(
    event: u32,
    object: i32,
    child: i32,
    hwnd: HWND,
    sampled_foreground: HWND,
    foreground_root: impl FnOnce() -> bool,
) -> bool {
    if object != OBJID_WINDOW.0 || child != CHILDID_SELF as i32 {
        return false;
    }
    match event {
        // The UI re-reads GetForegroundWindow even if the event HWND was NULL
        // or has already lost activation by the time this callback runs.
        EVENT_SYSTEM_FOREGROUND => true,
        _ if hwnd.is_invalid() => false,
        EVENT_OBJECT_LOCATIONCHANGE => foreground_root(),
        EVENT_OBJECT_DESTROY => hwnd == sampled_foreground,
        EVENT_OBJECT_HIDE
        | EVENT_OBJECT_SHOW
        | EVENT_OBJECT_CLOAKED
        | EVENT_OBJECT_UNCLOAKED
        | EVENT_SYSTEM_MINIMIZESTART
        | EVENT_SYSTEM_MINIMIZEEND
        | EVENT_SYSTEM_MOVESIZEEND => hwnd == sampled_foreground || foreground_root(),
        _ => false,
    }
}

fn tracked_button_event(
    event: u32,
    object: i32,
    child: i32,
    hwnd: HWND,
    is_tracked: impl FnOnce(usize) -> bool,
) -> bool {
    object == OBJID_WINDOW.0
        && child == CHILDID_SELF as i32
        && !hwnd.is_invalid()
        && matches!(
            event,
            EVENT_OBJECT_LOCATIONCHANGE
                | EVENT_SYSTEM_MOVESIZEEND
                | EVENT_SYSTEM_MINIMIZESTART
                | EVENT_SYSTEM_MINIMIZEEND
                | EVENT_OBJECT_CLOAKED
                | EVENT_OBJECT_UNCLOAKED
                | EVENT_OBJECT_HIDE
                | EVENT_OBJECT_SHOW
                | EVENT_OBJECT_DESTROY
        )
        && is_tracked(hwnd.0 as usize)
}

fn window_owner(hwnd: HWND) -> (u32, u32) {
    let mut pid = 0;
    // SAFETY: GetWindowThreadProcessId reads USER32's handle table into our stack u32.
    let tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if tid == 0 { (0, 0) } else { (tid, pid) }
}

fn top_bar_event(
    event: u32,
    object: i32,
    child: i32,
    hwnd: HWND,
    event_thread: u32,
    owner: u64,
) -> bool {
    if object != OBJID_WINDOW.0 || child != CHILDID_SELF as i32 || hwnd.is_invalid() {
        return false;
    }
    match event {
        EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED => crate::top_bar::is_show_candidate(hwnd),
        EVENT_OBJECT_HIDE | EVENT_OBJECT_CLOAKED | EVENT_OBJECT_DESTROY => {
            let (tid, pid) = ((owner >> 32) as u32, owner as u32);
            pid != 0 && (tid != 0 && event_thread == tid || window_owner(hwnd).1 == pid)
        }
        _ => false,
    }
}

unsafe extern "system" fn win_event(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    event_thread: u32,
    _: u32,
) {
    DESTINATION.with(|destination| {
        let Some((window, state)) = destination.get() else {
            return;
        };
        let sampled = HWND(state.sampled_foreground.load(Ordering::Acquire));
        let owner = state.top_bar_owner.load(Ordering::Acquire);
        // Esc 关菜单可能既不切换前台也不改变空隙，且弹窗 HWND 此时可能已经销毁。
        let bar_event = top_bar_event(event, object, child, hwnd, event_thread, owner)
            || matches!(event, EVENT_SYSTEM_MENUEND | EVENT_SYSTEM_MENUPOPUPEND)
                && event_thread != 0
                && state
                    .taskbar_menu_thread
                    .compare_exchange(event_thread, 0, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok();
        let tracked = tracked_button_event(event, object, child, hwnd, |handle| {
            state
                .button_owners
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&handle)
        });
        if !bar_event
            && !tracked
            && !window_event(event, object, child, hwnd, sampled, || {
                // SAFETY: Both queries read USER32 handles without sending to the source window.
                unsafe { GetForegroundWindow() == hwnd && GetAncestor(hwnd, GA_ROOT) == hwnd }
            })
        {
            return;
        }
        // 前台切换可能与位置通知合并，甚至切走又切回同一 HWND。拖动外窗时不逐次查 Z 序。
        if event == EVENT_SYSTEM_FOREGROUND {
            state.switched.store(true, Ordering::Release);
        }
        if bar_event
            || matches!(
                event,
                EVENT_SYSTEM_FOREGROUND
                    | EVENT_SYSTEM_MINIMIZEEND
                    | EVENT_OBJECT_SHOW
                    | EVENT_OBJECT_UNCLOAKED
            )
        {
            state.check_order.store(true, Ordering::Release);
        }
        if !state.pending.swap(true, Ordering::AcqRel) {
            // SAFETY: The UI keeps the AppBar HWND until the hook thread has exited.
            if unsafe { PostMessageW(Some(*window), CHECK, WPARAM(0), LPARAM(0)) }.is_err() {
                state.pending.store(false, Ordering::Release);
            }
        }
    });
}

unsafe extern "system" fn appbar_proc(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    taskbar_created: usize,
) -> LRESULT {
    // SAFETY: Defer shell calls until its synchronous notification has returned.
    // WM_ACTIVATEAPP covers our own activation, skipped by the WinEvent hooks.
    unsafe {
        if msg == APPBAR_CALLBACK && w.0 == ABN_FULLSCREENAPP as usize || msg == WM_ACTIVATEAPP {
            let _ = PostMessageW(Some(hwnd), CHECK, WPARAM(0), LPARAM(0));
        } else if msg as usize == taskbar_created {
            let _ = PostMessageW(Some(hwnd), REGISTER_APPBAR, WPARAM(0), LPARAM(0));
        } else {
            return DefSubclassProc(hwnd, msg, w, l);
        }
        LRESULT(0)
    }
}

struct AppBar {
    window: Window,
}

impl AppBar {
    fn new() -> Result<Self, Error> {
        let window = Window::new(w!("Island foreground"), WINDOW_EX_STYLE(0), RECT::default())?;
        // SAFETY: Only a scalar registered message ID is passed to the static subclass.
        unsafe {
            let restart = RegisterWindowMessageW(w!("TaskbarCreated"));
            if restart == 0 {
                return Err(windows::core::Error::from_thread().into());
            }
            SetWindowSubclass(window.0, Some(appbar_proc), 0, restart as usize).ok()?;
        }
        let bar = Self { window };
        bar.register();
        Ok(bar)
    }

    fn message(&self, message: u32) -> usize {
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: self.window.0,
            uCallbackMessage: APPBAR_CALLBACK,
            ..Default::default()
        };
        // SAFETY: This zero-sized hidden popup owns the registration and stays
        // alive through ABM_REMOVE. No edge or work area is reserved.
        unsafe { SHAppBarMessage(message, &mut data) }
    }

    fn register(&self) {
        if self.message(ABM_NEW) == 0 {
            tracing::debug!("fullscreen AppBar unavailable; waiting for TaskbarCreated");
        }
    }
}

impl Drop for AppBar {
    fn drop(&mut self) {
        self.message(ABM_REMOVE);
        // SAFETY: Remove this window's own subclass on the thread that installed it.
        unsafe {
            let _ = RemoveWindowSubclass(self.window.0, Some(appbar_proc), 0);
        }
    }
}

fn watch(ready: &mpsc::SyncSender<Result<u32, Error>>) -> Result<(), Error> {
    let mut msg = MSG::default();
    let mut hooks = Vec::with_capacity(EVENTS.len());
    // SAFETY: Each exact registration uses a static callback on this thread. Owned
    // unhooks on this same thread, including if a later registration fails.
    unsafe {
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        for event in EVENTS {
            let hook = SetWinEventHook(
                event,
                event,
                None,
                Some(win_event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            if hook.is_invalid() {
                return Err(Error::Check(
                    "SetWinEventHook failed for foreground detection",
                ));
            }
            hooks.push(Owned::new(hook));
        }
        if ready.send(Ok(GetCurrentThreadId())).is_ok() {
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                DispatchMessageW(&msg);
            }
        }
    }
    Ok(())
}

pub(super) struct Watcher {
    bar: AppBar,
    hooks: Arc<HookState>,
    context: Context,
    id: u32,
    thread: Option<thread::JoinHandle<()>>,
    #[cfg(test)]
    pub(super) sampled_bounds: Option<RECT>,
}

impl Watcher {
    pub fn take_switch(&self) -> bool {
        self.hooks.switched.swap(false, Ordering::AcqRel)
    }

    #[cfg(test)]
    pub(super) fn simulate_switch(&self) -> Box<dyn FnOnce()> {
        let state = self.hooks.clone();
        Box::new(move || state.switched.store(true, Ordering::Release))
    }

    pub fn start() -> Result<Self, Error> {
        let bar = AppBar::new()?;
        let window = bar.window.0.0 as usize;
        let hooks = Arc::new(HookState::default());
        let state = hooks.clone();
        let (ready, started) = mpsc::sync_channel(1);
        #[cfg(test)]
        // SAFETY: The fixture retains its UI desktop until the worker has joined.
        let desktop = unsafe {
            windows::Win32::System::StationsAndDesktops::GetThreadDesktop(GetCurrentThreadId())?
        }
        .0 as usize;
        let thread = thread::Builder::new()
            .name("Island foreground".into())
            .spawn(move || {
                #[cfg(test)]
                {
                    use windows::Win32::System::StationsAndDesktops::{HDESK, SetThreadDesktop};
                    // SAFETY: Select the UI fixture's desktop before creating this worker's queue.
                    if let Err(error) = unsafe { SetThreadDesktop(HDESK(desktop as *mut _)) } {
                        let _ = ready.send(Err(error.into()));
                        return;
                    }
                }
                DESTINATION.with(|dest| {
                    dest.get_or_init(|| (HWND(window as *mut _), state));
                });
                if let Err(error) = watch(&ready) {
                    tracing::warn!(%error, "foreground listener stopped");
                    let _ = ready.send(Err(error));
                }
            })?;
        let id = started
            .recv()
            .map_err(|_| Error::Check("foreground listener failed to start"))??;
        Ok(Self {
            bar,
            hooks,
            context: Context::Normal,
            id,
            thread: Some(thread),
            #[cfg(test)]
            sampled_bounds: None,
        })
    }

    /// 区分激活/外壳重建和纯位置通知，拖动前台窗口时不反复测量任务栏。
    pub fn message(&mut self, msg: &MSG) -> Option<bool> {
        if msg.hwnd != self.bar.window.0 {
            return None;
        }
        match msg.message {
            CHECK => {
                self.hooks.pending.store(false, Ordering::Release);
                Some(self.hooks.check_order.load(Ordering::Acquire))
            }
            REGISTER_APPBAR => {
                self.bar.register();
                Some(true)
            }
            _ => None,
        }
    }

    pub fn record_top_bar(&self, hwnd: Option<HWND>) {
        let (tid, pid) = hwnd.map_or((0, 0), window_owner);
        self.hooks
            .top_bar_owner
            .store((u64::from(tid) << 32) | u64::from(pid), Ordering::Release);
    }

    pub fn taskbar_idle(&self, hwnd: HWND, bounds: RECT) -> bool {
        let (thread, _) = window_owner(hwnd);
        let mut rect = RECT::default();
        // SAFETY: 只读核对快照中的窗口，任务栏已销毁、移位或隐藏时放弃本次恢复。
        if thread == 0
            || !unsafe {
                IsWindowVisible(hwnd).as_bool()
                    && GetWindowRect(hwnd, &mut rect).is_ok()
                    && rect == bounds
            }
        {
            return false;
        }
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // 先登记再查询，避免在判断礼让和登记之间丢失菜单结束通知。
        let pending = &self.hooks.taskbar_menu_thread;
        pending.store(thread, Ordering::Release);
        // SAFETY: 仅查询任务栏线程的菜单状态，不向 Explorer 同步发送消息。
        let valid = unsafe { GetGUIThreadInfo(thread, &mut info) }.is_ok();
        if valid && info.flags.contains(GUI_INMENUMODE) {
            return false;
        }
        pending.store(0, Ordering::Release);
        valid
    }

    pub fn track_buttons(&self, handles: impl Iterator<Item = usize>) {
        let mut owners = self
            .hooks
            .button_owners
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        owners.clear();
        owners.extend(handles);
    }

    pub fn sample(
        &mut self,
        bounds: RECT,
        policy: &HidePolicy,
        refresh: bool,
    ) -> (Option<Context>, Option<HWND>, bool) {
        #[cfg(test)]
        {
            self.sampled_bounds = Some(bounds);
        }
        let check_order = self.hooks.check_order.swap(false, Ordering::AcqRel);
        let hwnd = crate::keyboard::foreground_window();
        // Publish before reading visibility and geometry so invalidation during
        // this sample can enqueue a second check even if the HWND disappears.
        self.hooks
            .sampled_foreground
            .store(hwnd.0, Ordering::Release);
        let (context, ordinary) = observe(hwnd, bounds, policy);
        let changed = std::mem::replace(&mut self.context, context) != context || refresh;
        // 隐藏有防抖，进入时不抬高岛；同一窗口还原时可能没有前台切换通知。
        let check_topmost = (check_order || changed) && !policy.hides_island(context);
        let restore = check_topmost && ordinary;
        (
            changed.then_some(context),
            restore.then_some(hwnd),
            check_topmost,
        )
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // SAFETY: The ID is published only once the worker has a message queue.
        // It owns no HWNDs, calls no shell APIs and only posts asynchronously
        // to the UI. AppBar deregistration runs on the UI after the join.
        unsafe {
            let _ = PostThreadMessageW(self.id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A target above and to the left of the primary monitor in physical pixels.
    const BOUNDS: RECT = RECT {
        left: -2560,
        top: -200,
        right: 0,
        bottom: 1240,
    };
    const TARGET: HMONITOR = HMONITOR(std::ptr::without_provenance_mut(1));
    const OTHER: HMONITOR = HMONITOR(std::ptr::without_provenance_mut(2));
    const PRIMARY: RECT = RECT {
        left: 0,
        top: 0,
        right: 3840,
        bottom: 2160,
    };

    fn borderless() -> Foreground {
        Foreground {
            style: WS_VISIBLE | WS_POPUP,
            ex_style: WINDOW_EX_STYLE::default(),
            layered_attributes: None,
            frame: BOUNDS,
            client: BOUNDS,
        }
    }

    #[test]
    fn a_spanning_window_covers_each_monitor_independently_in_physical_pixels() {
        let desktop = RECT {
            left: BOUNDS.left,
            top: BOUNDS.top,
            ..PRIMARY
        };
        let spanning = Foreground {
            frame: desktop,
            client: desktop,
            ..borderless()
        };
        assert!(spanning.fullscreen(TARGET, BOUNDS, None));
        assert!(spanning.fullscreen(OTHER, PRIMARY, None));
        for (bounds, target, other_bounds, other_target) in [
            (BOUNDS, TARGET, PRIMARY, OTHER),
            (PRIMARY, OTHER, BOUNDS, TARGET),
        ] {
            let single = Foreground {
                frame: bounds,
                client: bounds,
                ..borderless()
            };
            let exclusive = Some(QUNS_RUNNING_D3D_FULL_SCREEN);
            assert!(single.fullscreen(target, bounds, exclusive));
            assert!(!single.fullscreen(other_target, other_bounds, exclusive));
        }
        let partial = RECT { top: 0, ..desktop };
        let partial = Foreground {
            frame: partial,
            client: partial,
            ..borderless()
        };
        assert!(!partial.fullscreen(TARGET, BOUNDS, Some(QUNS_BUSY)));
        assert!(partial.fullscreen(OTHER, PRIMARY, None));
        let partial_client = Foreground {
            frame: desktop,
            ..partial
        };
        assert!(!partial_client.fullscreen(TARGET, BOUNDS, None));
        assert!(partial_client.fullscreen(TARGET, BOUNDS, Some(QUNS_BUSY)));
        assert!(!spanning.fullscreen(HMONITOR::default(), PRIMARY, Some(QUNS_BUSY)));
    }

    #[test]
    fn transparent_overlays_are_excluded_without_rejecting_visible_layered_windows() {
        for (ex_style, layered_attributes, visible) in [
            (WS_EX_LAYERED | WS_EX_TRANSPARENT, None, false),
            (
                WS_EX_LAYERED | WS_EX_TRANSPARENT,
                Some((LWA_ALPHA, 255)),
                false,
            ),
            (WS_EX_LAYERED, Some((LWA_ALPHA, 0)), false),
            (WS_EX_LAYERED, Some((LWA_ALPHA | LWA_COLORKEY, 0)), false),
            (WS_EX_LAYERED, Some((LWA_COLORKEY, 0)), true),
            (WS_EX_LAYERED, Some((LWA_ALPHA, 1)), true),
            (WS_EX_LAYERED, Some((LWA_ALPHA, 255)), true),
            (WS_EX_LAYERED, None, true),
            (WS_EX_TRANSPARENT, None, true),
        ] {
            let window = Foreground {
                ex_style,
                layered_attributes,
                ..borderless()
            };
            for shell in [None, Some(QUNS_RUNNING_D3D_FULL_SCREEN)] {
                assert_eq!(
                    window.fullscreen(TARGET, BOUNDS, shell),
                    visible,
                    "style={ex_style:?} attributes={layered_attributes:?} shell={shell:?}"
                );
            }
        }
    }

    #[test]
    fn borderless_video_and_games_cover_the_entire_target_even_without_shell_confirmation() {
        let window = borderless();
        for state in [None, Some(QUNS_ACCEPTS_NOTIFICATIONS), Some(QUNS_BUSY)] {
            assert!(window.fullscreen(TARGET, BOUNDS, state));
        }
        for frame in [
            RECT {
                bottom: BOUNDS.bottom - 48,
                ..BOUNDS
            }, // maximized to rcWork
            RECT {
                left: BOUNDS.left + 1,
                ..BOUNDS
            },
            RECT {
                top: BOUNDS.top + 1,
                ..BOUNDS
            },
            RECT {
                right: BOUNDS.right - 1,
                ..BOUNDS
            },
        ] {
            let window = Foreground {
                frame,
                client: frame,
                ..window
            };
            assert!(!window.fullscreen(TARGET, BOUNDS, Some(QUNS_BUSY)));
        }
    }

    #[test]
    fn maximized_is_monitor_local_and_requires_a_visible_system_maximized_window() {
        let mut window = Foreground {
            style: WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            frame: RECT {
                bottom: BOUNDS.bottom - 48,
                ..BOUNDS
            },
            ..borderless()
        };
        assert!(!window.maximized(TARGET, TARGET));
        window.style |= WS_MAXIMIZE;
        assert!(window.maximized(TARGET, TARGET));
        assert!(!window.fullscreen(TARGET, BOUNDS, Some(QUNS_BUSY)));
        assert!(!window.maximized(OTHER, TARGET));
        window.ex_style = WS_EX_TRANSPARENT | WS_EX_LAYERED;
        assert!(!window.maximized(TARGET, TARGET));
    }

    #[test]
    fn process_allowlists_are_independent_and_a_missing_process_is_not_exempt() {
        let pid = std::process::id();
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_str().unwrap().to_lowercase();
        let mut policy = HidePolicy {
            maximized: true,
            maximized_allowlist: [name].into(),
            ..Default::default()
        };
        assert_eq!(
            classify(WindowMode::Maximized, &policy, pid),
            Context::Normal
        );
        assert_eq!(
            classify(WindowMode::Fullscreen, &policy, pid),
            Context::Fullscreen
        );
        policy.fullscreen_allowlist = std::mem::take(&mut policy.maximized_allowlist);
        assert_eq!(
            classify(WindowMode::Maximized, &policy, pid),
            Context::Maximized
        );
        assert_eq!(
            classify(WindowMode::Fullscreen, &policy, pid),
            Context::Normal
        );
        assert_eq!(
            classify(WindowMode::Fullscreen, &policy, 0),
            Context::Fullscreen
        );
    }

    #[test]
    fn a_framed_maximized_full_client_needs_shell_confirmation_on_a_taskbar_free_monitor() {
        let borderless_maximized = Foreground {
            style: WS_VISIBLE | WS_POPUP | WS_MAXIMIZE,
            ..borderless()
        };
        for state in [None, Some(QUNS_ACCEPTS_NOTIFICATIONS)] {
            assert!(borderless_maximized.fullscreen(TARGET, BOUNDS, state));
        }
        for frame_style in [WS_CAPTION, WS_THICKFRAME, WS_OVERLAPPEDWINDOW, WS_BORDER] {
            let window = Foreground {
                style: WS_VISIBLE | WS_MAXIMIZE | frame_style,
                ..borderless()
            };
            for state in [
                None,
                Some(QUNS_ACCEPTS_NOTIFICATIONS),
                Some(QUNS_QUIET_TIME),
            ] {
                assert!(!window.fullscreen(TARGET, BOUNDS, state));
            }
            for state in [
                QUNS_RUNNING_D3D_FULL_SCREEN,
                QUNS_PRESENTATION_MODE,
                QUNS_BUSY,
            ] {
                assert!(window.fullscreen(TARGET, BOUNDS, Some(state)));
                assert!(!window.fullscreen(OTHER, PRIMARY, Some(state)));
            }
        }
    }

    #[test]
    fn exclusive_and_presentation_signals_corroborate_only_a_covering_window_on_target() {
        let window = Foreground {
            client: RECT {
                top: BOUNDS.top + 28,
                ..BOUNDS
            },
            ..borderless()
        };
        for state in [
            QUNS_RUNNING_D3D_FULL_SCREEN,
            QUNS_PRESENTATION_MODE,
            QUNS_BUSY,
        ] {
            assert!(window.fullscreen(TARGET, BOUNDS, Some(state)));
            assert!(!window.fullscreen(OTHER, PRIMARY, Some(state)));
        }
        for state in [
            None,
            Some(QUNS_ACCEPTS_NOTIFICATIONS),
            Some(QUNS_QUIET_TIME),
            Some(QUNS_APP),
            Some(QUNS_NOT_PRESENT),
        ] {
            assert!(!window.fullscreen(TARGET, BOUNDS, state));
        }
    }

    #[test]
    fn only_window_self_events_request_a_check_and_location_requires_the_current_root() {
        let hwnd = HWND(std::ptr::without_provenance_mut(1));
        for event in EVENTS {
            for (object, child) in [(OBJID_CARET, 0), (OBJID_CLIENT, 0), (OBJID_WINDOW, 1)] {
                assert!(!window_event(
                    event,
                    object.0,
                    child,
                    hwnd,
                    hwnd,
                    || panic!("queried an unrelated HWND")
                ));
            }
            if event != EVENT_SYSTEM_FOREGROUND {
                assert!(!window_event(
                    event,
                    OBJID_WINDOW.0,
                    0,
                    HWND::default(),
                    HWND::default(),
                    || panic!("queried a null HWND")
                ));
            }
        }
        assert!(window_event(
            EVENT_OBJECT_LOCATIONCHANGE,
            OBJID_WINDOW.0,
            0,
            hwnd,
            HWND::default(),
            || true
        ));
        assert!(!window_event(
            EVENT_OBJECT_LOCATIONCHANGE,
            OBJID_WINDOW.0,
            0,
            hwnd,
            hwnd,
            || false
        ));
        assert!(!window_event(
            EVENT_OBJECT_FOCUS,
            OBJID_WINDOW.0,
            0,
            hwnd,
            hwnd,
            || true
        ));
    }

    #[test]
    fn tracked_button_windows_refresh_on_geometry_or_visibility_without_title_wakeups() {
        assert!(!EVENTS.contains(&EVENT_OBJECT_NAMECHANGE));
        let hwnd = HWND(std::ptr::without_provenance_mut(1));
        assert!(!window_event(
            EVENT_OBJECT_NAMECHANGE,
            OBJID_WINDOW.0,
            0,
            hwnd,
            hwnd,
            || true
        ));
        assert!(!tracked_button_event(
            EVENT_OBJECT_NAMECHANGE,
            OBJID_WINDOW.0,
            0,
            hwnd,
            |_| panic!("title change must not lock tracked owners")
        ));
        for event in [
            EVENT_OBJECT_LOCATIONCHANGE,
            EVENT_OBJECT_HIDE,
            EVENT_OBJECT_CLOAKED,
            EVENT_OBJECT_DESTROY,
        ] {
            assert!(tracked_button_event(event, OBJID_WINDOW.0, 0, hwnd, |h| h == 1));
            assert!(!tracked_button_event(
                event,
                OBJID_WINDOW.0,
                0,
                hwnd,
                |_| false
            ));
        }
    }

    #[test]
    fn visibility_changes_invalidate_the_sample_even_if_its_window_has_already_disappeared() {
        let previous = HWND(std::ptr::without_provenance_mut(1));
        let next = HWND(std::ptr::without_provenance_mut(2));
        for event in [
            EVENT_OBJECT_CLOAKED,
            EVENT_OBJECT_UNCLOAKED,
            EVENT_OBJECT_HIDE,
            EVENT_OBJECT_SHOW,
            EVENT_SYSTEM_MINIMIZESTART,
            EVENT_SYSTEM_MINIMIZEEND,
            EVENT_SYSTEM_MOVESIZEEND,
        ] {
            assert!(EVENTS.contains(&event));
            assert!(window_event(
                event,
                OBJID_WINDOW.0,
                0,
                previous,
                previous,
                || panic!("queried a retired HWND")
            ));
            assert!(window_event(
                event,
                OBJID_WINDOW.0,
                0,
                next,
                previous,
                || true
            ));
            assert!(!window_event(
                event,
                OBJID_WINDOW.0,
                0,
                next,
                previous,
                || false
            ));
        }
        assert!(EVENTS.contains(&EVENT_OBJECT_DESTROY));
        for (hwnd, accepted) in [(previous, true), (next, false)] {
            assert_eq!(
                window_event(
                    EVENT_OBJECT_DESTROY,
                    OBJID_WINDOW.0,
                    0,
                    hwnd,
                    previous,
                    || panic!("queried a destroyed HWND")
                ),
                accepted
            );
        }
    }

    #[test]
    fn null_stale_and_rapid_foreground_changes_post_one_fresh_check() -> Result<(), Error> {
        // Feed only synthetic callbacks on a fresh thread with a private destination.
        thread::spawn(|| -> Result<(), Error> {
            let _desktop = crate::native::init_desktop()?;
            let receiver = Window::new(
                w!("Island foreground test"),
                WINDOW_EX_STYLE(0),
                RECT::default(),
            )?;
            let state = Arc::new(HookState::default());
            let previous = HWND(std::ptr::without_provenance_mut(1));
            let next = HWND(std::ptr::without_provenance_mut(2));
            state
                .sampled_foreground
                .store(previous.0, Ordering::Release);
            DESTINATION.with(|dest| assert!(dest.set((receiver.0, state.clone())).is_ok()));
            let mut msg = MSG::default();
            for first in [HWND::default(), previous, next] {
                for (event, source) in [
                    (EVENT_OBJECT_DESTROY, previous),
                    (EVENT_SYSTEM_FOREGROUND, first),
                    (EVENT_SYSTEM_FOREGROUND, next),
                    (EVENT_SYSTEM_FOREGROUND, previous),
                ] {
                    // SAFETY: The callback receives scalar test identities and only posts to our HWND.
                    unsafe {
                        win_event(
                            HWINEVENTHOOK::default(),
                            event,
                            source,
                            OBJID_WINDOW.0,
                            CHILDID_SELF as i32,
                            0,
                            0,
                        )
                    };
                    assert!(state.pending.load(Ordering::Acquire));
                    assert_eq!(
                        state.check_order.load(Ordering::Acquire),
                        event == EVENT_SYSTEM_FOREGROUND
                    );
                    assert_eq!(
                        state.switched.load(Ordering::Acquire),
                        event == EVENT_SYSTEM_FOREGROUND
                    );
                }
                // SAFETY: Only drain CHECK messages for this thread's own receiver.
                unsafe {
                    assert!(
                        PeekMessageW(&mut msg, Some(receiver.0), CHECK, CHECK, PM_REMOVE).as_bool()
                    );
                    assert_eq!((msg.wParam, msg.lParam), (WPARAM(0), LPARAM(0)));
                    assert!(
                        !PeekMessageW(&mut msg, Some(receiver.0), CHECK, CHECK, PM_REMOVE)
                            .as_bool()
                    );
                }
                state.pending.store(false, Ordering::Release);
                state.check_order.store(false, Ordering::Release);
                state.switched.store(false, Ordering::Release);
            }
            // 只等被礼让的任务栏线程；即使弹窗已销毁，也复核一次 Z 序但不算切换前台。
            for event in [EVENT_SYSTEM_MENUPOPUPEND, EVENT_SYSTEM_MENUEND] {
                assert!(EVENTS.contains(&event));
                state.taskbar_menu_thread.store(42, Ordering::Release);
                for thread in [7, 42] {
                    // SAFETY: 模拟异步菜单结束，回调只向测试自有窗口投递消息。
                    unsafe {
                        win_event(
                            HWINEVENTHOOK::default(),
                            event,
                            HWND::default(),
                            0,
                            0,
                            thread,
                            0,
                        );
                    }
                    assert_eq!(
                        state.check_order.swap(false, Ordering::AcqRel),
                        thread == 42
                    );
                    assert!(!state.switched.load(Ordering::Acquire));
                }
                // SAFETY: 只取出测试接收窗的复核消息。
                assert!(
                    unsafe { PeekMessageW(&mut msg, Some(receiver.0), CHECK, CHECK, PM_REMOVE) }
                        .as_bool()
                );
                state.pending.store(false, Ordering::Release);
            }
            Ok(())
        })
        .join()
        .unwrap()
    }

    #[test]
    fn top_bar_lifecycle_and_popup_close_events_request_order_checks() -> Result<(), Error> {
        let _desktop = crate::native::init_desktop()?;
        let popup = Window::new(w!("Top bar popup"), WINDOW_EX_STYLE(0), RECT::default())?;
        let (tid, pid) = window_owner(popup.0);
        assert!(tid != 0 && pid != 0);
        let owner = (u64::from(tid) << 32) | u64::from(pid);
        let destroyed = HWND(std::ptr::without_provenance_mut(42));
        for event in [
            EVENT_OBJECT_HIDE,
            EVENT_OBJECT_CLOAKED,
            EVENT_OBJECT_DESTROY,
        ] {
            assert!(!top_bar_event(event, OBJID_WINDOW.0, 0, popup.0, tid, 0));
            assert!(top_bar_event(event, OBJID_WINDOW.0, 0, popup.0, 0, owner));
            assert!(top_bar_event(
                event,
                OBJID_WINDOW.0,
                0,
                destroyed,
                tid,
                owner
            ));
            assert!(!top_bar_event(
                event,
                OBJID_WINDOW.0,
                0,
                destroyed,
                tid.wrapping_add(1),
                owner
            ));
            assert!(!top_bar_event(
                event,
                OBJID_CLIENT.0,
                0,
                popup.0,
                tid,
                owner
            ));
            assert!(!top_bar_event(
                event,
                OBJID_WINDOW.0,
                0,
                HWND::default(),
                tid,
                owner
            ));
        }
        assert!(!top_bar_event(
            EVENT_OBJECT_SHOW,
            OBJID_WINDOW.0,
            0,
            popup.0,
            tid,
            owner
        ));
        let bar_like = Window::new(
            w!("Generic framework bar"),
            WINDOW_EX_STYLE(0),
            RECT {
                left: 0,
                top: 0,
                right: 1200,
                bottom: 36,
            },
        )?;
        assert!(top_bar_event(
            EVENT_OBJECT_SHOW,
            OBJID_WINDOW.0,
            0,
            bar_like.0,
            tid,
            0
        ));
        Ok(())
    }
}
