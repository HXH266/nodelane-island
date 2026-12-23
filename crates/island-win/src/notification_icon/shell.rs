use super::{CALLBACK, ICON_ID, NotificationMenuItem, Requests};
use crate::Error;
use std::num::NonZeroU16;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, WPARAM},
        UI::{HiDpi::*, Shell::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, Owned, PCWSTR},
};

pub(super) fn tooltip(text: &str) -> Result<[u16; 128], Error> {
    let mut tip = [0; 128];
    for (index, unit) in text.encode_utf16().enumerate() {
        if unit == 0 || index == tip.len() - 1 {
            return Err(Error::Check(
                "notification tooltip must fit 127 UTF-16 units without NUL",
            ));
        }
        tip[index] = unit;
    }
    Ok(tip)
}

pub(super) struct ShellIcon {
    data: NOTIFYICONDATAW,
    // DestroyIcon runs after Drop has removed the Shell registration.
    icon: Owned<HICON>,
}

fn small_icon(hwnd: HWND) -> Result<Owned<HICON>, Error> {
    // SAFETY: This live PMv2 window belongs to the notification thread.
    let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForWindow(hwnd)) };
    application_icon(size)
}

pub(super) fn application_icon(size: i32) -> Result<Owned<HICON>, Error> {
    // 测试程序没有链接宿主的资源表，改从同一份多尺寸 ICO 加载。
    #[cfg(test)]
    let path = HSTRING::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../island/island.ico"));
    #[cfg(test)]
    let (module, icon, flags) = (None, &path, LR_LOADFROMFILE);
    #[cfg(not(test))]
    // SAFETY: 主模块随进程存活，低位整数标识 island.rc 的图标资源。
    let module = Some(unsafe { super::GetModuleHandleW(None)? }.into());
    #[cfg(not(test))]
    let (icon, flags) = (PCWSTR(1 as _), LR_DEFAULTCOLOR);
    // SAFETY: 加载非共享图标，Owned 在托盘移除后调用 DestroyIcon。
    unsafe {
        let handle = LoadImageW(module, icon, IMAGE_ICON, size, size, flags)?;
        Ok(Owned::new(HICON(handle.0)))
    }
}

impl ShellIcon {
    pub(super) fn new(hwnd: HWND, tooltip: [u16; 128]) -> Result<Self, Error> {
        let icon = small_icon(hwnd)?;
        let data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: u32::from(ICON_ID),
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: CALLBACK,
            hIcon: *icon,
            szTip: tooltip,
            Anonymous: NOTIFYICONDATAW_0 {
                uVersion: NOTIFYICON_VERSION_4,
            },
            ..Default::default()
        };
        Ok(Self { data, icon })
    }

    pub(super) fn restore(&mut self) {
        // TaskbarCreated can also mean the primary DPI changed. Rasterize at
        // its current small-icon size; keep the old HICON live during replacement.
        match small_icon(self.data.hWnd) {
            Ok(replacement) => {
                self.data.hIcon = *replacement;
                self.install();
                self.icon = replacement;
            }
            Err(error) => {
                tracing::warn!(%error, "restoring notification icon at its previous size");
                self.install();
            }
        }
    }

    pub(super) fn install(&self) {
        // SAFETY: All handles and the initialized inline tooltip remain live.
        // A duplicate TaskbarCreated (e.g. a DPI change) may find the old entry.
        unsafe {
            if !Shell_NotifyIconW(NIM_ADD, &self.data).as_bool()
                && !Shell_NotifyIconW(NIM_MODIFY, &self.data).as_bool()
            {
                tracing::warn!("notification area unavailable; waiting for TaskbarCreated");
            } else if !Shell_NotifyIconW(NIM_SETVERSION, &self.data).as_bool() {
                let _ = Shell_NotifyIconW(NIM_DELETE, &self.data);
                tracing::warn!("notification area rejected VERSION_4; waiting for TaskbarCreated");
            }
        }
    }

    fn menu_anchor(&self, point: POINT) -> Result<POINT, Error> {
        if point != (POINT { x: -1, y: -1 }) {
            return Ok(point);
        }
        let id = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: self.data.hWnd,
            uID: self.data.uID,
            ..Default::default()
        };
        // SAFETY: Keyboard context requests can omit the point; query the bounds
        // of this registration, then the cursor if Explorer has lost the icon.
        unsafe {
            if let Ok(rect) = Shell_NotifyIconGetRect(&id) {
                Ok(POINT {
                    x: (rect.left + rect.right) / 2,
                    y: (rect.top + rect.bottom) / 2,
                })
            } else {
                let mut cursor = POINT::default();
                GetCursorPos(&mut cursor)?;
                Ok(cursor)
            }
        }
    }

    pub(super) fn popup(
        &self,
        point: POINT,
        items: &[NotificationMenuItem],
        requests: &Requests,
    ) -> Result<Option<NonZeroU16>, Error> {
        if items.is_empty() || requests.interrupted() {
            return Ok(None);
        }
        let anchor = self.menu_anchor(point)?;
        let hwnd = self.data.hWnd;
        if let [NotificationMenuItem::Banner { paused }, commands @ ..] = items
            && !super::popup::high_contrast()
        {
            match super::popup::show(hwnd, anchor, commands, *paused, requests) {
                Ok(id) => return Ok(id),
                Err(error) => tracing::warn!(%error, "falling back to native notification menu"),
            }
        }
        let menu = build_menu(items)?;
        // SAFETY: The menu and its owner stay live through the nested message
        // loop. The window procedure only latches work and may call EndMenu.
        unsafe {
            let align = if GetSystemMetrics(SM_MENUDROPALIGNMENT) == 0 {
                TPM_LEFTALIGN
            } else {
                TPM_RIGHTALIGN
            };
            let _ = SetForegroundWindow(hwnd);
            if requests.interrupted() {
                return Ok(None);
            }
            // With TPM_RETURNCMD the BOOL carries the full command ID; keep its integer value.
            let selection = TrackPopupMenu(
                *menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | align,
                anchor.x,
                anchor.y,
                None,
                hwnd,
                None,
            );
            // The Shell requires a benign posted message after tracking to make
            // subsequent popups dismiss normally on an outside click.
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let id = NonZeroU16::new(selection.0 as u16);
            if id.is_none() && !requests.interrupted() && GetForegroundWindow() == hwnd {
                let _ = Shell_NotifyIconW(NIM_SETFOCUS, &self.data);
            }
            Ok(id)
        }
    }
}

impl Drop for ShellIcon {
    fn drop(&mut self) {
        // SAFETY: The (HWND, uID) pair is private to this still-live window.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data);
        }
    }
}

pub(super) fn build_menu(items: &[NotificationMenuItem]) -> Result<Owned<HMENU>, Error> {
    // SAFETY: CreatePopupMenu transfers ownership. AppendMenuW copies its string
    // synchronously; the standalone menu is destroyed on every return path.
    unsafe {
        let menu = Owned::new(CreatePopupMenu()?);
        for item in items {
            match item {
                NotificationMenuItem::Banner { .. } => continue,
                NotificationMenuItem::Separator => {
                    AppendMenuW(*menu, MF_SEPARATOR, 0, PCWSTR::null())?
                }
                NotificationMenuItem::Command {
                    id,
                    label,
                    checked,
                    default,
                } => {
                    if label.contains('\0') {
                        return Err(Error::Check("notification menu label contains NUL"));
                    }
                    let flags = if *checked { MF_CHECKED } else { MF_UNCHECKED };
                    AppendMenuW(
                        *menu,
                        MF_STRING | flags,
                        usize::from(id.get()),
                        &HSTRING::from(label),
                    )?;
                    if *default {
                        SetMenuDefaultItem(*menu, u32::from(id.get()), 0)?;
                    }
                }
            }
        }
        Ok(menu)
    }
}
