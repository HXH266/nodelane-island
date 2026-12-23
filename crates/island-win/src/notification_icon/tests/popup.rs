use super::*;

#[test]
fn tray_menu_keyboard_dismiss_and_reopen() -> Result<(), Error> {
    on_private_desktop(|desktop| {
        let _apartment = init_desktop()?;
        let (tx, rx) = mpsc::channel();
        let mut native = std::env::var_os("ISLAND_TRAY_SHOTS").is_some();
        let icon = private_icon(
            desktop,
            move || {
                let mut rows = vec![NotificationMenuItem::Banner { paused: false }];
                for (i, label) in [
                    "插件与偏好",
                    "暂停显示",
                    "重载全部插件",
                    "编辑 config.toml",
                    "退出 NodeLane Island",
                ]
                .into_iter()
                .enumerate()
                {
                    rows.push(NotificationMenuItem::Command {
                        id: NonZeroU16::new(i as u16 + 1).unwrap(),
                        label: label.into(),
                        checked: false,
                        default: i == 0,
                    });
                }
                if native {
                    native = false;
                    rows.remove(0);
                    rows.swap(1, 2);
                    if let NotificationMenuItem::Command { label, .. } = &mut rows[0] {
                        *label = "打开插件与偏好".into()
                    }
                    for i in [4, 3, 1] {
                        rows.insert(i, NotificationMenuItem::Separator);
                    }
                }
                rows
            },
            move |event| tx.send(event).unwrap(),
        )?;
        let activation = icon.activation();
        let owner = HWND(activation.target().unwrap() as _);
        if let Some(dir) = std::env::var_os("ISLAND_TRAY_SHOTS") {
            wait_for_popup(owner)?;
            // SAFETY: 只查找私有桌面上测试线程创建的系统菜单。
            let menu = unsafe { FindWindowW(w!("#32768"), None)? };
            capture(menu, &Path::new(&dir).join("before.png"))?;
            activation.activate()?;
            assert_eq!(
                rx.recv_timeout(TIMEOUT).unwrap(),
                NotificationEvent::Activate
            );
        }
        if super::super::popup::high_contrast() {
            return icon.stop();
        }
        let open = || -> Result<HWND, Error> {
            post(
                owner,
                CALLBACK,
                WPARAM(0x00400040),
                notification(WM_CONTEXTMENU),
            )?;
            let end = Instant::now() + TIMEOUT;
            loop {
                // SAFETY: 仅观察私有桌面内的弹窗，等待首个原生按钮获得焦点。
                unsafe {
                    if let Ok(hwnd) = FindWindowW(w!("Static"), w!("NodeLane Island")) {
                        let mut info = GUITHREADINFO {
                            cbSize: size_of::<GUITHREADINFO>() as _,
                            ..Default::default()
                        };
                        GetGUIThreadInfo(GetWindowThreadProcessId(owner, None), &mut info)?;
                        if info.hwndActive == hwnd && info.hwndFocus == GetDlgItem(Some(hwnd), 1)? {
                            return Ok(hwnd);
                        }
                    }
                }
                assert!(Instant::now() < end, "tray popup missing");
                thread::yield_now();
            }
        };
        let popup = open()?;
        if let Some(dir) = std::env::var_os("ISLAND_TRAY_SHOTS") {
            capture(popup, &Path::new(&dir).join("after.png"))?;
        }
        for key in [VK_DOWN, VK_RETURN] {
            post(popup, WM_KEYDOWN, WPARAM(key.0 as _), LPARAM(1))?;
        }
        assert_eq!(
            rx.recv_timeout(TIMEOUT).unwrap(),
            NotificationEvent::Menu(NonZeroU16::new(2).unwrap())
        );
        let popup = open()?;
        post(popup, WM_ACTIVATE, WPARAM(0), LPARAM(0))?;
        activation.activate()?;
        assert_eq!(
            rx.recv_timeout(TIMEOUT).unwrap(),
            NotificationEvent::Activate
        );
        open()?;
        icon.stop()
    })
}

fn capture(hwnd: HWND, path: &Path) -> Result<(), Error> {
    // SAFETY: 同步打印私有桌面的测试窗口。位图按窗口尺寸分配，读取前先从内存 DC 移出。
    unsafe {
        let mut r = RECT::default();
        GetWindowRect(hwnd, &mut r)?;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        assert!(w > 0 && h > 0);
        let dc = CreateCompatibleDC(None);
        let mut info = BITMAPINFO::default();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as _,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let old = SelectObject(dc, bitmap.into());
        SendMessageW(
            hwnd,
            WM_PRINT,
            Some(WPARAM(dc.0 as _)),
            Some(LPARAM(
                (PRF_CLIENT | PRF_CHILDREN | PRF_NONCLIENT | PRF_ERASEBKGND) as _,
            )),
        );
        let _ = GdiFlush();
        SelectObject(dc, old);
        let mut bgra = std::slice::from_raw_parts(bits.cast::<u8>(), (w * h * 4) as usize).to_vec();
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        for p in bgra.chunks_exact_mut(4) {
            p[3] = 255;
        }
        crate::probe::write_png(
            path,
            crate::Pixels {
                left: 0,
                top: 0,
                width: w as _,
                height: h as _,
                bgra,
            },
        )
    }
}
