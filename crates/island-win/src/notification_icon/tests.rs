use super::*;
mod popup;
use std::{
    os::windows::io::AsRawHandle,
    path::Path,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Graphics::Gdi::*,
        System::{StationsAndDesktops::*, Threading::WaitForSingleObject},
        UI::{
            HiDpi::GetDpiForWindow,
            Input::{
                Ime::ImmGetDefaultIMEWnd,
                KeyboardAndMouse::{VK_DOWN, VK_RETURN},
            },
            Shell::*,
        },
    },
    core::{HSTRING, Owned},
};

const TIMEOUT: Duration = Duration::from_secs(5);

fn command(id: u16) -> NotificationMenuItem {
    NotificationMenuItem::Command {
        id: NonZeroU16::new(id).unwrap(),
        label: "首选 (&O)".into(),
        checked: true,
        default: true,
    }
}

fn notification(event: u32) -> LPARAM {
    LPARAM(((u32::from(ICON_ID) << 16) | event) as isize)
}

#[test]
fn version_four_selects_once_per_gesture_and_preserves_signed_coordinates() {
    let requests = Requests::default();
    let activations = |events: &[u32]| {
        let state = Requests::default();
        events
            .iter()
            .filter(|&&event| {
                matches!(
                    state.decode(CALLBACK, WPARAM(0), notification(event)),
                    Some(Request::Activate)
                )
            })
            .count()
    };
    for (first, second) in [(WM_LBUTTONUP, NIN_SELECT), (NIN_SELECT, WM_LBUTTONUP)] {
        assert_eq!(activations(&[WM_LBUTTONDOWN, first]), 1);
        assert_eq!(activations(&[WM_LBUTTONDOWN, first, second]), 1);
        assert_eq!(
            activations(&[
                WM_LBUTTONDOWN,
                first,
                second,
                WM_LBUTTONDBLCLK,
                second,
                first
            ]),
            1
        );
        assert_eq!(activations(&[WM_LBUTTONDBLCLK, first, second]), 1);
        assert_eq!(
            activations(&[WM_LBUTTONDOWN, first, WM_LBUTTONDOWN, first]),
            2
        );
        assert_eq!(
            activations(&[first, NIN_KEYSELECT, NIN_KEYSELECT, second]),
            3
        );
    }
    assert_eq!(activations(&[NIN_SELECT, NIN_SELECT]), 2);
    assert!(
        requests
            .decode(CALLBACK, WPARAM(0), LPARAM(NIN_SELECT as isize))
            .is_none()
    );
    assert!(matches!(
        requests.decode(CALLBACK, WPARAM(0xFFF0_FF00), notification(WM_CONTEXTMENU)),
        Some(Request::Menu(POINT { x: -256, y: -16 }))
    ));
}

#[test]
fn independent_gestures_expire_old_reports_on_the_same_window() {
    let state = Requests::default();
    let click = |event, time| state.mouse_click(event, time, 400);
    assert!(!click(WM_LBUTTONDOWN, 10));
    assert!(click(WM_LBUTTONUP, 25));
    assert!(!click(NIN_SELECT, 26));
    assert!(click(WM_LBUTTONDBLCLK, 900));
    assert!(!click(NIN_SELECT, 901));
    assert!(!click(WM_LBUTTONUP, 902));

    assert!(!click(WM_LBUTTONDOWN, 1000));
    assert!(click(WM_LBUTTONUP, 1900)); // holding a button can outlast a double-click
    assert!(click(NIN_SELECT, 2301)); // a later, independent Shell activation
    assert!(!click(WM_LBUTTONUP, 2800)); // released over the icon after a drag from elsewhere

    let rollover = u64::from(u32::MAX) + 1;
    assert!(!click(WM_LBUTTONDOWN, rollover - 30));
    assert!(click(WM_LBUTTONUP, rollover - 20));
    assert_eq!(queued_time(rollover + 11, u32::MAX - 19), rollover - 20);
    assert!(!click(NIN_SELECT, queued_time(rollover + 11, 10)));
    assert!(click(WM_LBUTTONDBLCLK, rollover + 411));
    assert!(click(WM_LBUTTONDBLCLK, 2 * rollover + 411));

    assert!(!click(WM_LBUTTONDOWN, 2 * rollover + 500));
    assert!(click(WM_LBUTTONUP, 2 * rollover + 520));
    assert!(!click(NIN_SELECT, 2 * rollover + 519)); // queued report overtaken by a sent release
}

#[test]
fn native_menu_keeps_order_checked_state_default_and_command_ids() -> Result<(), Error> {
    let id = u16::MAX;
    let menu = shell::build_menu(&[NotificationMenuItem::Separator, command(id)])?;
    // SAFETY: The popup is owned on this test thread and all string storage is writable.
    unsafe {
        assert_eq!(GetMenuItemCount(Some(*menu)), 2);
        assert_ne!(GetMenuState(*menu, 0, MF_BYPOSITION) & MF_SEPARATOR.0, 0);
        assert_eq!(GetMenuItemID(*menu, 1), u32::from(id));
        assert_ne!(GetMenuState(*menu, 1, MF_BYPOSITION) & MF_CHECKED.0, 0);
        assert_eq!(GetMenuDefaultItem(*menu, 1, Default::default()), 1);
        let mut text = [0u16; 32];
        let len = GetMenuStringW(*menu, 1, Some(&mut text), MF_BYPOSITION) as usize;
        assert_eq!(String::from_utf16(&text[..len]).unwrap(), "首选 (&O)");
    }
    Ok(())
}

#[test]
fn rejects_truncated_windows_strings() {
    assert!(open_path(Path::new("")).is_err());
    assert!(open_path(Path::new("valid\0suffix")).is_err());
    assert!(shell::tooltip("tip\0suffix").is_err());
    assert!(shell::tooltip(&"🪟".repeat(64)).is_err());
    assert_eq!(shell::tooltip(&("🪟".repeat(63) + "!")).unwrap()[127], 0);
}

#[test]
fn text_open_falls_back_only_for_the_two_association_errors() -> Result<(), Error> {
    let file = Path::new(r"C:\folder with spaces\中文 & %.toml");
    for status in (0isize..=33).chain([-1, isize::MAX]) {
        let mut calls = 0;
        let result = open::open_text_with(file, |target, args| {
            calls += 1;
            if calls == 1 {
                assert_eq!(target.to_os_string(), file.as_os_str());
                assert!(args.is_none());
                return Ok(status);
            }
            assert_eq!(calls, 2);
            let program = std::path::PathBuf::from(target.to_os_string());
            assert!(program.is_absolute());
            assert_eq!(program.file_name().unwrap(), "notepad.exe");
            assert_eq!(
                args.unwrap().to_string_lossy(),
                r#""C:\folder with spaces\中文 & %.toml""#
            );
            Ok(42)
        });
        let fallback = status == isize::try_from(SE_ERR_NOASSOC).unwrap()
            || status == isize::try_from(SE_ERR_ASSOCINCOMPLETE).unwrap();
        assert_eq!(calls, if fallback { 2 } else { 1 });
        assert_eq!(result.is_ok(), fallback || status > 32);
    }
    let mut attempts = [isize::try_from(SE_ERR_NOASSOC).unwrap(), 5].into_iter();
    let error = open::open_text_with(file, |_, _| Ok(attempts.next().unwrap())).unwrap_err();
    assert!(error.to_string().contains("returned 5"));
    for invalid in ["", "file\0suffix", "file\"suffix"] {
        assert!(
            open::open_text_with(Path::new(invalid), |_, _| panic!(
                "invalid path reached Shell"
            ))
            .is_err()
        );
    }
    Ok(())
}

#[test]
fn text_editor_receives_one_exact_wide_argument() -> Result<(), Error> {
    use std::{
        ffi::OsString,
        os::windows::ffi::{OsStrExt, OsStringExt},
    };
    let mut wide: Vec<_> = r"test folder\&Unicode-".encode_utf16().collect();
    wide.extend([0xd800, u16::from(b'\\')]);
    let path = std::path::PathBuf::from(OsString::from_wide(&wide));
    let expected: Vec<_> = std::path::absolute(&path)?
        .as_os_str()
        .encode_wide()
        .collect();
    open::open_text_with(&path, |_, args| {
        let Some(args) = args else {
            return Ok(SE_ERR_NOASSOC as isize);
        };
        let command: Vec<_> = "notepad.exe "
            .encode_utf16()
            .chain(args.iter().copied())
            .chain([0])
            .collect();
        let mut count = 0;
        // SAFETY: Only parse the terminated local command line. LocalFree owns
        // the returned array and strings together until the assertions finish.
        unsafe {
            let argv = CommandLineToArgvW(PCWSTR(command.as_ptr()), &mut count);
            if argv.is_null() {
                return Err(windows::core::Error::from_thread().into());
            }
            let _argv = Owned::new(HLOCAL(argv.cast()));
            assert_eq!(count, 2);
            assert_eq!((*argv.add(1)).as_wide(), expected);
        }
        Ok(33)
    })
}

fn post(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> Result<(), Error> {
    // SAFETY: Only scalar messages are posted to the fixture's own window.
    unsafe { PostMessageW(Some(hwnd), msg, w, l)? };
    Ok(())
}

struct PrivateDesktop(Owned<HDESK>);

// SAFETY: A desktop is a process handle. Threads may independently attach to
// it; Arc owns the sole CloseDesktop and each thread detaches before release.
unsafe impl Send for PrivateDesktop {}
// SAFETY: Sharing this handle only permits SetThreadDesktop on the calling thread.
unsafe impl Sync for PrivateDesktop {}

impl PrivateDesktop {
    fn enter<T>(&self, action: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
        struct Restore(HDESK);
        impl Drop for Restore {
            fn drop(&mut self) {
                // SAFETY: The action's thread-local windows and hooks have left
                // scope. Restore the borrowed original desktop, including on panic.
                unsafe {
                    let _ = SetThreadDesktop(self.0);
                }
            }
        }
        // SAFETY: This fresh test thread has no windows. The shared owner stays
        // live across attachment, the action and restoration.
        let _restore = unsafe {
            let previous = GetThreadDesktop(GetCurrentThreadId())?;
            SetThreadDesktop(*self.0)?;
            Restore(previous)
        };
        action()
    }
}

fn desktop() -> Result<Arc<PrivateDesktop>, Error> {
    // SAFETY: This new desktop is never switched to the input display. Restore
    // the creating thread and retain the desktop until the fixture thread exits.
    unsafe {
        let id = GetCurrentThreadId();
        let original = GetThreadDesktop(id)?;
        let name = HSTRING::from(format!(
            "Island-notification-test-{}-{id}",
            std::process::id()
        ));
        let result = Owned::new(CreateDesktopW(
            &name,
            None,
            None,
            Default::default(),
            GENERIC_ALL.0,
            None,
        )?);
        SetThreadDesktop(original)?;
        Ok(Arc::new(PrivateDesktop(result)))
    }
}

#[test]
fn delayed_test_worker_retains_desktop_after_controller_timeout() -> Result<(), Error> {
    let controller = desktop()?;
    let weak = Arc::downgrade(&controller);
    let desktop = controller.clone();
    let (release, wait) = mpsc::channel();
    let (entered, observed) = mpsc::channel();
    let worker = thread::spawn(move || {
        wait.recv().unwrap();
        desktop.enter(|| {
            // SAFETY: Query the calling worker's assigned and still-owned desktop.
            assert_eq!(
                unsafe { GetThreadDesktop(GetCurrentThreadId())? },
                *desktop.0
            );
            entered.send(()).unwrap();
            Ok(())
        })
    });
    assert_eq!(
        observed.recv_timeout(Duration::ZERO),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    drop(controller);
    assert!(weak.upgrade().is_some());
    release.send(()).unwrap();
    observed.recv_timeout(TIMEOUT).unwrap();
    worker.join().unwrap()?;
    assert!(weak.upgrade().is_none());
    Ok(())
}

fn wait_for_popup(hwnd: HWND) -> Result<(), Error> {
    post(
        hwnd,
        CALLBACK,
        WPARAM(0x0040_0040),
        notification(WM_CONTEXTMENU),
    )?;
    wait_for_menu_tracking(hwnd, true)
}

fn wait_for_menu_tracking(hwnd: HWND, expected: bool) -> Result<(), Error> {
    // SAFETY: Query the fixture thread by its still-live private HWND.
    let id = unsafe { GetWindowThreadProcessId(hwnd, None) };
    let end = Instant::now() + TIMEOUT;
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    loop {
        // SAFETY: USER32 writes the state of this process's fixture thread.
        unsafe { GetGUIThreadInfo(id, &mut info)? };
        let tracking = info.hwndMenuOwner == hwnd && info.flags.contains(GUI_INMENUMODE);
        if tracking == expected {
            return Ok(());
        }
        assert!(
            Instant::now() < end,
            "native menu tracking did not become {expected}"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn notify_current_dpi(hwnd: HWND) {
    let suggested = RECT::default();
    // SAFETY: Send only to the fixture window, synchronously, with a live suggested
    // RECT and its current DPI on both axes. The desktop's actual scale is untouched.
    unsafe {
        let dpi = GetDpiForWindow(hwnd) as usize;
        SendMessageW(
            hwnd,
            WM_DPICHANGED,
            Some(WPARAM(dpi | (dpi << 16))),
            Some(LPARAM((&raw const suggested) as isize)),
        );
    }
}

fn on_private_desktop(test: fn(Arc<PrivateDesktop>) -> Result<(), Error>) -> Result<(), Error> {
    let desktop = desktop()?;
    let controller = thread::spawn(move || desktop.enter(|| test(desktop.clone())));
    // 从外层约束整个夹具，覆盖同步发消息、stop 和断言失败时的 Drop。
    // SAFETY: JoinHandle 持有线程句柄；超时只让测试失败，各线程仍持有自己的桌面引用。
    let status = unsafe {
        WaitForSingleObject(
            HANDLE(controller.as_raw_handle()),
            TIMEOUT.as_millis() as u32,
        )
    };
    assert_eq!(status, WAIT_OBJECT_0, "notification fixture did not exit");
    controller.join().unwrap()
}

fn private_icon(
    desktop: Arc<PrivateDesktop>,
    menu: impl FnMut() -> Vec<NotificationMenuItem> + Send + 'static,
    on_event: impl FnMut(NotificationEvent) + Send + 'static,
) -> Result<NotificationIcon, Error> {
    let (ready, started) = mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        desktop.enter(|| {
            // SAFETY: The Shell taskbar window must be absent on the new desktop.
            assert!(unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.is_err());
            run(shell::tooltip("Fixture")?, ready, menu, on_event)
        })
    });
    let activation = started
        .recv_timeout(TIMEOUT)
        .expect("notification window ready");
    Ok(NotificationIcon {
        activation,
        worker: Some(worker),
    })
}

#[test]
fn private_tray_accepts_only_local_packages_from_a_second_process() -> Result<(), Error> {
    const DESKTOP: &str = "ISLAND_TEST_IMPORT_DESKTOP";
    const PACKAGE: &str = r"C:\插件 目录\我的 🪟.ISLAND";
    fn ready(name: &str) -> Result<crate::named_objects::Event, Error> {
        crate::named_objects::Event::create(Some(&format!(r"Local\{name}.Ready")), true)
    }
    if let Ok(name) = std::env::var(DESKTOP) {
        let ready = ready(&name)?;
        // SAFETY: 子进程只加入父测试持有的私有桌面，不接触用户托盘。
        let desktop = unsafe {
            PrivateDesktop(Owned::new(OpenDesktopW(
                &HSTRING::from(name),
                Default::default(),
                false,
                GENERIC_ALL.0,
            )?))
        };
        return desktop.enter(|| {
            let forward =
                |path: &str| crate::preferences::allow_activation(&ready, Some(path.as_ref()));
            forward(PACKAGE)?;
            for invalid in [
                r"a.island",
                r"C:a.island",
                r"\\server\share\a.island",
                r"\\?\C:\a.island",
                r"\\.\pipe\a.island",
                r"C:\a.txt:stream.island",
                r"C:\com¹ .island",
                r"C:\NUL\a.island",
                "C:\\a\0.island",
                r"C:\a.island.zip",
            ] {
                assert!(forward(invalid).is_err(), "{invalid:?}");
            }
            Ok(())
        });
    }
    on_private_desktop(|desktop| {
        let mut name = [0u16; 128];
        // SAFETY: 私有桌面句柄在查询期间有效；名称含末尾 NUL，容量按字节传入。
        let name = unsafe {
            GetUserObjectInformationW(
                HANDLE(desktop.0.0),
                UOI_NAME,
                Some(name.as_mut_ptr().cast()),
                size_of_val(&name) as u32,
                None,
            )?;
            PCWSTR(name.as_ptr()).to_string().unwrap()
        };
        let ready = ready(&name)?;
        let child = std::process::Command::new(std::env::current_exe()?)
            .arg("--exact")
            .arg("notification_icon::tests::private_tray_accepts_only_local_packages_from_a_second_process")
            .env(DESKTOP, name)
            .stdout(std::process::Stdio::piped())
            .spawn()?;
        let (send, recv) = mpsc::channel();
        let icon = private_icon(desktop, Vec::new, move |event| send.send(event).unwrap())?;
        ready.signal()?;
        let child = child.wait_with_output()?;
        assert!(child.status.success(), "{child:?}");
        assert_eq!(
            recv.recv_timeout(TIMEOUT).unwrap(),
            NotificationEvent::Import(PACKAGE.into())
        );
        icon.stop()
    })
}

#[test]
fn private_desktop_without_explorer_accepts_activation_and_stops_during_tracking()
-> Result<(), Error> {
    on_private_desktop(private_menu)
}

fn private_menu(desktop: Arc<PrivateDesktop>) -> Result<(), Error> {
    let (events, received) = mpsc::channel();
    let (reenter, nested) = mpsc::channel::<usize>();
    let icon = private_icon(
        desktop,
        move || {
            if let Ok(target) = nested.try_recv() {
                for _ in 0..2 {
                    // SAFETY: Synchronous reentry into the fixture window on its own
                    // thread while the caller is producing the menu snapshot.
                    unsafe {
                        SendMessageW(
                            HWND(target as _),
                            CALLBACK,
                            None,
                            Some(notification(NIN_KEYSELECT)),
                        );
                    }
                }
            }
            vec![command(7)]
        },
        move |event| events.send(event).unwrap(),
    )?;
    let activation = icon.activation();
    let hwnd = HWND(activation.target().unwrap() as _);
    // SAFETY: These read-only queries address the fixture's own hidden tool window.
    unsafe {
        assert_eq!(GetAncestor(hwnd, GA_ROOT), hwnd);
        assert!(!IsWindowVisible(hwnd).as_bool());
        assert_ne!(
            GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0,
            0
        );
    }
    activation.activate()?;
    assert_eq!(
        received.recv_timeout(TIMEOUT).unwrap(),
        NotificationEvent::Activate
    );
    reenter.send(hwnd.0 as usize).unwrap();
    post(hwnd, CALLBACK, WPARAM(0), notification(WM_CONTEXTMENU))?;
    for _ in 0..2 {
        assert_eq!(
            received.recv_timeout(TIMEOUT).unwrap(),
            NotificationEvent::Activate
        );
    }
    wait_for_popup(hwnd)?;
    for key in [VK_DOWN, VK_RETURN] {
        post(hwnd, WM_KEYDOWN, WPARAM(usize::from(key.0)), LPARAM(1))?;
    }
    assert_eq!(
        received.recv_timeout(TIMEOUT).expect("menu selection"),
        NotificationEvent::Menu(NonZeroU16::new(7).unwrap())
    );
    wait_for_popup(hwnd)?;
    activation.activate()?;
    assert_eq!(
        received.recv_timeout(TIMEOUT).unwrap(),
        NotificationEvent::Activate
    );
    wait_for_popup(hwnd)?;
    icon.stop()?;
    assert!(activation.activate().is_err());
    assert!(matches!(
        received.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
    // SAFETY: IsWindow tests the now retired opaque handle.
    assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
    Ok(())
}

#[test]
fn stop_from_own_callback_releases_the_window_after_returning() -> Result<(), Error> {
    on_private_desktop(|desktop| {
        let (handoff, owner) = mpsc::channel::<NotificationIcon>();
        let (stopping, stopped) = mpsc::channel();
        let icon = private_icon(desktop, Vec::new, move |_| {
            stopping.send(owner.recv().unwrap().stop()).unwrap();
        })?;
        let activation = icon.activation();
        let hwnd = HWND(activation.target().unwrap() as _);
        handoff.send(icon).unwrap();
        activation.activate()?;
        assert!(matches!(
            stopped.recv_timeout(TIMEOUT).unwrap(),
            Err(Error::Check("notification thread cannot join itself"))
        ));
        assert!(matches!(
            stopped.recv_timeout(TIMEOUT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        assert!(activation.activate().is_err());
        // SAFETY: The callback was dropped after its window was destroyed.
        assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
        Ok(())
    })
}

#[test]
fn dpi_change_restores_the_private_icon_during_menu_tracking() -> Result<(), Error> {
    assert!(matches!(
        Requests::default().decode(WM_DPICHANGED, WPARAM(0), LPARAM(0)),
        Some(Request::Restore)
    ));
    on_private_desktop(|desktop| {
        let (events, received) = mpsc::channel();
        let icon = private_icon(
            desktop,
            || vec![command(7)],
            move |event| {
                events.send(event).unwrap();
            },
        )?;
        let hwnd = HWND(icon.activation.target().unwrap() as _);
        for _ in 0..2 {
            wait_for_popup(hwnd)?;
            notify_current_dpi(hwnd);
            wait_for_menu_tracking(hwnd, false)?;
            // The outer pump restores the HICON before it delivers this activation.
            icon.activation.activate()?;
            assert_eq!(
                received.recv_timeout(TIMEOUT).unwrap(),
                NotificationEvent::Activate
            );
        }
        // SAFETY: 只检查仍存活的托盘窗口；销毁它不应触发默认输入法窗口的清理。
        assert!(unsafe { ImmGetDefaultIMEWnd(hwnd) }.is_invalid());
        icon.stop()?;
        assert!(matches!(
            received.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
        Ok(())
    })
}

#[test]
#[ignore = "requires Explorer on the test desktop"]
fn taskbar_created_and_dpi_changed_reinstall_only_the_fixture_icon() -> Result<(), Error> {
    let (events, received) = mpsc::channel();
    let icon = NotificationIcon::spawn("Registration fixture", Vec::new, move |event| {
        events.send(event).unwrap();
    })?;
    let hwnd = HWND(icon.activation.target().unwrap() as _);
    let data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: u32::from(ICON_ID),
        ..Default::default()
    };
    // SAFETY: Register a static broadcast name; all stimuli below address only this HWND.
    let created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    for message in [created, WM_DPICHANGED] {
        // SAFETY: Remove only this fixture's registration and verify its absence.
        unsafe {
            assert!(Shell_NotifyIconW(NIM_DELETE, &data).as_bool());
            assert!(!Shell_NotifyIconW(NIM_MODIFY, &data).as_bool());
        }
        if message == WM_DPICHANGED {
            notify_current_dpi(hwnd);
        } else {
            post(hwnd, message, WPARAM(0), LPARAM(0))?;
        }
        post(hwnd, CALLBACK, WPARAM(0), notification(NIN_KEYSELECT))?;
        assert_eq!(
            received.recv_timeout(TIMEOUT).unwrap(),
            NotificationEvent::Activate
        );
        // SAFETY: An empty NIM_MODIFY probes the reinstalled fixture registration.
        assert!(unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool());
    }
    icon.stop()?;
    // SAFETY: The same identity should have been removed on stop.
    assert!(!unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool());
    Ok(())
}

fn draw_on_background(gray: u8) -> Result<crate::Pixels, Error> {
    const WIDTH: i32 = 120;
    const HEIGHT: i32 = 96;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: WIDTH,
            biHeight: -HEIGHT,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    // SAFETY: 32 位自顶向下位图，像素地址仅在位图存活期间使用。
    let bitmap = unsafe {
        Owned::new(CreateDIBSection(
            None,
            &info,
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        )?)
    };
    let pixels = bits.cast::<u32>();
    let bgra = u32::from_le_bytes([gray, gray, gray, 255]);
    let canvas = vec![bgra; (WIDTH * HEIGHT) as usize];
    // Preserve the original 16/24/32px row for comparison with the before PNGs.
    let mut icons = Vec::new();
    for (row, sizes) in [[16, 24, 32], [20, 28, 40]].into_iter().enumerate() {
        let mut x = 8;
        for size in sizes {
            let y = row as i32 * 48 + (48 - size) / 2;
            icons.push((shell::application_icon(size)?, x, y, size));
            x += size + 8;
        }
    }
    // SAFETY: Fill the privately allocated DIB before selection, then draw actual
    // HICONs into its memory DC. Flush and deselect it before reading the pixels.
    let bytes = unsafe {
        pixels.copy_from_nonoverlapping(canvas.as_ptr(), canvas.len());
        let dc = CreateCompatibleDC(None);
        assert!(!dc.is_invalid());
        let old = SelectObject(dc, (*bitmap).into());
        assert!(!old.is_invalid());
        let drawn = icons.iter().try_for_each(|(icon, x, y, size)| {
            DrawIconEx(dc, *x, *y, **icon, *size, *size, 0, None, DI_NORMAL)
        });
        let flushed = GdiFlush().ok();
        SelectObject(dc, old);
        DeleteDC(dc).ok()?;
        drawn?;
        flushed?;
        std::slice::from_raw_parts(pixels.cast::<u8>(), canvas.len() * 4).to_vec()
    };
    let at = |x: i32, y: i32| &bytes[((y * WIDTH + x) * 4) as usize..][..4];
    for (_, x, y, size) in icons {
        // 检查透明圆角、黑底以及 N 的两根竖笔和中部斜笔。
        // 最小尺寸的抗锯齿圆角允许少量覆盖。
        assert!(at(x, y)[0].abs_diff(gray) <= 5);
        assert_eq!(at(x + size / 2, y), [0, 0, 0, 255]);
        for column in [size / 4, size / 2, size * 3 / 4] {
            assert!(at(x + column, y + size / 2)[0] > 220);
        }
    }
    Ok(crate::Pixels {
        left: 0,
        top: 0,
        width: WIDTH as u32,
        height: HEIGHT as u32,
        bgra: bytes,
    })
}

#[test]
fn actual_hicons_draw_transparently_on_light_and_dark_surfaces() -> Result<(), Error> {
    let frames = vec![
        ("notification-icon-light", draw_on_background(0xf3)?),
        ("notification-icon-dark", draw_on_background(0x20)?),
    ];
    if let Some(directory) = std::env::var_os("ISLAND_NOTIFICATION_ICON_PNG_DIR") {
        crate::export_frames(directory.into(), frames)?;
    }
    Ok(())
}
