use super::*;
use island_core::{
    DockPosition,
    activity::{ExpandedSize, TransientSnapshot},
    layout::Paint,
    view::{Color, EditorEvent, EditorOptions, ScrollStyle, TextSelection, ViewKind},
};
use windows::Win32::UI::{
    Controls::{EM_GETFIRSTVISIBLELINE, EM_GETSEL, EM_REPLACESEL, EM_SCROLLCARET, EM_SETSEL},
    Input::Ime::{ImmGetContext, ImmReleaseContext},
};

fn fixture(
    test: impl FnOnce(&mut App, &mailbox::InputReceiver, HWND) -> Result<(), Error> + Send,
) -> Result<(), Error> {
    desktop_fixture(
        vec![],
        |app, _| {
            let previous = Window::new(w!("阅读"), WINDOW_EX_STYLE(0), app.display.work)?;
            previous.visible(true);
            keyboard::tests::FOREGROUND.set(Some(previous.0));
            let (_tx, rx) = mailbox::channel(&app.monitor_point)?;
            test(app, &rx, previous.0)
        },
        |_| {},
    )
}

fn note(text: &str, options: EditorOptions) -> Input {
    let mut input = activity("editor", 1);
    let Input::Command(HostCommand::Upsert(a)) = &mut input else {
        unreachable!()
    };
    a.views.expanded.bottom = Some(
        View::new(ViewKind::TextEditor {
            content: text.into(),
            placeholder: "输入".into(),
            options: options.into(),
            generation: 3,
        })
        .key("body"),
    );
    input
}

fn single_line() -> EditorOptions {
    let mut options = EditorOptions {
        autofocus: true,
        submit_on_enter: true,
        ..Default::default()
    };
    options.style.multiline = false;
    options
}

fn query(app: &mut App, autofocus: bool) -> Box<TransientSnapshot> {
    use EditorEvent::*;
    use island_core::{
        activity::{Extent, TransientAnchor, TransientRoot},
        view::{Insets, Size},
    };
    let mut options = single_line();
    options.autofocus = autofocus;
    options.events = Change.bit() | Previous.bit() | Next.bit() | Submit.bit();
    let Input::Command(HostCommand::Upsert(mut a)) = note("", options) else {
        unreachable!()
    };
    let mut t = transient::snapshot("query", "");
    t.initial = TransientStart::Expanded(app.stage.next_interaction());
    t.anchor = TransientAnchor::WorkArea {
        align: Point::new(0.5, 0.25),
        pivot: Point::new(0.5, 0.),
    };
    t.root = Some(Box::new(TransientRoot {
        view: View::vstack(
            8.,
            vec![
                View::hstack(
                    10.,
                    vec![
                        View::symbol("Search"),
                        a.views.expanded.bottom.take().unwrap(),
                    ],
                ),
                View::button(View::text("结果", TextStyle::Label)).key("result"),
            ],
        )
        .padding(Insets::all(28.)),
        width: Extent::Dip(620.),
        height: Extent::Fit,
        min: Size::default(),
        max: Size::new(720., 380.),
    }));
    CURSOR.set(Some(Some(
        app.display.screen(app.display.viewport().work.midpoint()),
    )));
    t
}

#[test]
fn transient_editor_takes_input_only_after_show_and_returns_focus_on_escape() -> Result<(), Error> {
    use EditorEvent::*;
    fixture(|app, rx, previous| {
        let mut now = Duration::ZERO;
        let mut t = query(app, true);
        app.publish_transient(t.clone(), now);
        app.sync_hook(now)?;
        assert_eq!(keyboard::foreground_window(), previous);
        let w = &mut app.transient.as_mut().unwrap().window;
        assert!(w.editor.is_none());
        w.advance(0., now)?;
        w.draw(false, now)?;
        app.sync_hook(now)?;
        let w = transient::window(app);
        let h = w.editor.as_ref().unwrap().hwnd();
        let editor_top = || -> Result<_, Error> {
            let mut rect = RECT::default();
            // SAFETY: 只读取私有桌面上本线程创建的编辑框边界。
            unsafe { GetWindowRect(h, &mut rect)? };
            Ok(rect.top)
        };
        let top = editor_top()?;
        assert!(app.hook.is_none() && w.stage.focus_ring().is_none());
        assert_eq!(keyboard::foreground_window(), w.input_window.0);
        // SAFETY: 首帧即向私有桌面本线程的 EDIT 送字；同批方向键和确认都要看到新草稿。
        unsafe {
            assert_eq!(GetFocus(), h);
            PostMessageW(Some(h), WM_CHAR, WPARAM('搜' as usize), LPARAM(1))?;
            for key in [VK_DOWN, VK_UP, VK_RETURN] {
                PostMessageW(Some(h), WM_KEYDOWN, WPARAM(key.0.into()), LPARAM(1))?;
            }
        }
        app.messages(rx, Instant::now() - now, &mut |_| {})?;
        let changes = app.stage.drain_events().filter_map(|event| match event {
            StageEvent::TextEditor(e) => {
                assert_eq!(e.text.as_ref(), "搜");
                Some(e.kind)
            }
            _ => None,
        });
        assert!(changes.eq([Change, Next, Previous, Submit]));
        let ViewKind::VStack(rows) = &mut t.root.as_mut().unwrap().view.kind else {
            unreachable!()
        };
        rows.children.push(View::text("更多结果", TextStyle::Title));
        app.stage
            .handle(Input::Command(HostCommand::UpdateTransient(t)), now);
        app.sync_hook(now)?;
        let w = &mut app.transient.as_mut().unwrap().window;
        settle(&mut w.stage, &mut now);
        w.draw(false, now)?;
        app.sync_hook(now)?;
        assert_eq!(editor_top()?, top);
        app.set_scale(IslandScale::fixed(75).unwrap(), now)?;
        app.sync_hook(now)?;
        let w = transient::window(app);
        assert_eq!(w.display.scale, 0.75);
        assert_eq!(w.editor.as_ref().unwrap().hwnd(), h);
        // SAFETY: 同 Key 重排和同屏缩放保留原生草稿；向同一控件连续投递确认和取消。
        unsafe {
            assert_eq!(GetFocus(), h);
            assert_eq!(GetWindowTextLengthW(h), 1);
            PostMessageW(Some(h), WM_KEYDOWN, WPARAM(VK_RETURN.0.into()), LPARAM(1))?;
            PostMessageW(Some(h), WM_KEYDOWN, WPARAM(VK_ESCAPE.0.into()), LPARAM(1))?;
        }
        app.messages(rx, Instant::now() - now, &mut |_| {})?;
        assert!(app.stage.transient().is_none());
        assert!(
            app.stage
                .drain_events()
                .eq([StageEvent::TransientEnded(ActivityId::new(
                    "region", "query"
                ))])
        );
        assert_eq!(keyboard::foreground_window(), previous);
        Ok(())
    })
}

#[test]
fn transient_click_retires_the_escape_hook_before_foreground_notifications() -> Result<(), Error> {
    fixture(|app, rx, previous| {
        let mut now = Duration::ZERO;
        let t = query(app, false);
        app.publish_transient(t, now);
        app.sync_hook(now)?;
        let w = &mut app.transient.as_mut().unwrap().window;
        settle(&mut w.stage, &mut now);
        w.draw(false, now)?;
        let mut point = None;
        w.stage.draw_commands(|c| {
            if matches!(c.paint, Paint::ScrollText(_)) {
                point = Some(c.rect.midpoint());
            }
        });
        assert!(w.editor.is_none() && app.hook.is_some());
        let point = point.unwrap();
        CURSOR.set(Some(Some(w.display.screen(point))));
        for kind in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
            app.transient_message(&mouse(transient::window(app), kind, point), now);
        }
        let w = transient::window(app);
        assert!(app.hook.is_none() && w.editor.is_some());
        assert_eq!(keyboard::foreground_window(), w.input_window.0);
        // SAFETY: 模拟同一私有桌面的其他窗口接回焦点，不能把父窗到 EDIT 的切换误判为失焦。
        unsafe { SetFocus(Some(previous))? };
        app.messages(rx, Instant::now() - now, &mut |_| {})?;
        assert!(app.stage.transient().is_none());
        assert_eq!(keyboard::foreground_window(), previous);
        Ok(())
    })
}

fn autofocus(app: &mut App, input: Input, now: &mut Duration) -> Result<HWND, Error> {
    app.stage.handle(input, *now);
    settle(&mut app.stage, now);
    app.draw(false, *now)?;
    app.begin_navigation(*now)?;
    app.stage.handle(Input::Key(NavigationKey::Enter), *now);
    settle(&mut app.stage, now);
    app.sync_hook(*now)?;
    Ok(app.editor.as_ref().unwrap().hwnd())
}

#[test]
fn editor_composite_tracks_native_selection_and_restores_the_same_edit() -> Result<(), Error> {
    use island_core::theme::Theme;
    use windows::Win32::Graphics::Gdi::{COLOR_HIGHLIGHT, GetSysColor};
    fixture(|app, _, _| {
        // 在隔离桌面只开 GPU 读回，焦点、选区与分层子窗仍走正式路径。
        app.test = true;
        app.create_renderer()?;
        app.test = false;
        let mut now = Duration::ZERO;
        let h = autofocus(app, note("ABC", single_line()), &mut now)?;
        let capture = |a: &App| a.renderer.as_ref().unwrap().capture(a.display.extent());
        let alpha = || -> Result<u8, Error> {
            let mut value = 0;
            // SAFETY: 只读取隔离桌面当前 EDIT 的合成透明度。
            unsafe { GetLayeredWindowAttributes(h, None, Some(&raw mut value), None)? };
            Ok(value)
        };
        let shader = include_bytes!(concat!(env!("OUT_DIR"), "/blob.ps.cso"));
        let apply =
            |app: &mut App, now: &mut Duration, code: &[u8], background| -> Result<(), Error> {
                let mut theme = Theme {
                    shader: Some(code.into()),
                    editor_composite: true,
                    ..Default::default()
                };
                Arc::make_mut(&mut theme.controls).editor.background = background;
                app.stage.handle(Input::Theme(Some(theme.into())), *now);
                settle(&mut app.stage, now);
                app.sync_hook(*now)?;
                app.draw(false, *now)
            };
        app.draw(false, now)?;
        assert_eq!(alpha()?, 255);
        let before = capture(app)?;
        apply(app, &mut now, shader, None)?;
        assert_eq!(alpha()?, 1);
        let active = capture(app)?;
        assert!(before.bgra != active.bgra);
        let rasters = app.renderer.as_ref().unwrap().rasterizations;
        app.draw(false, now)?;
        assert_eq!(rasters, app.renderer.as_ref().unwrap().rasterizations);
        assert!(!app.needs_clock() && !app.needs_draw(false));
        // SAFETY: 本线程光标显隐配对；只触发一次同步刷新，不等待真实闪烁周期。
        unsafe {
            HideCaret(Some(h))?;
            SendMessageW(h, EM_SCROLLCARET, None, None);
        }
        app.draw(false, now)?;
        let hidden = capture(app)?;
        // SAFETY: 归还上面的 HideCaret 计数，后续输入仍由 EDIT 处理。
        unsafe { ShowCaret(Some(h))? };
        assert!(active.bgra != hidden.bgra);
        // SAFETY: 子类过程必须看见同步选区变化，即使插件没有订阅编辑事件。
        unsafe { SendMessageW(h, EM_SETSEL, None, Some(LPARAM(-1))) };
        assert!(app.needs_draw(false));
        app.draw(false, now)?;
        let selected = capture(app)?;
        assert!(active.bgra != selected.bgra);
        // 只在编辑框内取样，内置着色器将预乘正文叠在不透明黑底上。
        let rect = app.stage.editor_view().unwrap().0.rect;
        let scale = app.display.scale;
        let count = |frame: &crate::Pixels, color: [u8; 4]| {
            let x = ((rect.x * scale).round() as i32 - frame.left) as usize;
            let y = ((rect.y * scale).round() as i32 - frame.top) as usize;
            let width = (rect.width * scale).round() as usize;
            let (pixels, _) = frame.bgra.as_chunks::<4>();
            pixels
                .chunks_exact(frame.width as usize)
                .skip(y)
                .take((rect.height * scale).round() as usize)
                .flat_map(|row| &row[x..x + width])
                .filter(|&&p| p == color)
                .count()
        };
        let tint = Some(Color::rgba(0xC8643280));
        apply(app, &mut now, shader, tint)?;
        assert_eq!(alpha()?, 1);
        let tinted = capture(app)?;
        assert!(count(&tinted, [25, 50, 100, 255]) > 0);
        // SAFETY: 使用系统实际的选区颜色，兼容自定义高对比度方案。
        let [r, g, b, _] = unsafe { GetSysColor(COLOR_HIGHLIGHT) }.to_le_bytes();
        assert!(count(&tinted, [b, g, r, 255]) > 0);
        // SAFETY: 收起选区，保留同一份原生草稿。白字与全透明白底必须能分开。
        unsafe { SendMessageW(h, EM_SETSEL, Some(WPARAM(3)), Some(LPARAM(3))) };
        apply(app, &mut now, shader, Some(Color::rgba(0xFFFFFF00)))?;
        assert_eq!(alpha()?, 1);
        let transparent = capture(app)?;
        assert!(count(&transparent, [255; 4]) > 0);
        assert!(count(&transparent, [0, 0, 0, 255]) > count(&transparent, [255; 4]));
        // 透明白底的系统反色光标是黑色。去掉底色后在黑色胶囊上也要能看清光标。
        // SAFETY: 同一线程显隐配对，强制对照帧不依赖系统的闪烁周期。
        unsafe {
            HideCaret(Some(h))?;
            SendMessageW(h, EM_SCROLLCARET, None, None);
        }
        app.draw(false, now)?;
        let transparent_hidden = capture(app)?;
        // SAFETY: 恢复原生光标；其位置和显隐始终由原 EDIT 管理。
        unsafe { ShowCaret(Some(h))? };
        assert!(count(&transparent, [255; 4]) > count(&transparent_hidden, [255; 4]));
        let rasters = app.renderer.as_ref().unwrap().rasterizations;
        app.draw(false, now)?;
        assert_eq!(rasters, app.renderer.as_ref().unwrap().rasterizations);
        assert!(!app.needs_clock() && !app.needs_draw(false));
        // SAFETY: 通过原生控件替换选区，输入法上下文和点击目标仍属于同一 HWND。
        unsafe {
            let mut r = RECT::default();
            GetWindowRect(h, &mut r)?;
            let center = POINT {
                x: (r.left + r.right) / 2,
                y: (r.top + r.bottom) / 2,
            };
            assert_eq!(WindowFromPoint(center), h);
            let context = ImmGetContext(h);
            assert!(!context.is_invalid());
            let _ = ImmReleaseContext(h, context);
            SendMessageW(h, EM_SETSEL, None, Some(LPARAM(-1)));
            SendMessageW(h, WM_CHAR, Some(WPARAM('D' as usize)), Some(LPARAM(1)));
        }
        assert!(app.needs_draw(false));
        apply(app, &mut now, b"invalid shader", tint)?;
        assert_eq!(alpha()?, 255);
        assert!(!app.renderer.as_ref().unwrap().has_editor_pixels());
        // SAFETY: 无效着色器只影响显示，焦点和原生撤销记录应完整保留。
        unsafe {
            assert_eq!(GetFocus(), h);
            assert_eq!(GetWindowTextLengthW(h), 1);
            assert_ne!(SendMessageW(h, WM_UNDO, None, None).0, 0);
            assert_eq!(GetWindowTextLengthW(h), 3);
        }
        // 即使着色器不可用，回到阅读态也应使用原主题的底色 alpha。
        app.stage.handle(Input::CancelInteraction, now);
        // 和消息泵一样先更新帧快照，绘制端才能看到退出编辑后的正文版本。
        assert!(app.advance(0., now)?);
        app.draw(false, now)?;
        let reading = capture(app)?;
        assert!(count(&reading, [25, 50, 100, 255]) > 0);
        Ok(())
    })
}

#[test]
fn reopen_editor_in_expanded_activity_accepts_native_input() -> Result<(), Error> {
    fixture(|app, rx, _| {
        let mut now = Duration::ZERO;
        let open = || Input::OpenActivity(ActivityId::new("region", "editor"), false);
        app.stage.handle(activity("editor", 1), now);
        settle(&mut app.stage, &mut now);
        app.stage.handle(open(), now);
        settle(&mut app.stage, &mut now);
        app.draw(false, now)?;
        for multiline in [false, true, true, false] {
            let mut options = single_line();
            options.style.multiline = multiline;
            app.stage.handle(note("原", options), now);
            settle(&mut app.stage, &mut now);
            app.draw(false, now)?;
            app.sync_hook(now)?;
            assert!(app.editor.is_none(), "刷新不能借焦点");
            app.stage.handle(open(), now);
            settle(&mut app.stage, &mut now);
            app.sync_hook(now)?;
            let child = app.editor.as_ref().expect("明确展开后应能输入").hwnd();
            // SAFETY: 消息只送到本线程测试窗口新建的 EDIT，缓冲区长度由切片指定。
            unsafe {
                assert_eq!(GetFocus(), child);
                PostMessageW(Some(child), WM_CHAR, WPARAM('改' as usize), LPARAM(1))?;
            }
            app.messages(rx, Instant::now() - now, &mut |_| {})?;
            let mut text = [0u16; 8];
            // SAFETY: 子窗口仍由当前测试持有，GetWindowTextW 按切片长度写入。
            let len = unsafe { GetWindowTextW(child, &mut text) };
            assert_eq!(String::from_utf16_lossy(&text[..len as usize]), "原改");
            app.stage.handle(activity("editor", 1), now);
            settle(&mut app.stage, &mut now);
            app.sync_hook(now)?;
            assert!(app.editor.is_none());
        }
        Ok(())
    })
}

#[test]
fn screenshot_hide_excludes_and_restores_the_render_window_and_editor() -> Result<(), Error> {
    fixture(|app, _, _| {
        app.apply_screenshot_hide(true);
        let mut now = Duration::ZERO;
        let child = autofocus(app, note("草稿", single_line()), &mut now)?;
        // SAFETY: 在私有桌面上查询本线程编辑框实际所属的顶层窗口。
        let parent = unsafe { GetAncestor(child, GA_ROOT) };
        let check = |expected| -> Result<(), Error> {
            for hwnd in [app.render_window.0, parent] {
                let mut affinity = 0;
                // SAFETY: 两个顶层窗口在本次编辑期间均由 app 持有。
                unsafe { GetWindowDisplayAffinity(hwnd, &mut affinity)? };
                assert_eq!(affinity, expected);
            }
            Ok(())
        };
        check(WDA_EXCLUDEFROMCAPTURE.0)?;
        app.apply_screenshot_hide(false);
        check(WDA_NONE.0)?;
        app.apply_screenshot_hide(true);
        check(WDA_EXCLUDEFROMCAPTURE.0)
    })
}

#[test]
fn editor_commits_valid_characters_after_a_truncated_surrogate_and_deletion() -> Result<(), Error> {
    fixture(|app, rx, _| {
        let mut now = Duration::ZERO;
        let mut options = single_line();
        options.max_length = 6;
        let h = autofocus(app, note("AB", options), &mut now)?;
        // 代理对的两半可跨消息批次到达，采样不能把完整的 emoji 误删。
        for unit in "😀D".encode_utf16() {
            // SAFETY: 只给本线程持有焦点的 EDIT 投递字符。
            unsafe { PostMessageW(Some(h), WM_CHAR, WPARAM(unit.into()), LPARAM(1))? };
            app.messages(rx, Instant::now() - now, &mut |_| {})?;
        }
        let truncated = [0xd83d_u16, 0];
        // SAFETY: 只向本线程 EDIT 同步传入 NUL 结尾的缓冲。模拟粘贴截断后，采样前又删除了前缀。
        unsafe {
            SendMessageW(h, EM_SETSEL, Some(WPARAM(2)), Some(LPARAM(2)));
            SendMessageW(
                h,
                EM_REPLACESEL,
                Some(WPARAM(1)),
                Some(LPARAM(truncated.as_ptr() as isize)),
            );
            SendMessageW(h, EM_SETSEL, None, Some(LPARAM(2)));
            SendMessageW(h, WM_CLEAR, None, None);
            let len = GetWindowTextLengthW(h) as usize;
            SendMessageW(h, EM_SETSEL, Some(WPARAM(len - 1)), Some(LPARAM(-1)));
            PostMessageW(Some(h), WM_KEYDOWN, WPARAM(VK_TAB.0.into()), LPARAM(1))?;
        }
        app.messages(rx, Instant::now() - now, &mut |_| {})?;
        let events = app.stage.drain_events().collect::<Vec<_>>();
        assert!(
            matches!(&events[..], [StageEvent::TextEditor(e)] if e.kind == EditorEvent::Commit && &*e.text == "😀D"
            && e.selection == TextSelection { start: 1, length: 1 }),
            "{events:?}"
        );
        Ok(())
    })
}

#[test]
fn editor_readonly_blocks_alt_backspace_without_discarding_undo() -> Result<(), Error> {
    fixture(|app, rx, _| {
        let mut now = Duration::ZERO;
        let h = autofocus(app, note("ABC", single_line()), &mut now)?;
        // SAFETY: 本线程编辑框中建立一条可撤销的输入，再走消息泵的 Alt+Backspace 路径。
        unsafe { SendMessageW(h, WM_CHAR, Some(WPARAM('D' as usize)), Some(LPARAM(1))) };
        for readonly in [true, false] {
            let mut options = single_line();
            options.readonly = readonly;
            app.stage.handle(note("ABC", options), now);
            app.sync_hook(now)?;
            // SAFETY: 不修改全局键盘状态，位 29 表示系统组合键。
            unsafe {
                PostMessageW(
                    Some(h),
                    WM_SYSKEYDOWN,
                    WPARAM(VK_BACK.0.into()),
                    LPARAM(0x200e0001),
                )?
            };
            app.messages(rx, Instant::now() - now, &mut |_| {})?;
            // SAFETY: 读取同一 EDIT 的原生正文长度。
            assert_eq!(
                unsafe { GetWindowTextLengthW(h) },
                if readonly { 4 } else { 3 }
            );
        }
        Ok(())
    })
}

#[test]
fn editor_repairs_pasted_text_with_consistent_caret_and_native_undo() -> Result<(), Error> {
    fixture(|app, rx, _| {
        let mut now = Duration::ZERO;
        // 直接送入截断后的高代理，兼容整对拒绝而非截断的系统版本。
        let truncated = [0xd83d, 0];
        for (multiline, max_length, paste, expected) in [
            (false, 5, PCWSTR(truncated.as_ptr()), "ABCD"),
            (true, 6, w!("\u{2028}"), "ABCD\n"),
            (true, 8, w!("a\nb"), "ABCDa\nb"),
            (true, 7, w!("a\nb"), "ABCDa b"),
        ] {
            let mut options = EditorOptions {
                max_length,
                autofocus: true,
                selection: Some(TextSelection {
                    start: 4,
                    length: 1,
                }),
                events: EditorEvent::Change.bit(),
                ..Default::default()
            };
            options.style.multiline = multiline;
            let h = autofocus(app, note("ABCDX", options), &mut now)?;
            // SAFETY: 用同步替换选区模拟粘贴，不读写用户剪贴板。
            unsafe {
                SendMessageW(
                    h,
                    EM_REPLACESEL,
                    Some(WPARAM(1)),
                    Some(LPARAM(paste.0 as isize)),
                )
            };
            app.messages(rx, Instant::now() - now, &mut |_| {})?;
            let events = app.stage.drain_events().collect::<Vec<_>>();
            let [StageEvent::TextEditor(edit)] = &events[..] else {
                panic!("{events:?}")
            };
            assert_eq!(&*edit.text, expected);
            assert_eq!(edit.selection.start, expected.chars().count());
            assert_eq!(edit.selection.length, 0);
            let mut buf = [0; 10];
            // SAFETY: 核对本线程控件中的文字和光标，再投递 Ctrl+Z 的字符消息。
            unsafe {
                let len = GetWindowTextW(h, &mut buf) as usize;
                assert_eq!(
                    String::from_utf16(&buf[..len]).unwrap(),
                    expected.replace('\n', "\r\n")
                );
                assert_eq!(
                    SendMessageW(h, EM_GETSEL, None, None).0 as usize,
                    len | len << 16
                );
                PostMessageW(Some(h), WM_CHAR, WPARAM(0x1a), LPARAM(1))?;
            }
            app.messages(rx, Instant::now() - now, &mut |_| {})?;
            let events = app.stage.drain_events().collect::<Vec<_>>();
            assert!(
                matches!(&events[..], [StageEvent::TextEditor(e)] if &*e.text == "ABCDX"),
                "粘贴 {expected:?} 后撤销未恢复原文：{events:?}"
            );
            app.stage.handle(Input::EndNavigation, now);
            app.sync_hook(now)?;
        }
        Ok(())
    })
}

#[test]
fn editor_owns_child_focus_and_commits_once_on_blur() -> Result<(), Error> {
    fixture(|app, rx, previous| {
        let original = note(
            &"第一行\n第二行\n".repeat(10),
            EditorOptions {
                events: EditorEvent::Commit.bit() | EditorEvent::Submit.bit(),
                ..Default::default()
            },
        );
        let mut now = Duration::ZERO;
        app.stage.handle(original.clone(), now);
        let click = |app: &mut App, p: Point, now| -> Result<(), Error> {
            CURSOR.set(Some(Some(app.display.screen(p))));
            for kind in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
                app.pointer_message(&mouse(app, kind, p), now)?;
            }
            Ok(())
        };
        settle(&mut app.stage, &mut now);
        app.draw(false, now)?;
        click(app, app.stage.frame().blobs[0].contour.center, now)?;
        settle(&mut app.stage, &mut now);
        app.draw(false, now)?;
        assert_eq!(keyboard::foreground_window(), previous);
        let mut point = None;
        app.stage.draw_commands(|c| {
            if matches!(c.paint, Paint::ScrollText(_)) {
                point = Some(c.rect.midpoint());
            }
        });
        let point = point.unwrap();
        click(app, point, now)?;
        let child = app.editor.as_ref().unwrap().hwnd();
        assert!(app.hook.is_none(), "候选窗在岛外也不应触发外点收起");
        let start = Instant::now() - now;
        // SAFETY: 在隔离桌面的本线程控件中滚到文末，再分两次送入一格滚轮。
        let first = unsafe {
            let end = GetWindowTextLengthW(child);
            SendMessageW(
                child,
                EM_SETSEL,
                Some(WPARAM(end as usize)),
                Some(LPARAM(end as isize)),
            );
            SendMessageW(child, EM_SCROLLCARET, None, None);
            for (p, delta) in [(Point::new(0., 0.), 120), (point, 20), (point, 100)] {
                let pos = app.display.screen(p);
                let lp = LPARAM(((pos.y as u16 as isize) << 16) | pos.x as u16 as isize);
                PostMessageW(Some(child), WM_MOUSEWHEEL, WPARAM(delta << 16), lp)?;
            }
            SendMessageW(child, EM_GETFIRSTVISIBLELINE, None, None).0
        };
        app.messages(rx, start, &mut |_| {})?;
        // 新快照改用单行时，应保留正在编辑的多行控件以及它的 Enter 换行策略。
        app.stage.handle(note("单行", single_line()), now);
        app.sync_hook(now)?;
        // SAFETY: 只向本线程创建的编辑子窗口投递按键，输入上下文原样归还。
        unsafe {
            assert!(first > 3);
            assert_eq!(
                SendMessageW(child, EM_GETFIRSTVISIBLELINE, None, None).0,
                first - 3
            );
            assert_eq!(GetFocus(), child);
            assert_eq!(GetParent(child)?, app.input_window.0);
            assert!(IsWindowVisible(child).as_bool());
            let context = ImmGetContext(child);
            assert!(!context.is_invalid());
            let _ = ImmReleaseContext(child, context);
            SendMessageW(child, EM_SETSEL, None, Some(LPARAM(-1)));
            PostMessageW(Some(child), WM_CHAR, WPARAM('岛' as usize), LPARAM(1))?;
            PostMessageW(
                Some(child),
                WM_KEYDOWN,
                WPARAM(VK_RETURN.0.into()),
                LPARAM(1),
            )?;
        }
        app.messages(rx, start, &mut |_| {})?;
        app.stage.handle(original, now);
        app.sync_hook(now)?;
        assert_eq!(app.editor.as_ref().unwrap().hwnd(), child);
        CURSOR.set(Some(None));
        app.sync_cursor(now)?;
        settle(&mut app.stage, &mut now);
        app.draw(false, now)?;
        let frames = app.stats.frame;
        // SAFETY: 只向当前线程持有焦点的编辑子窗口投递字符。
        unsafe {
            assert_eq!(GetFocus(), child);
            PostMessageW(Some(child), WM_CHAR, WPARAM('内' as usize), LPARAM(1))?;
        }
        app.messages(rx, Instant::now() - now, &mut |_| {})?;
        let changed = app.advance(0., now)?;
        assert!(!app.needs_clock() && !app.needs_draw(changed));
        eprintln!(
            "editor_setup_frames={frames} missed_periods={} typing_draw={changed}",
            app.stats.dropped
        );
        // SAFETY: 同一 UI 线程真实切换窗口焦点，验证异步失焦通知及重复通知去重。
        unsafe {
            keyboard::tests::FOREGROUND.set(Some(previous));
            let _ = SetFocus(Some(previous));
        }
        app.messages(rx, Instant::now() - now, &mut |_| {})?;
        assert!(app.editor.is_none() && app.keyboard_focus.is_none());
        assert!(!app.user_expanded());
        assert_eq!(keyboard::foreground_window(), previous);
        let events = app.stage.drain_events().collect::<Vec<_>>();
        assert!(
            matches!(&events[..], [StageEvent::TextEditor(e)]
                if e.kind == EditorEvent::Commit && e.path.generation == 3 && e.text.as_ref() == "岛\n内"),
            "{events:?}"
        );
        // 键盘从导航焦点切到原生控件，Tab 结束未改动的编辑时只归还一次焦点。
        settle(&mut app.stage, &mut now);
        app.draw(false, now)?;
        app.begin_navigation(now)?;
        let press = |app: &mut App, key: VIRTUAL_KEY, now| -> Result<(), Error> {
            // SAFETY: 本线程独占隔离桌面中的父输入窗与编辑子窗口。
            unsafe {
                let hwnd = app.editor.as_ref().map_or(app.input_window.0, |e| e.hwnd());
                assert_eq!(GetFocus(), hwnd);
                PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(key.0.into()), LPARAM(1))?;
            }
            app.messages(rx, Instant::now() - now, &mut |_| {})?;
            Ok(())
        };
        press(app, VK_RETURN, now)?;
        settle(&mut app.stage, &mut now);
        assert!(app.user_expanded() && app.stage.focus_ring().is_some());
        app.draw(false, now)?;
        assert_eq!(
            app.stage
                .focused_button()
                .and_then(|b| b.accessible_name.as_deref()),
            Some("编辑正文")
        );
        press(app, VK_RETURN, now)?;
        assert!(app.editor.is_some());
        press(app, VK_TAB, now)?;
        assert!(app.editor.is_none() && app.stage.drain_events().next().is_none());
        assert!(!app.user_expanded() && app.keyboard_focus.is_none());
        assert_eq!(keyboard::foreground_window(), previous);
        Ok(())
    })
}

#[test]
fn editor_keeps_draft_selection_and_undo_while_migration_covers_it() -> Result<(), Error> {
    fixture(|app, rx, _| {
        let mut now = Duration::ZERO;
        let mut note = note(
            "ABC",
            EditorOptions {
                autofocus: true,
                events: EditorEvent::Submit.bit(),
                max_length: 5,
                ..Default::default()
            },
        );
        let Input::Command(HostCommand::Upsert(a)) = &mut note else {
            unreachable!()
        };
        a.views.compact_leading = Some(View::text("图", TextStyle::Title).key("icon"));
        a.views.expanded.size = ExpandedSize::M;
        a.views.expanded.center = Some(View::text("便签", TextStyle::Title));
        a.views.expanded.bottom.as_mut().unwrap().common.opacity = 0.3;
        app.stage
            .handle(Input::DockPosition(DockPosition::BottomCenter), now);
        let h = autofocus(app, note.clone(), &mut now)?;
        let alpha = || -> Result<u8, Error> {
            let mut alpha = 0;
            // SAFETY: 只读隔离桌面上本线程创建的分层编辑框。
            unsafe { GetLayeredWindowAttributes(h, None, Some(&raw mut alpha), None)? };
            Ok(alpha)
        };
        assert_eq!(alpha()?, 77);
        // SAFETY: 四个字符后只余一个 UTF-16 单元，真实按键路径必须拒绝不完整的 CRLF。
        unsafe {
            PostMessageW(Some(h), WM_CHAR, WPARAM('D' as usize), LPARAM(1))?;
            PostMessageW(
                Some(h),
                WM_KEYDOWN,
                WPARAM(VK_RETURN.0.into()),
                LPARAM(0x001C0001),
            )?;
        }
        app.messages(rx, Instant::now() - now, &mut |_| {})?;
        // SAFETY: 为换档前的草稿设置非空选区。
        unsafe {
            assert_eq!(GetWindowTextLengthW(h), 4);
            SendMessageW(h, EM_SETSEL, Some(WPARAM(1)), Some(LPARAM(3)));
        }

        // 底部 Dock 的图标迁入顶行时穿过正文，不能把临时遮挡当作文档退场。
        let Input::Command(HostCommand::Upsert(a)) = &mut note else {
            unreachable!()
        };
        a.views.expanded.size = ExpandedSize::L;
        a.views.expanded.leading = a.views.compact_leading.clone();
        a.views.expanded.bottom.as_mut().unwrap().common.opacity = 1.;
        app.stage.handle(note, now);
        app.sync_hook(now)?;
        assert_eq!(alpha()?, 0);
        for _ in 0..180 {
            now += Duration::from_millis(7);
            if !app.advance(0.007, now)? {
                break;
            }
            assert_eq!(app.editor.as_ref().unwrap().hwnd(), h);
        }
        assert_eq!(alpha()?, 255);
        // SAFETY: 查询同一编辑框，并用系统撤销栈恢复修改前的正文。
        unsafe {
            assert_eq!(GetFocus(), h);
            assert_eq!(SendMessageW(h, EM_GETSEL, None, None).0, 1 | 3 << 16);
            let mut buf = [0; 8];
            assert_eq!(GetWindowTextW(h, &mut buf), 4);
            assert_eq!(&buf[..4], &[65, 66, 67, 68]);
            assert_ne!(SendMessageW(h, WM_UNDO, None, None).0, 0);
            assert_eq!(GetWindowTextLengthW(h), 3);
        }
        Ok(())
    })
}

#[test]
fn editor_autofocus_selection_limits_readonly_and_exit_events() -> Result<(), Error> {
    use EditorEvent::*;

    fixture(|app, rx, previous| {
        let mut now = Duration::ZERO;
        let drain = |app: &mut App| {
            app.stage
                .drain_events()
                .filter_map(|event| match event {
                    StageEvent::TextEditor(e) => Some((e.kind, e.text.to_string(), e.selection)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        for (multiline, cancel) in [(false, false), (true, true), (true, false)] {
            let text = if multiline { "😀\n甲" } else { "😀甲" };
            let selected = TextSelection {
                start: usize::from(multiline) + 1,
                length: 1,
            };
            let input = |readonly, selection| {
                note(
                    text,
                    EditorOptions {
                        style: ScrollStyle {
                            font: Some("Consolas".into()),
                            size: 18.,
                            multiline,
                            ..TextStyle::Title.into()
                        },
                        color: Color::rgb(0x56D3AA),
                        autofocus: true,
                        readonly,
                        selection: Some(selection),
                        max_length: if multiline { 5 } else { 3 },
                        submit_on_enter: true,
                        events: Focus.bit()
                            | Change.bit()
                            | SelectionChange.bit()
                            | Commit.bit()
                            | Submit.bit()
                            | Cancel.bit()
                            | Blur.bit(),
                    },
                )
            };
            let h = autofocus(app, input(true, selected), &mut now)?;
            app.draw(false, now)?;
            let send = |app: &mut App, msg, key| -> Result<(), Error> {
                // SAFETY: 消息只发给本轮获焦的隔离桌面 EDIT。
                unsafe { PostMessageW(Some(h), msg, WPARAM(key), LPARAM(1))? };
                app.messages(rx, Instant::now() - now, &mut |_| {})?;
                Ok(())
            };
            // SAFETY: 只查询测试子窗口的原生样式与选区，返回值按 UTF-16 计。
            unsafe {
                assert_eq!(GetFocus(), h);
                assert_eq!(GetWindowLongW(h, GWL_STYLE) & ES_MULTILINE != 0, multiline);
                let start = if multiline { 4 } else { 2 };
                assert_eq!(
                    SendMessageW(h, EM_GETSEL, None, None).0,
                    start | (start + 1) << 16
                );
            }
            assert_eq!(drain(app), [(Focus, text.to_string(), selected)]);
            if multiline && !cancel {
                // 多行也能改为 Enter 确认；正文未变时不能误报提交。
                send(app, WM_KEYDOWN, VK_RETURN.0.into())?;
                assert_eq!(
                    drain(app),
                    [
                        (Submit, text.to_string(), selected),
                        (Blur, text.to_string(), selected)
                    ]
                );
                assert!(app.user_expanded());
                assert!(app.editor.is_none() && app.keyboard_focus.is_none());
                assert_nonactivating(app.input_window.0);
                assert_eq!(keyboard::foreground_window(), previous);
                continue;
            }
            send(app, WM_CHAR, '只' as usize)?;
            assert!(drain(app).is_empty());
            app.stage.handle(input(false, selected), now);
            app.sync_hook(now)?;
            send(app, WM_CHAR, '乙' as usize)?;
            send(app, WM_CHAR, '丙' as usize)?;
            let draft = text.replace('甲', "乙");
            let end = TextSelection {
                start: selected.start + 1,
                length: 0,
            };
            assert_eq!(
                drain(app),
                [
                    (Change, draft.clone(), end),
                    (SelectionChange, draft.clone(), end)
                ]
            );
            // 只剩一个单元时，输入非 BMP 字符不能留下半个代理对，破坏后续编辑。
            send(app, WM_CHAR, VK_BACK.0.into())?;
            for unit in "😀".encode_utf16() {
                send(app, WM_CHAR, unit.into())?;
            }
            send(app, WM_CHAR, '乙' as usize)?;
            let recovered = drain(app);
            assert!(
                matches!(recovered.last(), Some((SelectionChange, t, s)) if t == &draft && *s == end),
                "{multiline}: {recovered:?}"
            );
            // 更新选区只移动光标，不覆盖本地正文；同参数刷新不会再次强制移焦。
            let start = TextSelection::default();
            app.stage.handle(input(false, start), now);
            app.sync_hook(now)?;
            app.messages(rx, Instant::now() - now, &mut |_| {})?;
            assert_eq!(drain(app), [(SelectionChange, draft.clone(), start)]);
            send(app, WM_KEYDOWN, VK_RIGHT.0.into())?;
            let moved = drain(app);
            assert!(
                matches!(moved.last(), Some((SelectionChange, t, s)) if t == &draft && s.start == 1 && s.length == 0),
                "{moved:?}"
            );
            if cancel {
                send(app, WM_KEYDOWN, VK_ESCAPE.0.into())?;
                assert_eq!(
                    drain(app),
                    [
                        (Cancel, text.to_string(), selected),
                        (Blur, text.to_string(), selected)
                    ]
                );
            } else {
                send(app, WM_KEYDOWN, VK_RETURN.0.into())?;
                let events = drain(app);
                assert!(
                    matches!(&events[..], [(Commit, t, _), (Submit, u, _), (Blur, v, _)] if [t, u, v] == [&draft; 3]),
                    "{events:?}"
                );
            }
            assert_eq!(app.user_expanded(), !cancel);
            assert!(app.editor.is_none() && app.keyboard_focus.is_none());
            assert_nonactivating(app.input_window.0);
            assert_eq!(keyboard::foreground_window(), previous);
        }
        Ok(())
    })
}

#[test]
fn ctrl_enter_keeps_the_activity_expanded_only_with_on_submit() -> Result<(), Error> {
    use EditorEvent::*;
    use island_core::activity::Presentation::{Compact, Expanded};

    fixture(|app, rx, previous| {
        let mut now = Duration::ZERO;
        let id = ActivityId::new("region", "editor");
        let other = ActivityId::new("region", "other");
        app.stage.handle(
            Input::Restore(DetachedGroup {
                members: vec![other.clone()],
                placement: Placement::clamped(0.25, 0.7),
            }),
            now,
        );
        app.stage.handle(activity("other", 1), now);
        app.stage
            .handle(Input::OpenActivity(other.clone(), false), now);
        for (events, expected, presentation) in [
            (Commit.bit(), &[Commit][..], Compact),
            (Commit.bit() | Blur.bit(), &[Commit, Blur], Compact),
            (
                Commit.bit() | Submit.bit() | Blur.bit(),
                &[Commit, Submit, Blur],
                Expanded,
            ),
        ] {
            let options = EditorOptions {
                autofocus: true,
                events,
                ..Default::default()
            };
            app.stage.handle(note("甲\n", options), now);
            app.stage
                .handle(Input::OpenActivity(id.clone(), false), now);
            settle(&mut app.stage, &mut now);
            app.draw(false, now)?;
            app.sync_hook(now)?;
            let h = app.editor.as_ref().unwrap().hwnd();
            let point = app.stage.editor_view().unwrap().0.rect.midpoint();
            // 快捷键展开后须实际移入；停在上一轮相同坐标不会启动移出计时。
            CURSOR.set(Some(None));
            app.sync_cursor(now)?;
            CURSOR.set(Some(Some(app.display.screen(point))));
            app.sync_cursor(now)?;
            let mut original = [0; 256];
            // SAFETY: 只向私有桌面获焦的 EDIT 投递消息，Ctrl 只在本线程消息队列置位。
            unsafe {
                assert_eq!(GetFocus(), h);
                PostMessageW(Some(h), WM_CHAR, WPARAM('乙' as usize), LPARAM(1))?;
                PostMessageW(Some(h), WM_KEYDOWN, WPARAM(VK_RETURN.0.into()), LPARAM(1))?;
                GetKeyboardState(&mut original)?;
                let mut keys = [0; 256];
                keys[VK_CONTROL.0 as usize] = 0x80;
                SetKeyboardState(&keys)?;
            }
            let result = app.messages(rx, Instant::now() - now, &mut |_| {});
            // SAFETY: 先还原本线程键盘状态，再传播消息泵的错误。
            unsafe { SetKeyboardState(&original)? };
            assert!(result?);
            let edits = app.stage.drain_events().filter_map(|event| match event {
                StageEvent::TextEditor(e) => {
                    assert_eq!(e.id, id);
                    assert_eq!(&*e.text, "甲\n乙");
                    Some(e.kind)
                }
                _ => None,
            });
            assert!(edits.eq(expected.iter().copied()));
            assert_eq!(app.stage.presentation(&id), Some(presentation));
            assert_eq!(app.stage.presentation(&other), Some(Expanded));
            assert!(app.editor.is_none() && app.keyboard_focus.is_none());
            // SAFETY: 仅查询刚才获得焦点的私有桌面子窗口是否仍存活。
            assert!(!unsafe { IsWindow(Some(h)) }.as_bool());
            assert_nonactivating(app.input_window.0);
            assert_eq!(keyboard::foreground_window(), previous);
        }
        // 确认回调只发布下一字段；刷新不能重新借焦点或延长移出保护。
        app.stage.handle(note("下一项", single_line()), now);
        settle(&mut app.stage, &mut now);
        app.sync_hook(now)?;
        app.draw(false, now)?;
        let mut visible = false;
        app.stage.draw_commands(|c| {
            visible |= c.interactive
                && matches!(c.paint, Paint::ScrollText(run) if &*run.content == "下一项");
        });
        assert!(visible && app.editor.is_none() && app.keyboard_focus.is_none());
        assert_eq!(keyboard::foreground_window(), previous);
        CURSOR.set(Some(None));
        app.sync_cursor(now)?;
        assert_eq!(app.stage.collapse_deadline(), Some(now + COLLAPSE_DELAY));
        app.advance(0., now + COLLAPSE_DELAY)?;
        assert_eq!(app.stage.presentation(&id), Some(Compact));
        assert_eq!(app.stage.presentation(&other), Some(Expanded));
        Ok(())
    })
}

#[test]
fn click_button_while_editing_commits_and_defers_focus_return() -> Result<(), Error> {
    use island_core::activity::{ActivityViews, ExpandedSize, ExpandedViews};
    use island_core::layout::{Identity, NodeId, Slot};
    use island_core::view::{Button, ButtonHold};
    fixture(|app, rx, previous| {
        let mut now = Duration::ZERO;
        let activity = |content: &str, hold: Option<ButtonHold>| {
            let editor = View::new(ViewKind::TextEditor {
                content: content.into(),
                placeholder: "".into(),
                options: Arc::new(EditorOptions {
                    autofocus: true,
                    ..Default::default()
                }),
                generation: 3,
            })
            .key("body");
            let send = View::new(ViewKind::Button {
                child: Box::new(View::text("发送", TextStyle::Label)),
                options: Button {
                    accessible_name: Some("发送".into()),
                    hold,
                    ..Default::default()
                },
                generation: 3,
            })
            .key("send");
            ActivitySnapshot {
                id: ActivityId::new("mail", "inbox"),
                channel: "default".into(),
                priority: 50,
                active: true,
                prevent_auto_hide: false,
                accent: None,
                views: ActivityViews {
                    compact_leading: Some(View::text("A", TextStyle::Caption)),
                    compact_trailing: Some(View::text("A", TextStyle::Caption)),
                    minimal: Some(View::text("A", TextStyle::Caption)),
                    expanded: ExpandedViews {
                        size: ExpandedSize::Xl,
                        center: Some(View::text("回复", TextStyle::Title)),
                        trailing: Some(send),
                        bottom: Some(editor),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            }
        };
        app.stage.handle(
            Input::Command(HostCommand::Upsert(Box::new(activity(
                "收件人: a@b.cn\n\n原",
                None,
            )))),
            now,
        );
        settle(&mut app.stage, &mut now);
        app.draw(false, now)?;
        let click = |app: &mut App,
                     p: Point,
                     rx: &mailbox::InputReceiver,
                     now: &mut Duration|
         -> Result<(), Error> {
            CURSOR.set(Some(Some(app.display.screen(p))));
            for kind in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
                let m = mouse(app, kind, p);
                // SAFETY: 仅向本线程私有的输入窗投递其客户端坐标消息。
                unsafe { PostMessageW(Some(app.input_window.0), m.message, m.wParam, m.lParam)? };
            }
            let start = Instant::now();
            assert!(app.messages(rx, start, &mut |_| {})?);
            *now += start.elapsed();
            settle(&mut app.stage, now);
            app.draw(false, *now)
        };
        let center = app.stage.frame().blobs[0].contour.center;
        click(app, center, rx, &mut now)?;
        let mut edit_point = None;
        let mut btn_point = None;
        app.stage.draw_commands(|c| {
            if c.path.slot == Slot::Bottom && matches!(c.paint, Paint::ScrollText(_)) {
                edit_point = Some(c.rect.midpoint());
            }
            if matches!(c.paint, Paint::Button(_)) {
                btn_point = Some(c.rect.midpoint());
            }
        });
        let edit_point = edit_point.expect("editor slot");
        let btn_point = btn_point.expect("button");
        click(app, edit_point, rx, &mut now)?;
        let child = app.editor.as_ref().unwrap().hwnd();
        // 在原生编辑框末尾输入，再由另一份同 Key 快照刷新来覆盖编辑中的布局更新。
        // SAFETY: 目标是本线程新建且当前持有焦点的编辑子窗口。
        unsafe {
            let end = GetWindowTextLengthW(child);
            SendMessageW(
                child,
                EM_SETSEL,
                Some(WPARAM(end as usize)),
                Some(LPARAM(end as isize)),
            );
            for unit in "改".encode_utf16() {
                SendMessageW(child, WM_CHAR, Some(WPARAM(unit as usize)), Some(LPARAM(1)));
            }
        }
        app.stage.handle(
            Input::Command(HostCommand::Upsert(Box::new(activity(
                "收件人: a@b.cn\n\n原改",
                None,
            )))),
            now,
        );
        settle(&mut app.stage, &mut now);
        app.draw(false, now)?;
        // 只按下按钮：结束编辑后不能在同一次按住期间归还前台、焦点或提前挂上岛外监听。
        CURSOR.set(Some(Some(app.display.screen(btn_point))));
        let down = mouse(app, WM_LBUTTONDOWN, btn_point);
        // SAFETY: 消息只送达本线程私有的输入窗。
        unsafe {
            PostMessageW(
                Some(app.input_window.0),
                down.message,
                down.wParam,
                down.lParam,
            )?;
        }
        let start = Instant::now();
        assert!(app.messages(rx, start, &mut |_| {})?);
        now += start.elapsed();
        assert!(app.editor.is_none(), "按下已结束编辑");
        assert!(app.stage.pointer_captured(), "按钮保持按下");
        assert!(app.captured.is_some(), "捕获留在本次手势");
        assert!(
            app.keyboard_focus.is_some() && keyboard::foreground_window() == app.input_window.0,
            "松手前提前归还前台会被 WM_CANCELMODE 当成取消并丢掉点击"
        );
        assert!(
            app.hook.is_none(),
            "松手归还前台前不能提前启动岛外监听，否则归还前台会误报外部窗口交互"
        );
        // 松手后交付 Click，归还键盘焦点后再启动岛外监听。
        let up = mouse(app, WM_LBUTTONUP, btn_point);
        // SAFETY: 消息只送达本线程私有的输入窗。
        unsafe {
            PostMessageW(Some(app.input_window.0), up.message, up.wParam, up.lParam)?;
        }
        let start = Instant::now();
        assert!(app.messages(rx, start, &mut |_| {})?);
        now += start.elapsed();
        settle(&mut app.stage, &mut now);
        app.draw(false, now)?;
        let events: Vec<_> = app.stage.drain_events().collect();
        assert!(
            matches!(
                &events[..],
                [
                    StageEvent::TextEditor(commit),
                    StageEvent::Click { node, .. }
                ] if commit.kind == EditorEvent::Commit
                    && commit.text.as_ref() == "收件人: a@b.cn\n\n原改"
                    && *node == NodeId::Stable(Identity::Key("send".into()))
            ),
            "{events:?}"
        );
        assert!(app.captured.is_none() && app.keyboard_focus.is_none());
        assert_eq!(keyboard::foreground_window(), previous);
        assert!(app.hook.is_some() && app.hook.as_ref().unwrap().key_scope().is_none());
        let changed = app.advance(0., now)?;
        assert!(!app.needs_clock() && !app.needs_draw(changed));
        eprintln!(
            "deferred_focus_frames={} missed_periods={} settled_idle={}",
            app.stats.frame,
            app.stats.dropped,
            !app.needs_clock()
        );

        // 编辑中按住需 Esc 取消的长按按钮时，仍由当前输入窗直接处理 Esc 并在取消后归还焦点。
        app.stage.handle(
            Input::Command(HostCommand::Upsert(Box::new(activity(
                "收件人: a@b.cn\n\n原改",
                Some(ButtonHold {
                    long_press: true,
                    repeat_ms: None,
                }),
            )))),
            now,
        );
        settle(&mut app.stage, &mut now);
        app.draw(false, now)?;
        click(app, edit_point, rx, &mut now)?;
        assert!(app.editor.is_some());
        let down = mouse(app, WM_LBUTTONDOWN, btn_point);
        // SAFETY: 消息只送达本线程私有的输入窗。
        unsafe {
            PostMessageW(
                Some(app.input_window.0),
                down.message,
                down.wParam,
                down.lParam,
            )?;
        }
        let start = Instant::now();
        assert!(app.messages(rx, start, &mut |_| {})?);
        now += start.elapsed();
        assert!(app.escape_only() && app.keyboard_focus.is_some() && app.hook.is_none());
        // SAFETY: 输入窗仍持有焦点，直接投递 Esc 应取消长按并归还先前前台。
        unsafe {
            PostMessageW(
                Some(app.input_window.0),
                WM_KEYDOWN,
                WPARAM(VK_ESCAPE.0.into()),
                LPARAM(1),
            )?;
        }
        let start = Instant::now();
        assert!(app.messages(rx, start, &mut |_| {})?);
        now += start.elapsed();
        assert!(app.captured.is_none() && app.keyboard_focus.is_none() && app.user_expanded());
        assert_eq!(keyboard::foreground_window(), previous);
        assert!(app.hook.is_some() && app.hook.as_ref().unwrap().key_scope().is_none());
        assert!(app.stage.drain_events().next().is_none());

        // 普通按钮按压延后归还焦点期间按 Alt+F4 不能落入 DefWindowProc 关闭常驻输入窗。
        app.stage.handle(
            Input::Command(HostCommand::Upsert(Box::new(activity(
                "收件人: a@b.cn\n\n原改",
                None,
            )))),
            now,
        );
        settle(&mut app.stage, &mut now);
        app.draw(false, now)?;
        click(app, edit_point, rx, &mut now)?;
        let down = mouse(app, WM_LBUTTONDOWN, btn_point);
        // SAFETY: 消息只送达本线程私有的输入窗，位 29 标记 Alt+F4 系统键。
        unsafe {
            PostMessageW(
                Some(app.input_window.0),
                down.message,
                down.wParam,
                down.lParam,
            )?;
            PostMessageW(
                Some(app.input_window.0),
                WM_SYSKEYDOWN,
                WPARAM(VK_F4.0.into()),
                LPARAM(1 << 29),
            )?;
        }
        let start = Instant::now();
        assert!(
            app.messages(rx, start, &mut |_| {})?,
            "Alt+F4 不能关闭常驻输入窗或退出消息泵"
        );
        assert!(app.captured.is_none() && app.keyboard_focus.is_none() && !app.user_expanded());
        assert_eq!(keyboard::foreground_window(), previous);
        assert!(app.stage.drain_events().next().is_none());
        Ok(())
    })
}
