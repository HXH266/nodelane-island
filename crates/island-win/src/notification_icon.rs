//! A notification-area icon with its own blocking Win32 message pump.

mod open;
mod popup;
mod shell;
#[cfg(test)]
mod tests;

use crate::{
    Error,
    native::{Window, init_desktop},
};
pub use open::{launch_and_wait_ready, open_path, open_text_file};
use shell::ShellIcon;
use std::{
    cell::Cell,
    ffi::OsString,
    num::NonZeroU16,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, mpsc},
    thread::{self, JoinHandle},
};
use windows::{
    Win32::{
        Foundation::*,
        System::{
            LibraryLoader::GetModuleHandleW, SystemInformation::GetTickCount64,
            Threading::GetCurrentThreadId,
        },
        UI::{
            Input::{Ime::ImmDisableIME, KeyboardAndMouse::GetDoubleClickTime},
            Shell::{NIN_SELECT, NINF_KEY},
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

pub(crate) const CLASS: PCWSTR = w!("Island.NotificationIcon");
const CALLBACK: u32 = WM_APP + 1;
const ACTIVATE: u32 = WM_APP + 2;
const ICON_ID: u16 = 1;
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

// WM_COPYDATA 的 COPYDATASTRUCT；载荷是无终止符的 UTF-16，长度以字节计。
#[repr(C)]
struct CopyData {
    tag: usize,
    bytes: u32,
    path: *const u16,
}
const IMPORT: usize = u32::from_le_bytes(*b"ISLP") as usize;

pub(crate) fn send_import(hwnd: HWND, path: &Path) -> Result<(), Error> {
    let path = HSTRING::from(path);
    let bytes = u16::try_from(path.len() * 2).map_err(|_| Error::Check("插件包路径过长"))?;
    let data = CopyData {
        tag: IMPORT,
        bytes: u32::from(bytes),
        path: path.as_ptr(),
    };
    let mut accepted = 0;
    // SAFETY: 两块存储在同步发送期间有效；USER32 负责跨进程复制，托盘卡住时限时返回。
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM((&raw const data) as isize),
            SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
            3000,
            Some(&mut accepted),
        )
    };
    if sent.0 == 0 || accepted == 0 {
        return Err(Error::Check("未能向托盘转交插件包路径"));
    }
    Ok(())
}

/// 命令按显示顺序排列；托盘标题为原生菜单之外的可选增强。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotificationMenuItem {
    Banner {
        paused: bool,
    },
    Separator,
    Command {
        id: NonZeroU16,
        label: String,
        checked: bool,
        default: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotificationEvent {
    Activate,
    Import(PathBuf),
    Menu(NonZeroU16),
}

/// May outlive the icon. Closing the owning window revokes all copies.
#[derive(Clone)]
pub struct NotificationActivation(Arc<Mutex<Option<usize>>>);

impl NotificationActivation {
    fn target(&self) -> MutexGuard<'_, Option<usize>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Queues the same primary action as selecting the icon.
    pub fn activate(&self) -> Result<(), Error> {
        let target = self.target();
        let hwnd = target.ok_or(Error::Check("notification icon is closed"))?;
        // SAFETY: The guard excludes HWND destruction or reuse until this scalar post returns.
        unsafe { PostMessageW(Some(HWND(hwnd as _)), ACTIVATE, WPARAM(0), LPARAM(0))? };
        Ok(())
    }
}

pub struct NotificationIcon {
    activation: NotificationActivation,
    worker: Option<JoinHandle<Result<(), Error>>>,
}

impl NotificationIcon {
    /// Starts a hidden top-level tool window. If Explorer is still starting, the
    /// thread accepts activations immediately and adds the icon on TaskbarCreated.
    /// Both callbacks run serially on this thread and should return promptly.
    pub fn spawn(
        tooltip: &str,
        menu: impl FnMut() -> Vec<NotificationMenuItem> + Send + 'static,
        on_event: impl FnMut(NotificationEvent) + Send + 'static,
    ) -> Result<Self, Error> {
        let tooltip = shell::tooltip(tooltip)?;
        let (ready, started) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("Notification icon".into())
            .spawn(move || run(tooltip, ready, menu, on_event))?;
        match started.recv() {
            Ok(activation) => Ok(Self {
                activation,
                worker: Some(worker),
            }),
            Err(_) => {
                join(worker)?;
                Err(Error::Check("notification thread stopped during setup"))
            }
        }
    }

    pub fn activation(&self) -> NotificationActivation {
        self.activation.clone()
    }

    /// Dismisses the popup, waits for the current callback and joins the thread.
    /// From its own callback this requests shutdown and returns a self-join error.
    pub fn stop(mut self) -> Result<(), Error> {
        self.shutdown()
    }

    fn shutdown(&mut self) -> Result<(), Error> {
        let Some(worker) = &self.worker else {
            return Ok(());
        };
        let on_worker = worker.thread().id() == thread::current().id();
        {
            let mut target = self.activation.target();
            if let Some(raw) = *target {
                let hwnd = HWND(raw as _);
                if on_worker {
                    *target = None;
                    drop(target);
                    REQUESTS.with(|requests| requests.receive(hwnd, Request::Close));
                } else {
                    // SAFETY: The guard pins the receiving HWND. Cross-thread
                    // notification is asynchronous and reaches native modal loops.
                    unsafe { SendNotifyMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0))? };
                    *target = None;
                }
            }
        }
        let worker = self.worker.take().expect("worker checked above");
        if on_worker {
            return Err(Error::Check("notification thread cannot join itself"));
        }
        join(worker)
    }
}

impl Drop for NotificationIcon {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

fn join(worker: JoinHandle<Result<(), Error>>) -> Result<(), Error> {
    worker
        .join()
        .map_err(|_| Error::Check("notification thread panicked"))?
}

struct MessageWindow {
    window: Window,
    activation: NotificationActivation,
}

impl MessageWindow {
    fn new() -> Result<Self, Error> {
        // SAFETY: The class and procedure have process lifetime. No parent,
        // WS_VISIBLE or HWND_MESSAGE: this hidden window receives broadcasts.
        let window = unsafe {
            let instance = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                hInstance: instance,
                lpszClassName: CLASS,
                lpfnWndProc: Some(window_proc),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(windows::core::Error::from_thread().into());
            }
            Window(CreateWindowExW(
                WS_EX_TOOLWINDOW,
                CLASS,
                None,
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )?)
        };
        let activation = NotificationActivation(Arc::new(Mutex::new(Some(window.0.0 as usize))));
        Ok(Self { window, activation })
    }
}

impl Drop for MessageWindow {
    fn drop(&mut self) {
        // Revoke all senders before Window's same-thread DestroyWindow, also on unwind.
        *self.activation.target() = None;
    }
}

// Each icon has one OS thread. The procedure only latches requests; Rust callbacks,
// Shell calls and menu tracking belong to the outer loop, outside DispatchMessageW.
#[derive(Default)]
struct Requests {
    taskbar_created: Cell<u32>,
    closing: Cell<bool>,
    restore: Cell<bool>,
    activations: Cell<usize>,
    import: Cell<Option<PathBuf>>,
    menu_at: Cell<Option<POINT>>,
    in_menu: Cell<bool>,
    click: Cell<(Click, u64)>,
}

thread_local! {
    static REQUESTS: Requests = Requests::default();
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Click {
    #[default]
    Ready,
    Pressed,
    Reported(u32),
    Complete,
    Double,
}

enum Request {
    Close,
    Restore,
    Activate,
    Menu(POINT),
}

impl Requests {
    fn decode(&self, msg: u32, w: WPARAM, l: LPARAM) -> Option<Request> {
        match msg {
            WM_CLOSE => Some(Request::Close),
            WM_ENDSESSION if w.0 != 0 => Some(Request::Close),
            WM_DPICHANGED => Some(Request::Restore),
            ACTIVATE => Some(Request::Activate),
            WM_CONTEXTMENU => Some(Request::Menu(point(l.0 as usize))),
            CALLBACK if (l.0 >> 16) as u16 == ICON_ID => match u32::from(l.0 as u16) {
                WM_CONTEXTMENU => Some(Request::Menu(point(w.0))),
                NIN_KEYSELECT => Some(Request::Activate),
                event @ (WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | NIN_SELECT) => {
                    // SAFETY: These queries have no pointer arguments. For a sent shell
                    // notification there is no queued MSG.time; stamp its arrival instead.
                    let (time, interval) = unsafe {
                        let now = GetTickCount64();
                        let time = if InSendMessageEx(None) == ISMEX_NOSEND {
                            queued_time(now, GetMessageTime() as u32)
                        } else {
                            now
                        };
                        (time, GetDoubleClickTime())
                    };
                    self.mouse_click(event, time, interval)
                        .then_some(Request::Activate)
                }
                _ => None,
            },
            _ if msg != 0 && msg == self.taskbar_created.get() => Some(Request::Restore),
            _ => None,
        }
    }

    fn mouse_click(&self, event: u32, time: u64, interval: u32) -> bool {
        let (mut previous, last) = self.click.get();
        // Keep an actual held button until release. Only duplicate reports expire.
        if previous != Click::Pressed && time.abs_diff(last) > u64::from(interval) {
            previous = Click::Ready;
        }
        let (next, activate) = match event {
            WM_LBUTTONDOWN => (Click::Pressed, false),
            WM_LBUTTONDBLCLK => (
                Click::Double,
                matches!(previous, Click::Ready | Click::Pressed),
            ),
            // Explorer may report either or both releases, in either order.
            _ if matches!(previous, Click::Reported(first) if first != event) => {
                (Click::Complete, false)
            }
            WM_LBUTTONUP if matches!(previous, Click::Pressed | Click::Double) => {
                (Click::Reported(event), previous == Click::Pressed)
            }
            WM_LBUTTONUP => return false,
            NIN_SELECT => (Click::Reported(event), previous != Click::Double),
            _ => unreachable!("only left-button and Shell selection messages enter mouse_click"),
        };
        self.click.set((next, time));
        activate
    }

    fn receive(&self, hwnd: HWND, request: Request) {
        if self.closing.get() {
            return;
        }
        match request {
            Request::Close => self.closing.set(true),
            Request::Restore => {
                self.click.take();
                self.restore.set(true);
            }
            Request::Activate => self
                .activations
                .set(self.activations.get().saturating_add(1)),
            Request::Menu(_) if self.in_menu.get() => return,
            Request::Menu(point) => {
                self.click.take();
                self.menu_at.set(Some(point));
            }
        }
        if !matches!(request, Request::Menu(_)) {
            self.menu_at.set(None);
            if self.in_menu.get() {
                // SAFETY: Dismiss tracking on its owning thread. Its HMENU and
                // owner window remain alive until TrackPopupMenu has returned.
                unsafe {
                    let _ = EndMenu();
                }
            }
        }
        // SAFETY: GetMessageW can dispatch a *sent* message and go back to sleep.
        // A posted wake makes it return; a nested loop may eat the wake but the
        // request stays latched until the outer pump handles it.
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        }
    }

    fn interrupted(&self) -> bool {
        self.closing.get() || self.activations.get() != 0 || self.restore.get()
    }
}

// MSG.time is the low DWORD of the uptime clock. Recover its epoch even if
// the thread dequeues it just after rollover or the last click was weeks ago.
fn queued_time(now: u64, message_time: u32) -> u64 {
    let age = (now as u32).wrapping_sub(message_time);
    now.saturating_sub(u64::from(age))
}

fn point(packed: usize) -> POINT {
    POINT {
        x: i32::from(packed as i16),
        y: i32::from((packed >> 16) as i16),
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    REQUESTS.with(|requests| {
        if msg == WM_COPYDATA && l.0 != 0 && !requests.closing.get() {
            // SAFETY: USER32 在 WM_COPYDATA 返回前保留结构和对应字节；校验后只留下路径副本。
            let data = unsafe { &*(l.0 as *const CopyData) };
            if data.tag != IMPORT
                || data.path.is_null()
                || !data.path.is_aligned()
                || !(2..=65_534).contains(&data.bytes)
                || !data.bytes.is_multiple_of(2)
            {
                return LRESULT(0);
            }
            // SAFETY: 仅借用消息中非空、长度已验证的 UTF-16 缓冲区。
            let units = unsafe { std::slice::from_raw_parts(data.path, data.bytes as usize / 2) };
            let path = PathBuf::from(OsString::from_wide(units));
            if !crate::preferences::is_package_path(&path) {
                return LRESULT(0);
            }
            // 与偏好窗口相同，只保留尚未消费的最后一次导入。
            if requests.import.replace(Some(path)).is_none() {
                requests.receive(hwnd, Request::Activate);
            }
            return LRESULT(1);
        }
        if let Some(request) = requests.decode(msg, w, l) {
            requests.receive(hwnd, request);
            LRESULT(0)
        } else {
            // SAFETY: USER32 supplies the original live window and message arguments.
            unsafe { DefWindowProcW(hwnd, msg, w, l) }
        }
    })
}

fn run(
    tooltip: [u16; 128],
    ready: mpsc::SyncSender<NotificationActivation>,
    mut menu: impl FnMut() -> Vec<NotificationMenuItem>,
    mut on_event: impl FnMut(NotificationEvent),
) -> Result<(), Error> {
    // 托盘菜单只用导航键。避免销毁最后一个窗口时同步等待私有桌面的文本服务退出。
    // SAFETY: 只在专用托盘线程创建首个窗口前禁用该线程的默认输入法。
    unsafe {
        let _ = ImmDisableIME(GetCurrentThreadId());
    }
    let _desktop = init_desktop()?;
    // SAFETY: The registered broadcast name is a static NUL-terminated string.
    let created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    if created == 0 {
        return Err(windows::core::Error::from_thread().into());
    }
    REQUESTS.with(|requests| {
        requests.taskbar_created.set(created);
        let owner = MessageWindow::new()?;
        let hwnd = owner.window.0;
        // SAFETY: Only scalar shell notifications are admitted to this specific
        // window so a normal-integrity Explorer can also reach an elevated owner.
        unsafe {
            ChangeWindowMessageFilterEx(hwnd, created, MSGFLT_ALLOW, None)?;
            ChangeWindowMessageFilterEx(hwnd, CALLBACK, MSGFLT_ALLOW, None)?;
        }
        let mut icon = ShellIcon::new(hwnd, tooltip)?;
        icon.install();
        if ready.send(owner.activation.clone()).is_err() {
            return Ok(());
        }
        let mut msg = MSG::default();
        while !requests.closing.get() {
            if requests.restore.take() {
                icon.restore();
            } else if let Some(remaining) = requests.activations.get().checked_sub(1) {
                requests.activations.set(remaining);
                use NotificationEvent::{Activate, Import};
                on_event(requests.import.take().map_or(Activate, Import));
            } else if let Some(point) = requests.menu_at.take() {
                requests.in_menu.set(true);
                let selection = icon.popup(point, &menu(), requests);
                requests.in_menu.set(false);
                match selection {
                    Ok(Some(id)) if !requests.interrupted() => {
                        on_event(NotificationEvent::Menu(id))
                    }
                    Err(error) => tracing::warn!(%error, "notification menu failed"),
                    _ => {}
                }
            } else {
                // SAFETY: This thread owns the queue and MSG. The unfiltered GetMessageW
                // blocks indefinitely at idle and returns zero for WM_QUIT.
                unsafe {
                    match GetMessageW(&mut msg, None, 0, 0).0 {
                        -1 => return Err(windows::core::Error::from_thread().into()),
                        0 => break,
                        _ => {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                }
            }
        }
        Ok(())
    })
}
