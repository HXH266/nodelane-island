use super::*;
use windows::{
    Win32::System::StationsAndDesktops::*,
    core::{HSTRING, Owned},
};

const DOCK: BlobId = BlobId::Anchor(Anchor::Dock);
const FIRST: BlobId = BlobId::Anchor(Anchor::More(None, 0));

#[test]
fn selector_never_activates_and_releases_capture_and_hooks() -> Result<(), Error> {
    // SAFETY: 只在没有窗口的测试线程上切入私有桌面，绝不切换系统输入桌面。
    let (name, original, _desktop) = unsafe {
        let id = GetCurrentThreadId();
        let original = GetThreadDesktop(id)?;
        let name = format!("Island-selector-{}-{id}", std::process::id());
        let desktop = Owned::new(CreateDesktopW(
            &HSTRING::from(&name),
            None,
            None,
            Default::default(),
            GENERIC_ALL.0,
            None,
        )?);
        SetThreadDesktop(*desktop)?;
        (name, original, desktop)
    };
    let result = check_selector(&name);
    // SAFETY: 所有窗口和本线程的 COM 会话均已释放，原桌面仍归测试线程所有。
    unsafe { SetThreadDesktop(original)? };
    result
}

fn pointer(app: &mut App, kind: u32, p: Point, now: Duration) -> Result<(), Error> {
    CURSOR.set(Some(Some(app.display.screen(p))));
    app.pointer_message(&mouse(app, kind, p), now)
}

fn click(app: &mut App, p: Point, now: Duration) -> Result<(), Error> {
    assert!(app.input_at(app.display.screen(p)) && app.hits_island(p));
    pointer(app, WM_LBUTTONDOWN, p, now)?;
    pointer(app, WM_LBUTTONUP, p, now)?;
    // 处理 ReleaseCapture 产生的回执，不能误取消刚打开的更多。
    let ack = receive(app.input_window.0, CANCEL_PRESS, CANCEL_PRESS);
    app.pointer_message(&ack, now)
}

fn reveal_more(app: &mut App, now: &mut Duration) -> Result<Point, Error> {
    let mut policy = PluginPolicy::default();
    policy.channels.insert(
        "default".into(),
        ChannelPolicy::Activity {
            resident: Residency::OnDemand,
        },
    );
    app.stage
        .handle(Input::Configure("region".into(), policy), *now);
    for i in 1..=8 {
        app.stage.handle(activity(&i.to_string(), 9 - i), *now);
    }
    settle(&mut app.stage, now);
    app.draw(false, *now)?;
    click(app, bounds(app, DOCK).midpoint(), *now)?;
    settle(&mut app.stage, now);
    app.draw(false, *now)?;
    Ok(app
        .stage
        .segments(&DOCK)
        .find(|s| s.owner == &Owner::Overflow(Anchor::Dock))
        .unwrap()
        .rect
        .midpoint())
}

fn check_selector(name: &str) -> Result<(), Error> {
    use std::sync::mpsc;
    enum Exit {
        Escape,
        Foreground,
        HostForeground,
        DuringInstall,
        Outside,
        CaptureLost,
        HookFailure,
        Release,
        Wheel,
    }
    let _apartment = init_desktop()?;
    let parent = Window::new(
        w!("Island selector test"),
        WINDOW_EX_STYLE(0),
        RECT::default(),
    )?;
    let source = Source::on_desktop(parent.0, Some(name))?;
    let current = |id| [Owner::Activity(ActivityId::new("region", id))];
    // 首项留在 Dock，第二项在首行，向下滚动一格后首行换成第三项。
    for (exit, expected) in [
        (Exit::Escape, "1"),
        (Exit::Foreground, "1"),
        (Exit::HostForeground, "1"),
        (Exit::DuringInstall, "1"),
        (Exit::Outside, "1"),
        (Exit::CaptureLost, "1"),
        (Exit::HookFailure, "1"),
        (Exit::Release, "2"),
        (Exit::Wheel, "3"),
    ] {
        let mut app = App::new(false)?;
        let input = app.input_window.0;
        let mut foreground = source.window;
        keyboard::tests::FOREGROUND.set(Some(foreground));
        CURSOR.set(Some(None));
        let mut now = Duration::ZERO;
        let more = reveal_more(&mut app, &mut now)?;
        let (tx, worker) = mpsc::channel();
        let fail = matches!(exit, Exit::HookFailure);
        hook::tests::BEFORE_INSTALL.set(Some(Box::new(move || {
            hook::tests::FAIL_INSTALL.set(fail);
            tx.send(hook::tests::current_worker()).unwrap();
        })));
        click(&mut app, more, now)?;
        assert!(app.stage.more_open() && !app.stage.menu_open() && !app.stage.navigating());
        let worker = worker.recv_timeout(Duration::from_secs(5)).unwrap();
        if !fail && !matches!(exit, Exit::DuringInstall) {
            installed(&mut app, now)?;
        }
        settle(&mut app.stage, &mut now);
        app.draw(false, now)?;
        let card = bounds(&app, FIRST);
        let hook = app.hook.as_ref().unwrap();
        assert_eq!(hook.key_scope(), Some(hook::KeyScope::Escape));
        assert_eq!(hook.foreground(), Some(source.window));
        let activation = hook.activation();
        let event = |message| MSG {
            message,
            wParam: WPARAM(activation),
            ..Default::default()
        };
        // SAFETY: 私有桌面只替代前台授权，窗口样式、激活响应和捕获均取自 USER32。
        unsafe {
            assert_eq!(
                SendMessageW(input, WM_MOUSEACTIVATE, None, None).0,
                MA_NOACTIVATE as isize
            );
            assert_ne!(
                GetWindowLongPtrW(input, GWL_EXSTYLE) as u32 & WS_EX_NOACTIVATE.0,
                0
            );
            assert_ne!(GetFocus(), input);
        }
        if matches!(
            exit,
            Exit::Escape | Exit::Foreground | Exit::Outside | Exit::CaptureLost
        ) {
            pointer(&mut app, WM_LBUTTONDOWN, card.midpoint(), now)?;
            assert!(app.stage.pointer_captured());
            // SAFETY: 按下后仍由私有桌面的输入窗口持有捕获。
            assert_eq!(unsafe { GetCapture() }, input);
        }
        match exit {
            Exit::Escape => {
                let mut esc = event(hook::MENU_KEY);
                esc.lParam = LPARAM(VK_ESCAPE.0 as isize);
                assert!(app.keyboard_message(&esc, now)?);
            }
            Exit::Foreground => {
                let change = event(hook::WINDOW_INTERACTION);
                app.pointer_message(&change, now)?;
                assert!(app.stage.more_open());
                foreground = source.sibling;
                keyboard::tests::FOREGROUND.set(Some(foreground));
                app.pointer_message(&change, now)?;
            }
            Exit::HostForeground => {
                pointer(&mut app, WM_MOUSEMOVE, card.midpoint(), now)?;
                assert!(app.tracking_leave && app.stage.collapse_deadline().is_none());
                parent.visible(true);
                // 私有桌面无法取得系统前台；仅替代前台授权，通知仍经过真实 WinEvent 钩子。
                let activate = |hwnd| {
                    keyboard::tests::FOREGROUND.set(Some(hwnd));
                    // SAFETY: 两个顶层窗均在当前私有桌面，不激活实际窗口或注入输入。
                    unsafe { NotifyWinEvent(EVENT_SYSTEM_FOREGROUND, hwnd, OBJID_WINDOW.0, 0) };
                    receive(
                        THREAD_MESSAGES,
                        hook::HOST_FOREGROUND,
                        hook::HOST_FOREGROUND,
                    )
                };
                app.pointer_message(&activate(input), now)?;
                assert!(app.stage.more_open());
                foreground = parent.0;
                let change = activate(foreground);
                assert_eq!(change.wParam.0, activation);
                app.pointer_message(
                    &MSG {
                        wParam: WPARAM(activation - 1),
                        ..change
                    },
                    now,
                )?;
                assert!(app.stage.more_open());
                keyboard::tests::FOREGROUND.set(Some(source.window));
                app.pointer_message(&change, now)?;
                assert!(app.stage.more_open());
                app.pointer_message(&activate(foreground), now)?;
            }
            Exit::DuringInstall => {
                // 订阅生效前切走时收不到 WinEvent，安装回执是最后一次复核机会。
                parent.visible(true);
                foreground = parent.0;
                keyboard::tests::FOREGROUND.set(Some(foreground));
                let installed = receive(THREAD_MESSAGES, hook::INSTALLED, hook::INSTALLED);
                assert_eq!(installed.wParam.0, activation);
                app.pointer_message(&installed, now)?;
            }
            Exit::Outside => app.pointer_message(&event(hook::DOWN), now)?,
            Exit::CaptureLost => {
                // SAFETY: 只交还私有桌面上当前测试线程持有的捕获。
                unsafe { ReleaseCapture()? };
                app.pointer_message(&receive(input, CANCEL_PRESS, CANCEL_PRESS), now)?;
            }
            Exit::HookFailure => {
                // 私有桌面的模拟光标与系统光标无关，只消费这次安装的结果。
                let error = installed(&mut app, now).unwrap_err();
                app.hook_failed(error, now)?;
            }
            Exit::Release => {
                let beyond = Point::new(
                    card.right() + 48.,
                    app.display.viewport().work.bottom() - 40.,
                );
                pointer(&mut app, WM_MOUSEMOVE, beyond, now)?;
                assert!(app.stage.more_open() && !app.stage.pointer_captured());
                assert!(app.hook.as_ref().unwrap().reading_cursor());
                now = app.stage.collapse_deadline().unwrap();
                CURSOR.set(Some(Some(app.display.screen(card.midpoint()))));
                app.check_cursor_deadline(now)?;
            }
            Exit::Wheel => {
                let p = app.display.screen(card.midpoint());
                app.pointer_message(
                    &MSG {
                        hwnd: input,
                        message: WM_MOUSEWHEEL,
                        wParam: WPARAM(((-120i16) as u16 as usize) << 16),
                        lParam: LPARAM(((p.y as u16 as isize) << 16) | p.x as u16 as isize),
                        ..Default::default()
                    },
                    now,
                )?;
                click(&mut app, card.midpoint(), now)?;
                assert!(app.stage.more_open());
                settle(&mut app.stage, &mut now);
                app.draw(false, now)?;
            }
        }
        assert_eq!(app.stage.arbiter().decision().dock, current("1"));
        if matches!(exit, Exit::Wheel | Exit::Release) {
            assert!(app.stage.more_open() && app.stage.collapse_deadline().is_none());
            click(&mut app, card.midpoint(), now)?;
            assert_eq!(
                app.stage.arbiter().decision().expanded(Anchor::Dock),
                Some(&current(expected)[0])
            );
            app.stage.handle(Input::OutsideDown, now);
            app.sync_hook(now)?;
        }
        assert!(!app.stage.more_open() && app.hook.is_none());
        assert!(!app.stage.pointer_captured() && app.captured.is_none());
        // SAFETY: 取消、确认和外部捕获丢失均不得留下本线程的系统捕获。
        assert_ne!(unsafe { GetCapture() }, input);
        assert_eq!(app.stage.arbiter().decision().dock, current(expected));
        assert_eq!(keyboard::foreground_window(), foreground);
        hook::tests::assert_exited(worker);
    }
    Ok(())
}
