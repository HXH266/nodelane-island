use super::*;
use island_core::activity::{ExpandedViews, TransientAnchor, TransientSnapshot};

fn with_app(test: impl FnOnce(&mut App) -> Result<(), Error> + Send) -> Result<(), Error> {
    desktop_fixture(vec![], |app, _| test(app), |_| {})
}

fn center_cursor(app: &App) {
    CURSOR.set(Some(Some(
        app.display.screen(app.display.viewport().work.midpoint()),
    )));
}

pub(super) fn snapshot(name: &str, status: &str) -> Box<TransientSnapshot> {
    Box::new(TransientSnapshot::new(
        ActivityId::new("region", name),
        ActivityViews {
            compact_leading: Some(View::text("查", TextStyle::Label)),
            expanded: ExpandedViews {
                center: Some(View::text("选区", TextStyle::Title)),
                bottom: Some(View::text(status, TextStyle::Subtitle)),
                ..Default::default()
            },
            ..Default::default()
        },
    ))
}

fn publish(app: &mut App, name: &str, now: Duration) -> Result<(), Error> {
    app.publish_transient(snapshot(name, "正在查询"), now);
    app.sync_hook(now)
}

pub(super) fn window(app: &App) -> &App {
    &app.transient.as_ref().unwrap().window
}

fn capture(w: &App) -> windows::core::Result<crate::Pixels> {
    w.renderer.as_ref().unwrap().capture(w.display.extent())
}

fn draw(app: &mut App, now: &mut Duration) -> Result<Rect, Error> {
    let w = &mut app.transient.as_mut().unwrap().window;
    settle(&mut w.stage, now);
    w.draw(false, *now)?;
    assert_eq!(w.stage.frame().blobs.len(), 1);
    Ok(w.stage.frame().blobs[0].contour.rect())
}

fn click(app: &mut App, point: Point, now: Duration) {
    for kind in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
        app.transient_message(&mouse(window(app), kind, point), now);
    }
}

#[test]
fn retiring_transient_follows_theme_and_motion_without_reopening() -> Result<(), Error> {
    use island_core::theme::Theme;

    with_app(|app| {
        let mut now = Duration::ZERO;
        app.stage.handle(Input::ReducedMotion(false), now);
        app.stage.handle(Input::Theme(Some(Arc::default())), now);
        center_cursor(app);
        publish(app, "panel", now)?;
        draw(app, &mut now)?;
        assert!(window(app).stage.theme().is_some());

        // 撤销和关闭同批到达；随后换代和降动效仍须传给正在淡出的绘制窗。
        app.stage.dismiss_transient(now);
        app.stage.handle(Input::Theme(None), now);
        app.sync_hook(now)?;
        assert!(window(app).stage.theme().is_none());
        let next = Arc::new(Theme::default());
        app.stage.handle(Input::Theme(Some(next.clone())), now);
        app.stage.handle(Input::ReducedMotion(true), now);
        app.sync_hook(now)?;
        let w = &mut app.transient.as_mut().unwrap().window;
        assert!(Arc::ptr_eq(w.stage.theme().unwrap(), &next));
        assert!(w.stage.theme_inputs().2);
        assert!(w.stage.arbiter().decision().dock.is_empty());
        // SAFETY: 只查询私有桌面上由本线程持有的输入窗。
        assert!(!unsafe { IsWindowVisible(w.input_window.0) }.as_bool());
        settle(&mut w.stage, &mut now);
        app.sync_hook(now)?;
        assert!(app.transient.is_none());
        let ended = StageEvent::TransientEnded(ActivityId::new("region", "panel"));
        assert!(app.stage.drain_events().eq([ended]));
        Ok(())
    })
}

#[test]
fn rebuilding_renderers_restores_shared_device_and_backdrop() -> Result<(), Error> {
    use island_core::theme::Theme;
    use windows::{Win32::Graphics::Direct3D11::ID3D11Device, core::Interface};

    fn device(w: &App) -> windows::core::Result<ID3D11Device> {
        let (chain, _) = w.renderer.as_ref().unwrap().submitted()?.unwrap();
        // SAFETY: submitted 返回本线程渲染器持有的 IDXGISwapChain1 地址，借用期间不换帧。
        unsafe {
            IDXGISwapChain1::from_raw_borrowed(&(chain as *mut _))
                .unwrap()
                .GetDevice()
        }
    }

    with_app(|app| {
        let mut now = Duration::ZERO;
        let theme = Theme {
            backdrop: true,
            shader: Some(
                include_bytes!(concat!(env!("OUT_DIR"), "/blob.ps.cso"))
                    .as_slice()
                    .into(),
            ),
            ..Default::default()
        };
        app.stage.handle(Input::Theme(Some(theme.into())), now);
        center_cursor(app);
        publish(app, "glass", now)?;
        assert!(app.renderer.is_some());
        settle(&mut app.stage, &mut now);
        app.draw(false, now)?;
        draw(app, &mut now)?;
        assert_eq!(device(app)?, device(window(app))?);

        // 模拟旧设备上的合成失败；新设备沿用同一份有效字节码，不再投递主题。
        app.stage.set_theme_shader_active(false);
        app.set_backdrop(false);
        app.discard_renderer();
        let mut retry = DeviceRetry::default();
        app.present(false, false, now, &mut retry)?;
        let w = &mut app.transient.as_mut().unwrap().window;
        w.present(false, false, now, &mut retry)?;
        assert!(retry.deadline.is_none());
        assert!(
            app.surfaces()
                .all(|w| w.backdrop && w.renderer.as_ref().unwrap().has_theme_shader())
        );
        assert_eq!(device(app)?, device(window(app))?);
        Ok(())
    })
}

#[test]
fn direct_transient_uses_the_source_screen_without_activating_or_resampling() -> Result<(), Error> {
    with_app(|app| {
        let mut now = Duration::ZERO;
        app.stage.handle(activity("source", 1), now);
        settle(&mut app.stage, &mut now);
        app.draw(false, now)?;
        let source = app.stage.frame().blobs[0].contour.rect();
        let work = app.display.viewport().work;
        let p = app.display.screen(work.midpoint());
        for anchor in [
            TransientAnchor::Dock,
            TransientAnchor::Activity(ActivityId::new("region", "source")),
            TransientAnchor::ScreenRect {
                left: p.x - 40,
                top: p.y,
                right: p.x + 40,
                bottom: p.y + 30,
            },
        ] {
            CURSOR.set(Some(None));
            let mut t = snapshot("panel", "完成");
            t.initial = TransientStart::Expanded(app.stage.next_interaction());
            t.anchor = anchor.clone();
            t.views.compact_leading = None;
            app.publish_transient(t, now);
            app.sync_hook(now)?;
            let card = draw(app, &mut now)?;
            let w = window(app);
            assert_eq!(app.target, w.target);
            assert!(matches!(w.stage.frame().blobs[0].id, BlobId::Expanded(_)));
            assert!(w.input_at(w.display.screen(card.midpoint())));
            assert!(!w.stage.navigating() && w.stage.focus_ring().is_none());
            assert_nonactivating(w.input_window.0);
            if matches!(anchor, TransientAnchor::ScreenRect { .. }) {
                assert!((card.midpoint().x - work.midpoint().x).abs() < 2.);
                assert!((card.y - work.midpoint().y - 30. / w.display.scale - 12.).abs() < 2.);
            } else {
                assert!((card.y - source.bottom() - 6.).abs() < 2.);
            }
            assert!(
                app.stage
                    .drain_events()
                    .eq([StageEvent::TransientExpanded(ActivityId::new(
                        "region", "panel"
                    ))])
            );
            app.stage.handle(Input::OutsideDown, now);
            app.sync_hook(now)?;
            app.stage.drain_events().for_each(drop);
        }
        Ok(())
    })
}

#[test]
fn direct_entry_starts_at_the_revealed_segment_instead_of_the_preflight_dock() -> Result<(), Error>
{
    with_app(|app| {
        app.test = true;
        let mut now = Duration::ZERO;
        app.stage.handle(Input::ReducedMotion(false), now);
        app.stage.handle(on_demand("manual"), now);
        app.stage.handle(activity("resident", 100), now);
        let Input::Command(HostCommand::Upsert(mut a)) = activity("source", 1) else {
            unreachable!()
        };
        a.channel = "manual".into();
        a.views.compact_leading = Some(View::text("查词", TextStyle::Label));
        let source = TransientAnchor::Activity(a.id.clone());
        app.stage
            .handle(Input::Command(HostCommand::Upsert(a)), now);
        settle(&mut app.stage, &mut now);
        app.draw(false, now)?;
        let before = app.project_source(app.stage.transient_source(&source).unwrap());
        let mut t = snapshot("panel", "正在查询");
        t.anchor = source.clone();
        t.initial = TransientStart::Expanded(app.stage.next_interaction());
        app.publish_transient(t, now);
        app.sync_hook(now)?;
        let actual = app.project_source(app.stage.transient_source(&source).unwrap());
        assert_ne!(before, actual);
        let w = &mut app.transient.as_mut().unwrap().window;
        // SAFETY: 私有桌面上的候选窗必须在真实起点覆盖试绘帧后才能显示。
        let visible = |hwnd| unsafe { IsWindowVisible(hwnd).as_bool() };
        assert!(!visible(w.render_window.0));
        assert_eq!(
            w.project_source(w.stage.frame().blobs[0].contour.rect()),
            actual
        );
        let trial = capture(w)?;
        w.draw(false, now)?;
        assert!(visible(w.render_window.0));
        let first = capture(w)?;
        // 取最宽的实心像素行，避免把外阴影和交换链的空白边距算进轮廓。
        let width = |p: &crate::Pixels| {
            let (pixels, _) = p.bgra.as_chunks::<4>();
            pixels
                .chunks_exact(p.width as usize)
                .map(|row| row.iter().filter(|px| px[3] >= 128).count() as i32)
                .max()
                .unwrap()
        };
        assert!((width(&trial) - (before.right - before.left)).abs() <= 1);
        assert!((width(&first) - (actual.right - actual.left)).abs() <= 1);
        if let Some(path) = std::env::var_os("ISLAND_EXPORT_TRANSIENT_FRAMES") {
            crate::export_frames(
                std::path::Path::new(&path).join("source"),
                vec![("trial", trial), ("first", first)],
            )?;
        }
        Ok(())
    })
}

#[test]
fn scroll_text_transient_accepts_precise_wheel_messages_without_activation() -> Result<(), Error> {
    use island_core::{activity::ExpandedSize, layout::Paint, view::ViewKind};

    desktop_fixture(
        vec![],
        |app, _| {
            let mut now = Duration::ZERO;
            center_cursor(app);
            let mut article = snapshot("reading", "");
            article.views.expanded.size = ExpandedSize::Xl;
            article.views.expanded.bottom = Some(View::new(ViewKind::ScrollText {
                content: "小幅滚动\n".repeat(12).into(),
                style: TextStyle::Subtitle,
                color: None,
                generation: 1,
            }));
            app.publish_transient(article, now);
            app.sync_hook(now)?;
            let point = draw(app, &mut now)?.midpoint();
            click(app, point, now);
            draw(app, &mut now)?;
            let body = |w: &App| {
                let mut result = None;
                w.stage.draw_commands(|c| {
                    if matches!(c.paint, Paint::ScrollText(_)) {
                        result = Some((c.rect.midpoint(), c.scroll_y));
                    }
                });
                result.unwrap()
            };
            let w = window(app);
            let p = w.display.screen(body(w).0);
            CURSOR.set(Some(Some(p)));
            let wheel = MSG {
                hwnd: w.input_window.0,
                message: WM_MOUSEWHEEL,
                wParam: WPARAM(usize::from((-15_i16) as u16) << 16),
                lParam: LPARAM(((p.y as u16 as isize) << 16) | p.x as u16 as isize),
                ..Default::default()
            };
            for _ in 0..2 {
                app.transient_message(&wheel, now);
            }
            draw(app, &mut now)?;
            let w = window(app);
            assert_eq!(body(w).1, TextStyle::Subtitle.metrics().line_height * 0.75);
            assert!(!w.needs_clock() && !w.stage.navigating());
            // SAFETY: 只读取私有桌面线程的焦点，未注入系统输入。
            assert_ne!(unsafe { GetFocus() }, wheel.hwnd);
            app.stage.dismiss_transient(now);
            app.sync_hook(now)
        },
        |_| {},
    )
}

#[test]
fn foreground_switch_during_compact_trial_revokes_a_late_click() -> Result<(), Error> {
    with_app(|app| {
        let watcher = foreground::Watcher::start()?;
        AFTER_TRANSIENT_DRAW.set(Some(watcher.simulate_switch()));
        app.foreground = Some(watcher);
        center_cursor(app);
        let (tx, rx) = mailbox::channel(&app.monitor_point)?;
        // 按钮回调迟到，恰好排在另一条胶囊之后，两个请求在同一批中交接。
        let mut late = snapshot("late", "结果");
        late.initial = TransientStart::Expanded(app.stage.next_interaction());
        for t in [snapshot("chip", "查询"), late] {
            tx.send(Input::Command(HostCommand::Transient(t)))?;
        }
        app.messages(&rx, Instant::now(), &mut |_| {})?;
        assert!(app.stage.transient().is_none());
        assert!(
            app.stage.drain_events().eq(["chip", "late"]
                .map(|name| StageEvent::TransientEnded(ActivityId::new("region", name))))
        );
        Ok(())
    })
}

#[test]
fn escape_during_trial_draw_cancels_handoff_and_reaches_the_old_window() -> Result<(), Error> {
    with_app(|app| {
        let mut now = Duration::ZERO;
        settle(&mut app.stage, &mut now);
        center_cursor(app);
        publish(app, "old", now)?;
        draw(app, &mut now)?;
        let old = window(app).input_window.0;
        let activation = app.hook.as_ref().unwrap().activation();
        AFTER_TRANSIENT_DRAW.set(Some(Box::new(move || post_escape(activation).unwrap())));
        let mut next = snapshot("next", "结果");
        next.initial = TransientStart::Expanded(app.stage.next_interaction());
        app.publish_transient(next, now);
        app.sync_hook(now)?;
        assert_eq!(window(app).input_window.0, old);
        let (_tx, rx) = mailbox::channel(&app.monitor_point)?;
        app.messages(&rx, Instant::now(), &mut |_| {})?;
        assert!(app.stage.transient().is_none());
        assert!(app.stage.drain_events().eq(
            ["next", "old"].map(|name| StageEvent::TransientEnded(ActivityId::new("region", name)))
        ));
        Ok(())
    })
}

#[test]
fn single_hook_ignores_capsule_clicks_and_cancels_without_activation() -> Result<(), Error> {
    desktop_fixture(
        vec![],
        |app, _| {
            let mut now = Duration::ZERO;
            let origin = app.display.viewport().work.midpoint();
            settle(&mut app.stage, &mut now);
            app.draw(false, now)?;
            let owner = Window::new(w!("Transient owner"), WINDOW_EX_STYLE(0), RECT::default())?;
            keyboard::tests::FOREGROUND.set(Some(owner.0));
            CURSOR.set(Some(Some(app.display.screen(origin))));
            publish(app, "cancel", now)?;
            app.stage.dismiss_transient(now);
            app.sync_hook(now)?;
            assert!(app.transient.is_none() && app.hook.is_none());
            assert_eq!(app.stage.drain_events().count(), 1);
            for name in ["escape", "outside", "focus"] {
                CURSOR.set(Some(Some(app.display.screen(origin))));
                let started = Instant::now();
                publish(app, name, now)?;
                assert!(window(app).renderer.is_some());
                let center = draw(app, &mut now)?.midpoint();
                eprintln!("transient_open_and_draw={:?}", started.elapsed());
                let w = window(app);
                let input = w.input_window.0;
                let inside = w.display.screen(center);
                assert!(w.hook.is_none() && w.input_at(inside));
                // SAFETY: Only inspect the fixture's nonactivating popup on its private desktop.
                unsafe {
                    assert_eq!(
                        SendMessageW(input, WM_MOUSEACTIVATE, None, None).0,
                        MA_NOACTIVATE as isize
                    );
                }
                assert_nonactivating(input);
                let hook = app.hook.as_ref().unwrap();
                assert_eq!(hook.key_scope(), Some(hook::KeyScope::Escape));
                let activation = WPARAM(hook.activation());
                let event = |message, data| MSG {
                    message,
                    wParam: activation,
                    lParam: LPARAM(data),
                    ..Default::default()
                };
                let packed = inside.x as u32 as isize | ((inside.y as isize) << 32);
                app.pointer_message(&event(hook::DOWN, packed), now)?;
                assert!(app.stage.transient().is_some());
                CURSOR.set(Some(Some(inside)));
                click(app, center, now);
                let body = draw(app, &mut now)?;
                assert!(body.height > 34.);
                assert_eq!(
                    app.stage.drain_events().collect::<Vec<_>>(),
                    [StageEvent::TransientExpanded(ActivityId::new(
                        "region", name
                    ))]
                );
                assert_eq!(app.input_deadline(), None);
                let pressed = mouse(window(app), WM_LBUTTONDOWN, body.midpoint());
                app.transient_message(&pressed, now);
                assert!(window(app).stage.pointer_captured());
                publish(app, "busy", now)?;
                assert_eq!(window(app).input_window.0, input);
                assert!(app.stage.drain_events().eq([StageEvent::TransientEnded(
                    ActivityId::new("region", "busy")
                )]));
                match name {
                    "escape" => assert!(
                        app.keyboard_message(&event(hook::MENU_KEY, VK_ESCAPE.0 as isize), now)?
                    ),
                    "outside" => app.pointer_message(&event(hook::DOWN, 0), now)?,
                    _ => {
                        keyboard::tests::FOREGROUND.set(Some(app.input_window.0));
                        app.pointer_message(&event(hook::WINDOW_INTERACTION, 0), now)?;
                    }
                }
                assert!(app.stage.transient().is_none() && app.hook.is_none());
                assert_eq!(
                    app.stage.drain_events().collect::<Vec<_>>(),
                    [StageEvent::TransientEnded(ActivityId::new("region", name))]
                );
                // SAFETY: No real desktop input is generated; check capture and visibility only.
                unsafe {
                    assert_ne!(GetCapture(), input);
                    assert!(!IsWindowVisible(input).as_bool());
                }
                let w = &mut app.transient.as_mut().unwrap().window;
                settle(&mut w.stage, &mut now);
                app.sync_hook(now)?;
                assert!(app.transient.is_none());
            }
            keyboard::tests::FOREGROUND.set(None);
            Ok(())
        },
        |_| {},
    )
}

#[test]
fn transient_pins_dock_across_attached_displays_and_recovers_after_unplug() -> Result<(), Error> {
    let _mouse = monitor::raw_mouse();
    desktop_fixture(
        vec![],
        |app, _| {
            let monitors = crate::native::Desktop::attached_monitors()?;
            assert!(!monitors.is_empty());
            app.stage.handle(Input::AutoHideDock(true), Duration::ZERO);
            let mut now = Duration::from_secs(5);
            settle(&mut app.stage, &mut now);
            app.draw(false, now)?;
            assert!(!app.needs_clock());
            let dock = app.target;
            app.tracker
                .set_policy(MonitorPolicy::Cursor, app.render_window.0)?;
            for (i, target) in monitors.into_iter().enumerate() {
                let name = i.to_string();
                let d = Display::on(target)?;
                let origin = d.screen(d.viewport().work.midpoint());
                CURSOR.set(Some(Some(origin)));
                publish(app, &name, now)?;
                app.follow_monitor(now)?;
                assert_eq!(app.target, dock);
                assert!(app.surfaces().any(App::needs_clock));
                let center = draw(app, &mut now)?.midpoint();
                let w = window(app);
                assert!(w.display == d && w.target == target);
                assert!(!app.surfaces().any(App::needs_clock));
                let mut actual = RECT::default();
                // SAFETY: Both HWNDs belong to this private desktop's UI thread.
                unsafe { GetWindowRect(w.render_window.0, &mut actual)? };
                assert_eq!(actual, d.rect);
                // SAFETY: Same as above. The input window is tight around its contours.
                unsafe { GetWindowRect(w.input_window.0, &mut actual)? };
                assert_ne!(actual, d.work);
                assert!(actual.left >= d.work.left && actual.top >= d.work.top);
                assert!(actual.right <= d.work.right && actual.bottom <= d.work.bottom);
                click(app, center, now);
                let before = draw(app, &mut now)?;
                CURSOR.set(Some(Some(POINT::default())));
                let update = HostCommand::UpdateTransient(snapshot(&name, "已完成"));
                app.stage.handle(Input::Command(update.clone()), now);
                app.sync_hook(now)?;
                assert_eq!(draw(app, &mut now)?, before);
                // 指针已移走，缩放首帧仍须锚定首发物理点。
                app.set_scale(IslandScale::fixed(75).unwrap(), now)?;
                app.sync_hook(now)?;
                let w = window(app);
                assert_eq!(w.display.scale, 0.75);
                let blob = &w.stage.frame().blobs[0];
                assert!(matches!(blob.id, BlobId::Expanded(_)));
                assert!((w.display.screen(blob.contour.center).x - origin.x).abs() <= 1);
                app.set_scale(IslandScale::default(), now)?;
                app.sync_hook(now)?;
                // 恢复缩放也使主岛失效，进入下一块屏前补上主窗口的绘制。
                settle(&mut app.stage, &mut now);
                app.draw(false, now)?;
                assert_eq!(draw(app, &mut now)?, before);
                let w = &mut app.transient.as_mut().unwrap().window;
                w.discard_renderer();
                assert!(w.needs_clock());
                app.present(false, false, now, &mut DeviceRetry::default())?;
                let w = &mut app.transient.as_mut().unwrap().window;
                w.present(false, false, now, &mut DeviceRetry::default())?;
                assert!(!w.needs_clock() && w.renderer.is_some());
                eprintln!(
                    "display={i} scale={} work={:?} frame={} presents={} dock_pinned={}",
                    d.scale,
                    d.work,
                    w.stats.frame,
                    w.renderer.as_ref().unwrap().presents,
                    app.target == dock
                );
                w.target = HMONITOR(std::ptr::without_provenance_mut(1));
                let unplug = MSG {
                    hwnd: w.render_window.0,
                    message: ENVIRONMENT,
                    wParam: WPARAM(WM_DISPLAYCHANGE as usize),
                    ..Default::default()
                };
                app.transient_message(&unplug, now);
                app.stage.handle(Input::Command(update), now);
                app.sync_hook(now)?;
                assert!(app.transient.is_none() && app.stage.transient().is_none());
                assert_eq!(app.target, dock);
            }
            CURSOR.set(Some(None));
            publish(app, "inaccessible", now)?;
            assert!(app.transient.is_none() && app.stage.transient().is_none());
            assert!(app.input_deadline().is_none());
            Ok(())
        },
        |_| {},
    )
}

#[test]
fn transient_renders_and_retires_without_redrawing_the_dock_bar() -> Result<(), Error> {
    desktop_fixture(
        vec![Input::Command(HostCommand::Transient(snapshot(
            "only", "查询",
        )))],
        |app, _| {
            app.stage.handle(Input::AutoHideDock(true), Duration::ZERO);
            let mut now = Duration::from_secs(5);
            settle(&mut app.stage, &mut now);
            app.draw(false, now)?;
            center_cursor(app);
            Ok(())
        },
        |desktop| {
            let input = desktop.until(|s| {
                let cursor = s.display.viewport().work.midpoint();
                let center = s.display.screen(Point::new(cursor.x, cursor.y + 29.));
                // SAFETY: Query this fixture's private desktop at the visible capsule.
                let hwnd = unsafe { WindowFromPoint(center) };
                (s.stage.transient().is_some() && !hwnd.is_invalid() && hwnd != s.input)
                    .then_some(hwnd.0 as usize)
            });
            desktop
                .input
                .send(Input::Command(HostCommand::End(ActivityId::new(
                    "region", "only",
                ))))
                .unwrap();
            desktop.until(move |s| {
                // SAFETY: USER32 tests the opaque handle even after its owner destroys it.
                let gone = !unsafe { IsWindow(Some(HWND(input as *mut _))) }.as_bool();
                (gone && s.stage.transient().is_none() && s.stage.is_settled()).then(|| {
                    assert_eq!(s.stage.frame().blobs[0].contour.blob.height, 8.);
                    assert_eq!(s.presents(), 1);
                })
            });
        },
    )
}

#[test]
#[ignore = "run alone to measure process-wide transient window and hook resources"]
fn repeated_transient_windows_release_handles() -> Result<(), Error> {
    use windows::Win32::{
        Graphics::{Dwm::DwmFlush, Gdi::GdiFlush},
        System::Threading::{
            GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetGuiResources,
            GetProcessHandleCount,
        },
    };
    fn usage() -> Result<[u32; 3], Error> {
        // SAFETY: Flush this fixture's graphics queue and read the test process's counters.
        unsafe {
            DwmFlush()?;
            GdiFlush().ok()?;
            let process = GetCurrentProcess();
            let mut count = 0;
            GetProcessHandleCount(process, &mut count)?;
            Ok([
                count,
                GetGuiResources(process, GR_USEROBJECTS),
                GetGuiResources(process, GR_GDIOBJECTS),
            ])
        }
    }
    desktop_fixture(
        vec![],
        |app, _| {
            let mut now = Duration::ZERO;
            settle(&mut app.stage, &mut now);
            app.draw(false, now)?;
            center_cursor(app);
            let mut warm = [0; 3];
            for cycle in 1..=60 {
                let (tx, rx) = mpsc::channel();
                hook::tests::BEFORE_INSTALL.set(Some(Box::new(move || {
                    tx.send(hook::tests::current_worker()).unwrap();
                })));
                publish(app, &cycle.to_string(), now)?;
                let center = draw(app, &mut now)?.midpoint();
                click(app, center, now);
                draw(app, &mut now)?;
                let input = window(app).input_window.0;
                app.stage.dismiss_transient(now);
                app.sync_hook(now)?;
                settle(&mut app.transient.as_mut().unwrap().window.stage, &mut now);
                app.sync_hook(now)?;
                hook::tests::assert_exited(rx.recv_timeout(Duration::from_secs(5)).unwrap());
                assert!(app.hook.is_none() && app.transient.is_none());
                // SAFETY: USER32 only checks the retired HWND's identity.
                assert!(!unsafe { IsWindow(Some(input)) }.as_bool());
                assert_eq!(app.stage.drain_events().count(), 2);
                if cycle == 10 || cycle == 60 {
                    let current = usage()?;
                    eprintln!("cycle={cycle} process/user/gdi={current:?}");
                    if cycle == 10 {
                        warm = current;
                    } else {
                        assert!(current.into_iter().zip(warm).all(|(n, start)| n <= start));
                    }
                }
            }
            Ok(())
        },
        |_| {},
    )
}

#[test]
fn transient_readback() -> Result<(), Error> {
    let path = std::env::var_os("ISLAND_EXPORT_TRANSIENT_FRAMES");
    desktop_fixture(
        vec![],
        |app, _| {
            app.test = true;
            let mut now = Duration::ZERO;
            app.stage.handle(activity("dock", 1), now);
            settle(&mut app.stage, &mut now);
            app.draw(false, now)?;
            let dock = capture(app)?;
            let primary = app.display;
            for (i, scale) in [1., 1.25, 1.5, 2., 2.5].into_iter().enumerate() {
                let name = i.to_string();
                CURSOR.set(Some(Some(POINT::default())));
                app.set_scale(IslandScale::fixed(125).unwrap(), now)?;
                publish(app, &name, now)?;
                let w = &mut app.transient.as_mut().unwrap().window;
                assert_eq!(w.display.scale, 1.25);
                let x = [0., 1000., 0., 1000., 500.][i];
                let y = [0., 0., 600., 600., 300.][i];
                let rect = RECT {
                    left: (-x * scale) as i32,
                    top: (-y * scale) as i32,
                    right: ((1000. - x) * scale) as i32,
                    bottom: ((600. - y) * scale) as i32,
                };
                let work = RECT {
                    left: rect.left + 24,
                    top: rect.top + 32,
                    bottom: rect.bottom - 48,
                    ..rect
                };
                let d = Display {
                    rect,
                    work,
                    scale,
                    hz: 60,
                };
                w.apply_display(w.target, d, now)?;
                // 固定比例下换屏也要记住最新 DPI，恢复跟随后两个窗口分别取值。
                assert_eq!(w.display.scale, 1.25);
                app.set_scale(IslandScale::default(), now)?;
                app.sync_hook(now)?;
                assert!(app.display == primary && window(app).display == d);
                let compact = draw(app, &mut now)?;
                let mut frames = vec![("compact", capture(window(app))?)];
                let mut center = compact.midpoint();
                let inside = OwnedRegion::from_window(window(app).input_window.0);
                assert!(
                    inside.contains(d.screen(center), d) && !inside.contains(POINT::default(), d)
                );
                click(app, center, now);
                app.renderer.as_mut().unwrap().set_scale(app.display.scale);
                app.draw(false, now)?;
                assert_eq!(
                    capture(app)?.bgra,
                    dock.bgra,
                    "mixed DPI corrupted the Dock"
                );
                let w = &mut app.transient.as_mut().unwrap().window;
                let mut retry = DeviceRetry::default();
                let step = Duration::from_millis(16);
                for tick in 1..=150 {
                    now += step;
                    let changed = w.advance(step.as_secs_f32(), now)?;
                    w.present(changed, false, now, &mut retry)?;
                    if i == 4 {
                        // 屏幕中部向下展开，整段动效的顶边应落在同一个物理像素。
                        let card = w.stage.frame().blobs.last().unwrap();
                        assert_eq!((card.contour.rect().y * scale).round(), (y + 12.) * scale);
                    }
                    if let Some(name) = match tick {
                        5 => Some("open-080"),
                        6 => Some("open-096"),
                        8 => Some("open-128"),
                        10 => Some("open-160"),
                        13 => Some("open-208"),
                        _ => None,
                    } {
                        frames.push((name, capture(w)?));
                    }
                    if w.stage.is_settled() {
                        break;
                    }
                }
                assert!(w.stage.is_settled() && !w.needs_clock());
                let expanded = w.stage.frame().blobs[0].contour.rect();
                assert!(expanded.height > compact.height);
                let bounds = d.viewport().work;
                for r in [compact, expanded] {
                    assert!(
                        r.x >= bounds.x
                            && r.y >= bounds.y
                            && r.right() <= bounds.right()
                            && r.bottom() <= bounds.bottom()
                    );
                }
                center = expanded.midpoint();
                let region = OwnedRegion::from_window(w.input_window.0);
                assert!(
                    region.contains(d.screen(center), d) && !region.contains(POINT::default(), d)
                );
                frames.push(("expanded", capture(w)?));
                assert!(
                    frames.iter().all(|(_, p)| p
                        .bgra
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|pixel| pixel[3] > 0))
                );
                let counts = (w.stats.frame, w.renderer.as_ref().unwrap().presents);
                now += Duration::from_secs(1);
                let changed = w.advance(1., now)?;
                assert!(!w.needs_draw(changed));
                assert_eq!(w.input_deadline(), None);
                eprintln!(
                    "scale={scale} compact={compact:?} expanded={expanded:?} frames={} presents={} idle_delta=0",
                    counts.0, counts.1
                );
                if i == 2 {
                    app.discard_renderer();
                    assert!(
                        app.surfaces()
                            .all(|w| w.renderer.is_none() && w.needs_clock())
                    );
                    app.draw(false, now)?;
                    draw(app, &mut now)?;
                    assert_eq!(capture(app)?.bgra, dock.bgra);
                    assert_eq!(capture(window(app))?.bgra, frames.last().unwrap().1.bgra);
                }
                app.stage.dismiss_transient(now);
                app.sync_hook(now)?;
                let w = &mut app.transient.as_mut().unwrap().window;
                for tick in 1..=8 {
                    now += step;
                    let changed = w.advance(step.as_secs_f32(), now)?;
                    w.present(changed, false, now, &mut retry)?;
                    if tick == 3 || tick == 8 {
                        frames.push((
                            if tick == 3 { "close-048" } else { "close-128" },
                            capture(w)?,
                        ));
                    }
                }
                if let Some(path) = &path {
                    crate::export_frames(
                        std::path::Path::new(path).join(format!("{}dpi", (96. * scale) as u32)),
                        frames,
                    )?;
                }
            }
            Ok(())
        },
        |_| {},
    )
}
