use crate::{
    Error,
    native::*,
    region::InputRegion,
    render::{Renderer, TextLayouts},
};
use island_core::{Stage, activity::*, stage::Input, view::Rect};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::DwmFlush, Gdi::*},
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::w,
};

const CLICK_RECEIVED: u32 = WM_APP + 8;
const CLICK_TAG: usize = 0x49534c44;

unsafe extern "system" fn backdrop_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    if msg == WM_CLOSE {
        // SAFETY: Quit this fixture's own message loop.
        unsafe {
            PostQuitMessage(0);
        }
        return LRESULT(0);
    }
    if msg == WM_LBUTTONUP {
        // SAFETY: Only report a tagged diagnostic click to the originating probe thread.
        unsafe {
            let tag = GetMessageExtraInfo().0 as usize;
            if tag == CLICK_TAG {
                let thread = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as u32;
                let _ =
                    PostThreadMessageW(thread, CLICK_RECEIVED, WPARAM(0), LPARAM(hwnd.0 as isize));
            }
        }
    }
    // SAFETY: These are the original arguments of this registered window procedure.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

fn white_backdrop(rect: RECT) -> windows::core::Result<Window> {
    // SAFETY: DefWindowProcW paints this class with a stock white brush. The class
    // lives in this process and its HWND is destroyed on the creating thread.
    let window = Window(unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(backdrop_proc),
            lpszClassName: w!("Island.SpikeBackdrop"),
            hInstance: GetModuleHandleW(None)?.into(),
            hbrBackground: HBRUSH(GetStockObject(WHITE_BRUSH).0),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(windows::core::Error::from_thread());
        }
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            class.lpszClassName,
            w!("Island hit test backdrop"),
            WS_POPUP,
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            None,
            None,
            Some(GetModuleHandleW(None)?.into()),
            None,
        )?
    });
    window.show()?;
    // SAFETY: Force the owned fixture to paint before sampling the composited desktop.
    unsafe {
        UpdateWindow(window.0).ok()?;
        DwmFlush()?;
    }
    Ok(window)
}

/// The spike uses a different process as the click-through target on the composed desktop.
#[doc(hidden)]
pub fn spike_backdrop(owner_thread: u32) -> Result<(), Error> {
    let _desktop = init_desktop()?;
    let display = Display::primary()?;
    let area = display
        .viewport()
        .dock_zone()
        .outset(island_core::geometry::BLEED);
    let top = display.screen(island_core::geometry::Point::new(area.x, area.y));
    let end = display.screen(island_core::geometry::Point::new(
        area.right(),
        area.bottom(),
    ));
    let backdrop = white_backdrop(RECT {
        left: top.x,
        top: top.y.max(display.rect.top),
        right: end.x,
        bottom: end.y,
    })?;
    // SAFETY: The window belongs to this process. Store a thread ID, never a pointer.
    unsafe {
        SetWindowLongPtrW(backdrop.0, GWLP_USERDATA, owner_thread as isize);
    }
    let hwnd = backdrop.0.0 as usize;
    println!("{hwnd}");
    std::io::stdout().flush()?;
    std::thread::spawn(move || {
        let _ = std::io::stdin().read(&mut [0]);
        // SAFETY: Closing the parent's pipe ends the fixture, including on abnormal parent exit.
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    });
    let mut msg = MSG::default();
    // SAFETY: The fixture dispatches only messages retrieved from its own queue.
    unsafe {
        loop {
            match GetMessageW(&mut msg, None, 0, 0).0 {
                -1 => return Err(windows::core::Error::from_thread().into()),
                0 => return Ok(()),
                _ => {
                    DispatchMessageW(&msg);
                }
            }
        }
    }
}

struct Backdrop(Child);
impl Drop for Backdrop {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

fn click_fixture(point: POINT, expected: HWND) -> Result<(), Error> {
    // SAFETY: Inject only over the checked test HWND on this desktop. Submit down/up
    // together, tag the messages, and restore the pointer only if it stayed on the fixture.
    unsafe {
        if WindowFromPoint(point) != expected || GetAsyncKeyState(i32::from(VK_LBUTTON.0)) < 0 {
            return Err(Error::Check(
                "click fixture is covered or mouse button in use",
            ));
        }
        let mut original = POINT::default();
        GetCursorPos(&mut original)?;
        SetCursorPos(point.x, point.y)?;
        let mut current = POINT::default();
        GetCursorPos(&mut current)?;
        if current != point {
            return Err(Error::Check("cursor did not reach the test window"));
        }
        if WindowFromPoint(current) != expected {
            SetCursorPos(original.x, original.y)?;
            return Err(Error::Check("click fixture was covered while moving"));
        }
        let input = |flags| INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dwFlags: flags,
                    dwExtraInfo: CLICK_TAG,
                    ..Default::default()
                },
            },
        };
        let clicks = [input(MOUSEEVENTF_LEFTDOWN), input(MOUSEEVENTF_LEFTUP)];
        if SendInput(&clicks, size_of::<INPUT>() as i32) != clicks.len() as u32 {
            if GetCursorPos(&mut current).is_ok() && current == point {
                SetCursorPos(original.x, original.y)?;
            }
            return Err(Error::Check("USER32 did not insert the diagnostic click"));
        }
        let start = Instant::now();
        let timeout = Duration::from_secs(2);
        let mut msg = MSG::default();
        let received = 'receive: loop {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == CLICK_RECEIVED {
                    break 'receive HWND(msg.lParam.0 as *mut _);
                }
                if msg.message == WM_LBUTTONUP && GetMessageExtraInfo().0 as usize == CLICK_TAG {
                    break 'receive msg.hwnd;
                }
                DispatchMessageW(&msg);
            }
            let remaining = timeout.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                break HWND::default();
            }
            MsgWaitForMultipleObjectsEx(
                None,
                remaining.as_millis() as u32 + 1,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            );
        };
        if GetCursorPos(&mut current).is_ok() && current == point {
            SetCursorPos(original.x, original.y)?;
        }
        if received != expected {
            eprintln!(
                "target={point:?} expected={expected:?} received={received:?} cursor={current:?}"
            );
            return Err(Error::Check(
                "tagged button-up did not reach the expected window",
            ));
        }
    }
    Ok(())
}

pub(super) fn desktop_gray(p: POINT) -> Result<u8, Error> {
    // SAFETY: 只采样测试窗口内的屏幕像素，在同一线程释放屏幕 DC。
    unsafe {
        let dc = GetDC(None);
        if dc.is_invalid() {
            return Err(windows::core::Error::from_thread().into());
        }
        let pixel = GetPixel(dc, p.x, p.y);
        ReleaseDC(None, dc);
        if pixel.0 == u32::MAX {
            return Err(Error::Check("desktop pixel unavailable"));
        }
        Ok(pixel.0 as u8)
    }
}

fn clip_render(window: &Window, r: Rect) -> windows::core::Result<()> {
    // SAFETY: The region is in render HWND client pixels. Ownership transfers on success.
    unsafe {
        let r = CreateRectRgn(
            r.x.floor() as i32,
            r.y.floor() as i32,
            r.right().ceil() as i32,
            r.bottom().ceil() as i32,
        );
        if r.is_invalid() {
            return Err(windows::core::Error::from_thread());
        }
        if SetWindowRgn(window.0, Some(r), true) == 0 {
            let e = windows::core::Error::from_thread();
            let _ = DeleteObject(r.into());
            return Err(e);
        }
    }
    Ok(())
}

pub fn hit_test_spike() -> Result<(), Error> {
    let _desktop = init_desktop()?;
    let display = Display::primary()?;
    // SAFETY: This thread owns the message queue receiving the fixture's acknowledgments.
    let owner = unsafe { GetCurrentThreadId() };
    let mut child = Backdrop(
        Command::new(std::env::current_exe()?)
            .arg("--spike-backdrop")
            .arg(owner.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let mut reply = String::new();
    BufReader::new(child.0.stdout.take().expect("stdout piped")).read_line(&mut reply)?;
    let raw = reply
        .trim()
        .parse::<usize>()
        .map_err(|_| Error::Check("desktop fixture did not publish its HWND"))?;
    let backdrop = HWND(raw as *mut _);
    let mut pid = 0;
    // SAFETY: Validate the cross-process HWND against the process we just started.
    unsafe {
        GetWindowThreadProcessId(backdrop, Some(&mut pid));
    }
    if pid != child.0.id() {
        return Err(Error::Check("wrong desktop fixture"));
    }
    println!(
        "hit-test spike: dpi={:.0} refresh={}Hz",
        display.scale * 96.0,
        display.hz
    );
    // SAFETY: GetForegroundWindow borrows no resources and can return NULL.
    let foreground = unsafe { GetForegroundWindow() };
    for split in [true, false] {
        let style = if split {
            WS_EX_LAYERED | WS_EX_TRANSPARENT
        } else {
            WINDOW_EX_STYLE(0)
        };
        let render = Window::new(w!("Island hit test render"), style, display.rect)?;
        let input = if split {
            Some(Window::new(
                w!("Island hit test input"),
                WINDOW_EX_STYLE(0),
                display.work,
            )?)
        } else {
            None
        };
        let mut region = InputRegion::default();
        let layouts = TextLayouts::new()?;
        let mut renderer = Renderer::new(render.0, display.scale, layouts.clone(), false)?;
        let mut stage = Stage::new(display.viewport(), false, layouts);
        stage.handle(
            Input::Command(HostCommand::Upsert(Box::new(ActivitySnapshot {
                id: ActivityId::new("spike", "sample"),
                channel: "default".into(),
                priority: 1,
                active: false,
                prevent_auto_hide: false,
                accent: None,
                views: ActivityViews::default(),
            }))),
            Duration::ZERO,
        );
        let mut now = Duration::from_secs(1);
        for _ in 0..240 {
            now += Duration::from_millis(8);
            stage.advance(0.008, now);
        }
        let rect = |stage: &Stage<TextLayouts>| {
            let r = stage
                .frame()
                .blobs
                .iter()
                .map(|b| b.contour.rect())
                .reduce(Rect::union)
                .expect("visible fixture");
            Rect::new(
                r.x * display.scale,
                r.y * display.scale,
                r.width * display.scale,
                r.height * display.scale,
            )
        };
        let set_region = |region: &mut InputRegion, stage: &Stage<TextLayouts>| match &input {
            Some(w) => region.update(w, display, stage.frame()),
            None => clip_render(&render, rect(stage)).map(|()| true),
        };
        let compact = rect(&stage);
        set_region(&mut region, &stage)?;
        renderer.draw(&stage, None)?;
        render.show()?;
        if let Some(input) = &input {
            input.show()?;
        }
        // SAFETY: The fixture and candidate windows have been shown on this desktop.
        unsafe {
            DwmFlush()?;
            DwmFlush()?;
        }
        let point = |x: f32, y: f32| POINT {
            x: display.rect.left + x.round() as i32,
            y: display.rect.top + y.round() as i32,
        };
        let center = point(compact.center().0, compact.y + compact.height / 2.0);
        let corner = point(
            compact.center().0 - compact.width / 2.0 + 1.0,
            compact.y + 1.0,
        );
        let shadow = point(
            compact.center().0,
            compact.y + compact.height + 3.0 * display.scale,
        );
        let expected = input.as_ref().unwrap_or(&render).0;
        // SAFETY: USER32 hit-tests physical screen points, without injecting a real mouse click.
        let (inside, corner_through, shadow_through, focus) = unsafe {
            (
                WindowFromPoint(center) == expected,
                WindowFromPoint(corner) == backdrop,
                WindowFromPoint(shadow) == backdrop,
                GetForegroundWindow() == foreground,
            )
        };
        let middle = desktop_gray(center)?;
        let shade = desktop_gray(shadow)?;
        let label = if split { "A" } else { "B" };
        println!(
            "{label}: center_hit={inside} corner_through={corner_through} shadow_through={shadow_through} focus_unchanged={focus} center_gray={middle} shadow_gray={shade}"
        );
        if !(inside && shadow_through && focus && middle == 0) || split && !corner_through {
            return Err(Error::Check("hit-test or composition fixture failed"));
        }
        click_fixture(center, expected)?;
        click_fixture(corner, if split { backdrop } else { expected })?;
        click_fixture(shadow, backdrop)?;
        // SAFETY: Reading the foreground handle does not activate either test process.
        if unsafe { GetForegroundWindow() } != foreground {
            return Err(Error::Check("click changed foreground window"));
        }
        println!("{label}: tagged_button_ups=3/3 backdrop_pid={pid} focus_after_clicks=unchanged");

        let p = display.viewport().dock();
        stage.handle(Input::Down(p, island_core::stage::Gesture::Left), now);
        stage.handle(Input::Up(p), now);
        let mut updates = [0.0_f64; 60];
        let mut fences = [0.0_f64; 60];
        let mut region_writes = 0;
        for i in 0..updates.len() {
            if i == updates.len() / 2 {
                stage.handle(Input::OutsideDown, now);
            }
            let dt = 1. / display.hz as f32;
            now += Duration::from_secs_f32(dt);
            stage.advance(dt, now);
            renderer.draw(&stage, None)?;
            let t = Instant::now();
            region_writes += u32::from(set_region(&mut region, &stage)?);
            updates[i] = t.elapsed().as_secs_f64() * 1e6;
            let t = Instant::now();
            // SAFETY: A fence in the measurement tool includes DWM processing for this update.
            unsafe {
                DwmFlush()?;
            }
            fences[i] = t.elapsed().as_secs_f64() * 1e3;
        }
        updates.sort_by(f64::total_cmp);
        fences.sort_by(f64::total_cmp);
        println!(
            "{label}: samples=60 region_writes={region_writes} region_p50_us={:.1} region_p95_us={:.1} after_present_DwmFlush_p50_ms={:.2} p95_ms={:.2}",
            updates[29], updates[56], fences[29], fences[56]
        );
    }
    Ok(())
}
