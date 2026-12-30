//! 在独占桌面驱动真实 GPUI 窗口，不读取本机配置、凭据或插件。
mod data;
#[path = "../../../../island-http/test_source.rs"]
mod test_source;

use super::{Backend, Error, Panel, Preferences, Target, navigation::PluginTab, ui::*};
use gpui::{
    Context, Div, Entity, EntityInputHandler, KeyUpEvent, Keystroke, MouseButton, MouseDownEvent,
    MouseUpEvent, PlatformInput, Window, div, point, prelude::*, px,
};
use gpui_component::{Disableable, WindowExt, button::ButtonVariants, input::InputState};
use island_core::prefs::window::{Command, Snapshot};
use island_core::prefs::{
    ActionId, PrefsActionEvent, SettingValue,
    store::{Action, Sort},
    window::ChannelEdit,
};
use std::{
    os::windows::io::BorrowedHandle,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::GENERIC_ALL,
        System::{StationsAndDesktops::*, Threading::GetCurrentThreadId},
        UI::Input::Ime::ImmDisableIME,
    },
    core::{HSTRING, Owned},
};

pub(super) struct Desktop {
    initial: HDESK,
    _desktop: Owned<HDESK>,
}

impl Drop for Desktop {
    fn drop(&mut self) {
        // SAFETY: 窗口与 COM 已释放，恢复原桌面后才能关闭测试桌面。
        unsafe {
            let _ = SetThreadDesktop(self.initial);
        }
    }
}

pub(super) fn private_desktop() -> Result<Desktop, Error> {
    // SAFETY: 只切换测试线程，独占桌面没有系统输入法服务。
    unsafe {
        let tid = GetCurrentThreadId();
        let name = HSTRING::from(format!("Island-UI-{}-{tid}", std::process::id()));
        let initial = GetThreadDesktop(tid)?;
        let desktop = Owned::new(CreateDesktopW(
            &name,
            None,
            None,
            Default::default(),
            GENERIC_ALL.0,
            None,
        )?);
        SetThreadDesktop(*desktop)?;
        let _ = ImmDisableIME(tid);
        Ok(Desktop {
            initial,
            _desktop: desktop,
        })
    }
}

pub(super) type Observer = Box<dyn FnOnce(&mut Panel, &mut Window, &mut Context<Panel>) + Send>;

pub(super) fn drive<T: Send + 'static>(
    prefs: &Preferences,
    action: impl FnOnce(&mut Panel, &mut Window, &mut Context<Panel>) -> T + Send + 'static,
) -> T {
    let (send, recv) = mpsc::channel();
    let mut lifecycle = prefs.state.lock().unwrap();
    lifecycle.observer = Some(Box::new(move |p, w, cx| {
        let _ = send.send(action(p, w, cx));
    }));
    lifecycle.signals.as_ref().unwrap().notify();
    drop(lifecycle);
    recv.recv_timeout(Duration::from_secs(10))
        .expect("GPUI 无响应")
}

fn keypress(prefs: &Preferences, key: &'static str) {
    drive(prefs, move |_, w, cx| {
        w.defer(cx, move |w, cx| {
            // 从键位生成当前布局实际投递的事件，Shift+数字对应的符号随布局变化。
            let mapped = cx
                .keyboard_mapper()
                .map_key_equivalent(Keystroke::parse(key).unwrap(), true);
            let keystroke = mapped.inner().clone();
            w.dispatch_keystroke(keystroke.clone(), cx);
            w.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
        });
    });
    settle(prefs);
}

fn type_input(prefs: &Preferences, text: &'static str) {
    let typed = drive(prefs, move |_, w, cx| {
        let input = w.focused_input(cx)?.as_input()?.clone();
        input.update(cx, |s, cx| s.replace_text_in_range(None, text, w, cx));
        Some(())
    });
    assert!(typed.is_some(), "当前焦点不是输入框");
    settle(prefs);
}

pub(super) fn action(prefs: &Preferences, name: &'static str) {
    receipt(prefs, move |p, cx| {
        p.post(
            Command::Action {
                session: p.snapshot.session.as_ref().unwrap().id,
                event: PrefsActionEvent {
                    id: ActionId::Named(name.into()),
                    payload: None,
                },
            },
            cx,
        )
    });
}

fn receipt(
    prefs: &Preferences,
    serial: impl FnOnce(&mut Panel, &mut Context<Panel>) -> Option<u64> + Send + 'static,
) {
    let receipt = drive(prefs, move |p, _, cx| {
        let serial = serial(p, cx)?;
        // 连续两帧可能都早于后台回执。先等对应快照，再按新布局点击或截图。
        let (tx, rx) = mpsc::channel();
        let mut done = Some(tx);
        cx.observe_self(move |p, _| {
            if p.received >= serial
                && let Some(tx) = done.take()
            {
                let _ = tx.send(());
            }
        })
        .detach();
        Some(rx)
    });
    if let Some(rx) = receipt {
        rx.recv_timeout(Duration::from_secs(5)).expect("动作未回执");
    }
    settle(prefs);
}

fn store_receipt(prefs: &Preferences) {
    receipt(prefs, |p, _| {
        p.store_request.as_ref().map(|(serial, _)| *serial)
    });
}

fn searches(rx: &mpsc::Receiver<Command>) -> Vec<(String, Option<String>)> {
    rx.try_iter()
        .filter_map(|command| match command {
            Command::Store(Action::Discover(q, url, _)) => Some((q, url)),
            _ => None,
        })
        .collect()
}

fn down(x: f32, y: f32) -> PlatformInput {
    PlatformInput::MouseDown(MouseDownEvent {
        position: point(px(x), px(y)),
        button: MouseButton::Left,
        click_count: 1,
        ..Default::default()
    })
}

fn up(x: f32, y: f32) -> PlatformInput {
    PlatformInput::MouseUp(MouseUpEvent {
        position: point(px(x), px(y)),
        button: MouseButton::Left,
        click_count: 1,
        ..Default::default()
    })
}

fn mouse<const N: usize>(prefs: &Preferences, events: [PlatformInput; N]) {
    drive(prefs, move |_, w, cx| {
        w.defer(cx, move |w, cx| {
            for event in events {
                w.dispatch_event(event, cx);
            }
        })
    });
    settle(prefs);
}

fn drag(prefs: &Preferences, x: f32, y: f32, end_x: f32, end_y: f32) {
    mouse(
        prefs,
        [
            down(x, y),
            PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position: point(px(end_x), px(end_y)),
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            up(end_x, end_y),
        ],
    );
}

pub(super) fn click(prefs: &Preferences, x: f32, y: f32) {
    mouse(prefs, [down(x, y), up(x, y)]);
}

pub(super) fn settle(prefs: &Preferences) {
    let (tx, rx) = mpsc::channel();
    drive(prefs, move |_, w, _| {
        w.on_next_frame(move |w, _| w.on_next_frame(move |_, _| tx.send(()).unwrap()));
    });
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
}

fn shot(prefs: &Preferences, name: &str) {
    settle(prefs);
    let image = drive(prefs, |_, w, _| w.render_to_image().unwrap());
    assert!(image.pixels().any(|p| p != image.get_pixel(0, 0)));
    if let Some(dir) = std::env::var_os("ISLAND_PREFS_SHOTS").map(PathBuf::from) {
        std::fs::create_dir_all(&dir).unwrap();
        image.save(dir.join(format!("{name}.png"))).unwrap();
    }
}

fn compact_dark(prefs: &Preferences) {
    drive(prefs, |p, w, cx| {
        w.resize(layout::MIN);
        p.colors = Colors::new(true, None);
        p.colors.apply(cx);
        cx.notify();
    });
}

fn idle(prefs: &Preferences) {
    use gpui::profiler::journal::ForegroundJournalEntry;
    // 等输入和弹簧收敛，采样期间不驱动窗口；VSync 请求与实际绘制单独计数。
    thread::sleep(Duration::from_millis(800));
    let draws = |_: &mut Panel, w: &mut Window, _: &mut Context<Panel>| {
        w.frame_duration_snapshot().draw_duration_histogram.len()
    };
    let mut journal = drive(prefs, |_, _, cx| cx.foreground_journal().collector());
    let start = drive(prefs, draws);
    let cpu = island_win::process_cpu().unwrap();
    thread::sleep(Duration::from_secs(1));
    let used = island_win::process_cpu().unwrap() - cpu;
    let delta = drive(prefs, draws) - start;
    let events = journal.collect_unseen();
    let signals = events
        .entries
        .iter()
        .filter(|e| matches!(e, ForegroundJournalEntry::PlatformSignal(_)))
        .count();
    println!("静止 1 s：平台请求 {signals}，新增绘制 {delta}，进程 CPU {used:?}");
    assert_eq!(events.lost, 0);
    assert_eq!(delta, 0);
}

struct Fixture(Snapshot, mpsc::Sender<Command>, Arc<Mutex<()>>);

impl Backend for Fixture {
    fn snapshot(&mut self) -> Snapshot {
        self.0.clone()
    }
    fn command(&mut self, command: Command) -> Result<(), String> {
        data::apply(&mut self.0, &command);
        self.1.send(command).unwrap();
        // 测试可暂缓服务回执，稳定复现队列满和打开浮层途中收到失败。
        drop(self.2.lock().unwrap());
        Ok(())
    }
    fn handles(&self) -> Vec<BorrowedHandle<'_>> {
        vec![]
    }
}

pub(super) fn window(target: Target) -> (Preferences, mpsc::Receiver<Command>) {
    gated_window(target, Arc::default())
}

fn gated_window(target: Target, gate: Arc<Mutex<()>>) -> (Preferences, mpsc::Receiver<Command>) {
    let (tx, rx) = mpsc::channel();
    let welcome = target == Target::Welcome;
    let prefs = Preferences::new(move || {
        let snapshot = if welcome {
            let mut s = Snapshot::default();
            Arc::make_mut(&mut s.store).sources = data::catalog().store.sources.clone();
            s
        } else {
            data::catalog()
        };
        Box::new(Fixture(snapshot, tx.clone(), gate.clone()))
    });
    prefs.open(target).unwrap();
    drive(&prefs, |p, w, cx| {
        w.resize(gpui::size(px(1100.), px(740.)));
        p.colors = Colors::new(false, None);
        p.colors.apply(cx);
        cx.notify();
    });
    settle(&prefs);
    (prefs, rx)
}

#[test]
#[ignore = "真实 GPUI 窗口关闭、资源释放与重开"]
fn reopen() {
    let (prefs, rx) = window(Target::Home);
    for i in 0..6 {
        if i != 0 {
            prefs.open(Target::Home).unwrap();
            settle(&prefs);
        }
        let worker = prefs.state.lock().unwrap().worker.take().unwrap();
        drive(&prefs, |p, w, cx| {
            assert!(p.should_close(w, cx));
            w.remove_window();
        });
        worker.join().unwrap();
        assert!(prefs.state.lock().unwrap().signals.is_none());
    }
    assert!(rx.try_recv().is_err());
}

#[test]
#[ignore = "私有桌面核对渠道分组与可见预览"]
fn channel_sections() {
    use island_core::activity::{ChannelPolicy, InterruptionLevel};
    let (tx, rx) = mpsc::channel();
    let prefs = Preferences::new(move || {
        let mut snapshot = data::catalog();
        let plugin = Arc::make_mut(&mut snapshot.plugins)
            .iter_mut()
            .find(|p| &*p.id == "timer")
            .unwrap();
        plugin.policy.channels.insert(
            "启动提醒".into(),
            ChannelPolicy::Alert {
                level: InterruptionLevel::Peek,
                enabled: true,
            },
        );
        Box::new(Fixture(snapshot, tx.clone(), Arc::default()))
    });
    prefs.open(Target::Home).unwrap();
    drive(&prefs, |p, w, cx| {
        w.resize(gpui::size(px(1100.), px(1800.)));
        p.colors = Colors::new(false, None);
        p.colors.apply(cx);
        p.channel_plugin = Some("timer".into());
        p.page = super::panel::Page::Channels;
        cx.notify();
    });
    shot(&prefs, "channel-sections");
    drive(&prefs, |p, _, cx| {
        p.scroll.set_offset(point(px(0.), px(-10000.)));
        cx.notify();
    });
    shot(&prefs, "channel-sections-bottom");
    let mut seen = Vec::new();
    for command in rx.try_iter() {
        if let Command::VisibleChannels(ids) = command {
            seen.extend(ids);
        }
    }
    for name in ["live", "启动提醒", "end"] {
        assert!(seen.iter().any(|id| &*id.channel == name), "{name}");
    }
}

#[test]
#[ignore = "私有桌面实测页面、键盘与后台操作"]
fn pages() {
    let (prefs, rx) = window(Target::Home);
    click(&prefs, 80., 136.);
    shot(&prefs, "overview");
    drive(&prefs, |_, w, _| w.resize(gpui::size(px(680.), px(480.))));
    shot(&prefs, "overview-compact");
    drive(&prefs, |p, w, cx| {
        p.scroll.set_offset(Default::default());
        w.resize(gpui::size(px(1100.), px(740.)));
        cx.notify();
    });
    settle(&prefs);
    click(&prefs, 973., 182.);
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(2)),
        Ok(Command::Priorities(_))
    ));
    click(&prefs, 86., 180.);
    thread::sleep(Duration::from_millis(450));
    shot(&prefs, "channels");
    assert!(
        matches!(rx.recv_timeout(Duration::from_secs(2)), Ok(Command::VisibleChannels(ids)) if !ids.is_empty() && ids.len() < 10)
    );
    click(&prefs, 880., 242.);
    assert!(
        rx.try_iter()
            .any(|c| matches!(c, Command::SoundVolume(1..=49)))
    );
    click(&prefs, 962., 301.);
    assert!(rx.try_iter().any(|c| matches!(c, Command::ListenLocal(_))));
    click(&prefs, 1037., 301.);
    keypress(&prefs, "tab");
    keypress(&prefs, "enter");
    assert!(rx.try_iter().any(|c| matches!(c, Command::RemoveSound(_))));
    drive(&prefs, |p, _, cx| {
        p.scroll.set_offset(point(px(0.), px(-10000.)));
        cx.notify();
    });
    settle(&prefs);
    assert!(rx.try_iter().any(
        |c| matches!(c, Command::VisibleChannels(ids) if ids.iter().any(|id| &*id.plugin=="timer"))
    ));
    let channel = island_core::activity::ChannelId::new("calendar", "end");
    prefs.open(Target::Channel(channel.clone())).unwrap();
    settle(&prefs);
    assert_eq!(
        drive(&prefs, |p, _, _| p.channel_target.clone()),
        Some(channel.clone())
    );
    idle(&prefs);
    shot(&prefs, "channel-target");
    click(&prefs, 604., 433.);
    keypress(&prefs, "up");
    keypress(&prefs, "enter");
    let mut changed = false;
    for command in rx.try_iter() {
        assert!(!matches!(command, Command::TestAlert(_)));
        changed |= matches!(command, Command::Channel(id, ChannelEdit::Level(_)) if id == channel);
    }
    assert!(changed);
    click(&prefs, 605., 473.);
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(2)),
        Ok(Command::Listen(Some(id))) if id == channel
    ));
    click(&prefs, 589., 513.);
    assert!(
        matches!(rx.recv_timeout(Duration::from_secs(2)), Ok(Command::TestAlert(id)) if id == channel)
    );
    keypress(&prefs, "escape");
    assert!(drive(&prefs, |p, _, _| p.channel_target.is_none()));
    prefs.shutdown().unwrap();
    assert!(!rx.try_iter().any(|c| matches!(c, Command::TestAlert(_))));
}

#[test]
#[ignore = "私有桌面检查插件设置页的 Markdown 字体和文本选区"]
fn markdown() {
    let (prefs, _rx) = window(Target::Settings("clock".into()));
    let select = |x, y, end_x, end_y| {
        drag(&prefs, x, y, end_x, end_y);
        drive(&prefs, |_, w, cx| {
            gpui_base::TextSelection::selected_text(w, cx)
        })
    };
    assert_eq!(select(990., 500., 1015., 500.), "专注");
    shot(&prefs, "text-selection");
    click(&prefs, 600., 500.);
    action(&prefs, "markdown");
    shot(&prefs, "markdown");
    assert!(select(244., 310., 540., 310.).contains("25 分钟"));
    shot(&prefs, "markdown-selection");
    // 软换行只影响布局，复制路径时不能插入换行或省略号。
    assert_eq!(
        select(737., 523., 935., 541.),
        r"C:\Users\Island\Music\Focus\Sounds\专注计划\轻柔钢琴\结束提示音.wav"
    );
    click(&prefs, 600., 500.);
    compact_dark(&prefs);
    shot(&prefs, "markdown-compact");
    action(&prefs, "code");
    shot(&prefs, "monospace");
    // 卡片关闭选择，表格显式开启，后面的 Markdown 仍继承卡片设置。
    assert!(select(93., 165., 227., 165.).is_empty());
    assert_eq!(select(93., 237., 240., 237.), "focus_minutes");
    assert!(select(93., 311., 260., 311.).is_empty());
    idle(&prefs);
    prefs.shutdown().unwrap();
}

#[test]
#[ignore = "私有桌面检查筛选栏直接输入、回车与同排按钮"]
fn filter_bar_text() {
    let (prefs, rx) = window(Target::Settings("clock".into()));
    action(&prefs, "filter");
    shot(&prefs, "filter-bar");
    click(&prefs, 420., 210.);
    type_input(&prefs, "中文");
    keypress(&prefs, "enter");
    // 插件仍在处理首次提交，重建后应能在原焦点继续输入。
    action(&prefs, "redraw");
    type_input(&prefs, "名");
    click(&prefs, 1010., 210.);
    action(&prefs, "done");
    let mut events = rx.try_iter().filter_map(|cmd| match cmd {
        Command::Action { event, .. } => Some(event),
        _ => None,
    });
    let mut expect = |id: &str, text: Option<&str>| {
        let event = events.next().unwrap();
        assert_eq!(event.id, ActionId::Named(id.into()));
        assert_eq!(event.payload, text.map(|s| SettingValue::String(s.into())));
    };
    expect("filter", None);
    expect("name", Some("中文"));
    expect("redraw", None);
    expect("name", Some("中文名"));
    expect("search", None);
    expect("done", None);
    assert!(events.next().is_none());
    prefs.shutdown().unwrap();
}

#[test]
#[ignore = "私有桌面检查卸载时的插件数据选项"]
fn uninstall_storage() {
    for clear in [false, true] {
        let (prefs, rx) = window(Target::Home);
        click(&prefs, 80., 136.);
        click(&prefs, 425., 182.);
        assert!(drive(&prefs, |p, _, _| p
            .detail
            .as_ref()
            .is_some_and(|d| &*d.id == "timer")));
        let open = || {
            click(&prefs, 1040., 55.);
            assert!(drive(&prefs, |_, w, cx| w.has_active_dialog(cx)));
        };
        open();
        shot(&prefs, "uninstall");
        click(&prefs, 358., 368.);
        if clear {
            shot(&prefs, "uninstall-clear");
        } else {
            // 取消后再打开，清除选项必须恢复为未勾选。
            keypress(&prefs, "escape");
            assert!(
                !rx.try_iter()
                    .any(|c| matches!(c, Command::Store(Action::Uninstall { .. })))
            );
            open();
        }
        click(&prefs, 448., 436.);
        store_receipt(&prefs);
        assert!(rx.try_iter().any(|c| matches!(c,
            Command::Store(Action::Uninstall { id, clear_storage }) if id == "timer" && clear_storage == clear
        )));
        assert!(drive(&prefs, move |p, _, _| p.page
            == super::panel::Page::Overview
            && p.detail.is_none()
            && p.error
                .as_deref()
                .is_some_and(|e| e.contains("未能清除插件数据"))
                == clear));
        if clear {
            shot(&prefs, "uninstall-error");
        }
        prefs.shutdown().unwrap();
    }
}

#[test]
#[ignore = "私有桌面检查系统通知接收范围"]
fn notification_settings() {
    let (prefs, rx) = window(Target::Settings("timer".into()));
    shot(&prefs, "notification-settings");
    click(&prefs, 1030., 183.);
    assert!(rx.try_iter().any(|cmd| matches!(
        cmd, Command::NotificationSource(1, source, true) if source == "*"
    )));
    prefs.shutdown().unwrap();
}

#[test]
#[ignore = "私有桌面检查慢图不阻塞其他图标、详情和搜索"]
fn store_images() -> anyhow::Result<()> {
    use island_core::prefs::store::StoreImage;
    use std::io::{Cursor, ErrorKind, Read, Write};

    let (base, next) = test_source::gated_source(2)?;
    let color = image::Rgba([255u8, 0, 255, 255]);
    let mut png = Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(2, 2, color).write_to(&mut png, image::ImageFormat::Png)?;
    let png = png.into_inner();
    let (prefs, rx) = window(Target::Home);
    click(&prefs, 86., 290.);
    store_receipt(&prefs);
    searches(&rx);
    let image = StoreImage {
        size: png.len() as u64,
        sha256: island_http::sha256(&png),
        ..Default::default()
    };
    drive(&prefs, move |p, _, cx| {
        let items = &mut Arc::make_mut(&mut Arc::make_mut(&mut p.snapshot).store).items;
        let remote = |path| {
            Arc::new(StoreImage {
                url: Some(format!("{base}/{path}")),
                ..image.clone()
            })
        };
        items[0].screenshots[0].image = remote("slow");
        items[0].author = None;
        items[0].version = "2026.12.1049-beta.1".into();
        items[1].image = Some(remote("fast"));
        items[2].image = items[1].image.clone();
        items[2].screenshots.push(Default::default());
        items[2].author = Some("NodeLane 与社区音乐播放器插件开发组".into());
        items[2].description = Some(
            "查看曲目信息，暂停或切换歌曲。展开后可以查看完整歌词、专辑封面和正在播放的队列。"
                .into(),
        );
        cx.notify();
    });
    let mut requests = [next()?, next()?];
    requests.sort_by(|a, b| a.0.cmp(&b.0));
    let [(fast, mut stream), (slow, mut hold)] = requests;
    assert_eq!((fast.as_str(), slow.as_str()), ("/fast", "/slow"));
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
        png.len()
    )?;
    stream.write_all(&png)?;
    idle(&prefs);
    // 只给一个快请求回包，同一行的两张卡片都应显示这张图。
    assert!(drive(&prefs, move |_, w, _| {
        w.render_to_image().unwrap().rows().any(|mut row| {
            row.any(|p| *p == color) && row.any(|p| *p != color) && row.any(|p| *p == color)
        })
    }));
    shot(&prefs, "store-fast-icon");
    // 首图仍未回包时，点击占位即可打开详情。详情快照换掉旧图，随后也能搜索。
    click(&prefs, 320., 320.);
    store_receipt(&prefs);
    assert!(drive(&prefs, |p, _, _| p.snapshot.store.detail.is_some()));
    // 无需等到网络超时或窗口退出，离屏时必须断开未回包的请求。
    hold.set_read_timeout(Some(Duration::from_secs(2)))?;
    assert!(matches!(
        hold.read(&mut [0]).map_err(|e| e.kind()),
        Ok(0) | Err(ErrorKind::ConnectionReset)
    ));
    keypress(&prefs, "escape");
    click(&prefs, 946., 99.);
    type_input(&prefs, "专注时钟");
    keypress(&prefs, "enter");
    store_receipt(&prefs);
    assert_eq!(searches(&rx), [("专注时钟".into(), None)]);
    prefs.shutdown()?;
    Ok(())
}

#[test]
#[ignore = "私有桌面检查插件列表、详情和侧栏"]
fn plugins() {
    let gate = Arc::<Mutex<()>>::default();
    let (prefs, rx) = gated_window(Target::Home, gate.clone());
    let hold = gate.lock().unwrap();
    // 更新检查只锁定变更，打开商店仍须立即发出搜索。
    drive(&prefs, |p, _, _| {
        Arc::make_mut(&mut Arc::make_mut(&mut p.snapshot).store).checking = true;
        assert!(p.store_busy() && !p.search_busy());
    });
    click(&prefs, 86., 290.);
    // 在途时再次点击商店入口，不能排队重发同一查询。
    click(&prefs, 155., 290.);
    assert!(matches!(rx.recv_timeout(Duration::from_secs(2)),
        Ok(Command::Store(Action::Discover(q, None, Sort::Recent))) if q.is_empty()));
    drop(hold);
    store_receipt(&prefs);
    shot(&prefs, "plugins-default");
    assert!(searches(&rx).is_empty());
    click(&prefs, 85., 334.);
    shot(&prefs, "installed");
    rx.try_iter().for_each(drop);
    click(&prefs, 650., 193.);
    thread::sleep(Duration::from_millis(350));
    shot(&prefs, "plugin-settings");
    assert!(
        matches!(rx.recv_timeout(Duration::from_secs(2)), Ok(Command::Select(Some(id))) if &*id == "clock")
    );
    click(&prefs, 952., 610.);
    keypress(&prefs, "up");
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(2)),
        Ok(Command::Setting {
            value: Some(SettingValue::Integer(30)),
            ..
        })
    ));
    click(&prefs, 243., 55.);
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(2)),
        Ok(Command::Select(None))
    ));
    assert!(
        drive(&prefs, |p, w, cx| w
            .focused(cx)
            .is_some_and(|f| f.is_rendered(w) && f != p.focus)),
        "返回后应聚焦原插件卡片"
    );
    prefs.open(Target::Diagnostic("timer".into())).unwrap();
    settle(&prefs);
    thread::sleep(Duration::from_millis(350));
    shot(&prefs, "diagnostics");
    assert!(drive(&prefs, |p, _, _| p
        .detail
        .as_ref()
        .is_some_and(|d| d.tab == PluginTab::Diagnostics)));
    rx.try_iter().for_each(drop);
    for _ in 0..2 {
        prefs.open(Target::Settings("timer".into())).unwrap();
        settle(&prefs);
        assert!(drive(&prefs, |p, _, _| p
            .detail
            .as_ref()
            .is_some_and(|d| d.tab.is_settings() && &*d.id == "timer")));
    }
    prefs.open(Target::Diagnostic("timer".into())).unwrap();
    settle(&prefs);
    let commands: Vec<_> = rx
        .try_iter()
        .filter(|c| matches!(c, Command::Select(_) | Command::Inspect(_)))
        .collect();
    assert!(
        matches!(&commands[..], [Command::Select(Some(a)), Command::Inspect(b)] if &**a == "timer" && a == b)
    );
    keypress(&prefs, "escape");
    click(&prefs, 85., 290.);
    // 快照只含资源描述，等 GPUI 提交截图帧后再留存宽窄窗对照。
    let gallery = |name, count| {
        let start = std::time::Instant::now();
        while !drive(&prefs, move |p, _, _| {
            p.store_images.screenshots_loaded(count)
        }) {
            assert!(start.elapsed() < Duration::from_secs(5), "截图未显示");
            settle(&prefs);
        }
        shot(&prefs, name);
    };
    gallery("discover", 2);
    click(&prefs, 904., 47.);
    store_receipt(&prefs);
    assert!(!drive(&prefs, |p, _, _| p.snapshot.store.show_screenshots));
    gallery("discover-no-screenshots", 0);
    assert!(searches(&rx).is_empty());
    // 关闭卡片首图仍可在详情中查看和翻页。
    click(&prefs, 320., 232.);
    gallery("store-detail", 1);
    click(&prefs, 1062., 537.);
    assert_eq!(drive(&prefs, |p, _, _| p.market.shot), 1);
    keypress(&prefs, "left");
    assert_eq!(drive(&prefs, |p, _, _| p.market.shot), 0);
    // 切到历史才请求；切回本次更新时方向键不应同时切换截图。
    assert!(drive(&prefs, |p, _, _| !p.market.history
        && p.snapshot.store.detail.as_ref().unwrap().history.is_empty()));
    click(&prefs, 1010., 595.);
    store_receipt(&prefs);
    assert!(drive(&prefs, |p, _, _| p.market.history
        && p.snapshot.store.detail.as_ref().unwrap().history.len() == 1));
    keypress(&prefs, "left");
    assert!(drive(&prefs, |p, _, _| !p.market.history && p.market.shot == 0));
    drive(&prefs, |p, w, cx| {
        w.resize(gpui::size(px(680.), px(480.)));
        p.colors = Colors::new(true, None);
        p.colors.apply(cx);
        cx.notify();
    });
    gallery("store-compact", 1);
    keypress(&prefs, "escape");
    assert!(!drive(&prefs, |p, _, _| p.market.open()));
    assert!(drive(&prefs, |p, w, cx| w
        .focused(cx)
        .is_some_and(|f| f.is_rendered(w) && f != p.focus)));
    click(&prefs, 494., 37.);
    store_receipt(&prefs);
    gallery("discover-compact", 2);
    drive(&prefs, |p, w, cx| {
        w.resize(gpui::size(px(1100.), px(740.)));
        p.colors = Colors::new(false, None);
        p.colors.apply(cx);
        cx.notify();
    });
    settle(&prefs);
    click(&prefs, 966., 47.);
    shot(&prefs, "sources");
    assert!(drive(&prefs, |p, _, _| p.market.open()));
    click(&prefs, 1035., 188.);
    assert!(drive(&prefs, |_, w, cx| w.has_active_dialog(cx)));
    keypress(&prefs, "escape");
    assert!(drive(&prefs, |p, w, cx| !w.has_active_dialog(cx)
        && p.market.open()));
    click(&prefs, 961., 706.);
    shot(&prefs, "source-form");
    type_input(&prefs, "主站");
    prefs.open(Target::About).unwrap();
    settle(&prefs);
    assert!(drive(&prefs, |p, _, _| p.market.sources.editing()));
    keypress(&prefs, "enter");
    type_input(&prefs, "https://offline.example.org");
    keypress(&prefs, "enter");
    shot(&prefs, "source-offline");
    assert!(drive(&prefs, |p, _, _| p.snapshot.store.error.is_some()));
    assert!(!rx.try_iter().any(|c| matches!(
        c,
        Command::TestAlert(_) | Command::Store(Action::Install(_) | Action::RemoveSource(_))
    )));
    click(&prefs, 711., 306.);
    keypress(&prefs, "ctrl-a");
    type_input(&prefs, "https://mirror.example.org");
    keypress(&prefs, "enter");
    store_receipt(&prefs);
    let mirror = drive(&prefs, |p, _, _| p.snapshot.store.sources[1].clone());
    assert_eq!(mirror.url, "https://mirror.example.org");
    shot(&prefs, "source-saved");
    keypress(&prefs, "escape");
    assert!(!drive(&prefs, |p, _, _| p.market.open()));
    // 新增来源补查默认列表；单源提交的词不能在全源检查后重放。
    assert_eq!(searches(&rx), [(String::new(), None)]);
    let filter = Some(mirror.url.clone());
    receipt(&prefs, move |p, cx| {
        p.post(Command::Store(Action::Filter(filter)), cx)
    });
    store_receipt(&prefs);
    assert_eq!(searches(&rx), [(String::new(), Some(mirror.url.clone()))]);
    click(&prefs, 946., 99.);
    // 私有桌面不启动系统输入法，直接走 GPUI 的预编辑与确定接口。
    drive(&prefs, |_, w, cx| {
        let input = w.focused_input(cx).unwrap().as_input().unwrap().clone();
        input.update(cx, |s, cx| {
            s.replace_and_mark_text_in_range(None, "zhuan", None, w, cx);
            cx.emit(gpui_component::input::InputEvent::PressEnter {
                shift: false,
                secondary: false,
            });
        });
    });
    settle(&prefs);
    assert!(searches(&rx).is_empty());
    type_input(&prefs, "专注时钟");
    keypress(&prefs, "enter");
    store_receipt(&prefs);
    assert_eq!(searches(&rx), [("专注时钟".into(), Some(mirror.url))]);
    click(&prefs, 85., 334.);
    receipt(&prefs, |p, cx| {
        p.post(Command::Store(Action::RefreshAll), cx)
    });
    click(&prefs, 85., 290.);
    store_receipt(&prefs);
    assert_eq!(searches(&rx), [(String::new(), None)]);
    click(&prefs, 85., 334.);
    click(&prefs, 396., 102.);
    shot(&prefs, "updates");
    let hold = gate.lock().unwrap();
    click(&prefs, 739., 300.);
    click(&prefs, 850., 47.);
    let opened = drive(&prefs, |p, _, _| p.store_busy() && p.market.open());
    drop(hold);
    assert!(opened);
    shot(&prefs, "source-install-failed");
    assert!(drive(&prefs, |p, _, cx| p.install_error_bar(cx).is_some()));
    keypress(&prefs, "escape");
    shot(&prefs, "update-failed");
    assert!(drive(&prefs, |p, _, _| p
        .install_errors
        .front()
        .is_some_and(|(t, _)| t == "clock:1.2.0")
        && p.snapshot.store.updates[1].installed.as_deref()
            == Some("0.1.0")));
    // 另一票据成功后再重试原票据，不能遗漏原错误或误删其他服务的错误。
    click(&prefs, 452., 372.);
    assert!(
        rx.try_iter().any(
            |c| matches!(c, Command::Store(Action::Install(ticket)) if ticket == "timer:1.2.0")
        )
    );
    shot(&prefs, "updated");
    assert!(drive(&prefs, |p, _, _| p.snapshot.store.updates.len() == 1
        && p.snapshot.store.items.iter().all(|i| i.id != "timer")
        && p.install_errors.is_empty()
        && p.snapshot.store.updates[0].error.is_some()));
    click(&prefs, 452., 300.);
    store_receipt(&prefs);
    assert!(drive(&prefs, |p, _, _| p.install_errors.is_empty()
        && p.snapshot.store.updates.is_empty()
        && p.snapshot.store.update_count == 0));
    shot(&prefs, "updates-empty");
    prefs.shutdown().unwrap();
}

#[test]
#[ignore = "私有桌面检查插件二级菜单、在途编辑与单个插件的自动更新"]
fn plugin_submenu() {
    let (tx, rx) = mpsc::channel();
    let prefs = Preferences::new(move || {
        let mut snapshot = data::catalog();
        // 确认后立即返回，跳过对话框退场动画。
        snapshot.environment.reduced_motion = island_core::ReducedMotionPolicy::Reduced;
        let mut plugins = snapshot.plugins.to_vec();
        for i in 0..10 {
            let mut plugin = plugins[0].clone();
            plugin.id = format!("extra-{i}").into();
            plugin.name = format!("长名称插件 {i} 的测试实例");
            plugin.health = island_core::prefs::PluginHealth::Disabled;
            plugin.policy.enabled = false;
            plugins.push(plugin);
        }
        snapshot.plugins = plugins.into();
        Arc::make_mut(&mut snapshot.store)
            .managed
            .insert("extra-9".into());
        Box::new(Fixture(snapshot, tx.clone(), Arc::default()))
    });
    prefs.open(Target::Diagnostic("clock".into())).unwrap();
    drive(&prefs, |_, w, _| {
        w.resize(gpui::size(layout::COMPACT_AT, layout::MIN.height))
    });
    shot(&prefs, "navigation-short");
    assert!(drive(&prefs, |p, _, _| p.plugin_scroll.bounds().size.height) >= control::HEIGHT);
    drive(&prefs, |_, w, _| w.resize(layout::DEFAULT));
    settle(&prefs);
    // 直达诊断后打开快捷键，两个分段都只需宿主快照。
    click(&prefs, 405., 110.);
    let tab = || drive(&prefs, |p, _, _| p.detail.as_ref().unwrap().tab.clone());
    assert_eq!(tab(), PluginTab::Shortcuts);
    assert!(drive(&prefs, |p, _, _| p.snapshot.session.is_none()));
    assert!(!rx.try_iter().any(|cmd| matches!(cmd, Command::Select(_))));
    click(&prefs, 285., 110.);
    let settings = |id: &'static str| {
        drive(&prefs, move |p, _, _| {
            p.detail
                .as_ref()
                .is_some_and(|d| d.tab.is_settings() && &*d.id == id)
        })
    };
    assert!(settings("clock"));
    // 启动检查和本插件的后台下载均不锁定自动更新偏好。
    drive(&prefs, |p, _, cx| {
        let store = Arc::make_mut(&mut Arc::make_mut(&mut p.snapshot).store);
        store.checking = true;
        store
            .installing
            .insert("clock".into(), "clock:1.2.0".into());
        cx.notify();
    });
    settle(&prefs);
    click(&prefs, 892., 55.);
    store_receipt(&prefs);
    assert!(drive(&prefs, |p, _, _| p.snapshot.store.auto_update
        && p.snapshot.store.auto_update_excluded.contains("clock")));
    // 重复点击侧栏留在当前分段，从岛上直达则回到首段，两者都不重新挂载。
    action(&prefs, "choices");
    click(&prefs, 405., 110.);
    click(&prefs, 100., 412.);
    assert_eq!(tab(), PluginTab::Settings(Some("休息".into())));
    prefs.open(Target::Settings("clock".into())).unwrap();
    settle(&prefs);
    assert_eq!(tab(), PluginTab::Settings(Some("工作".into())));
    assert_eq!(
        rx.try_iter()
            .filter(|c| matches!(c, Command::Select(_)))
            .count(),
        1
    );
    // 快捷键获得焦点后，插件在它前面增添业务页。方向键应从快捷键继续移动。
    drive(&prefs, |_, w, _| w.resize(layout::MIN));
    settle(&prefs);
    click(&prefs, 255., 106.);
    keypress(&prefs, "right");
    assert_eq!(tab(), PluginTab::Shortcuts);
    action(&prefs, "stats");
    shot(&prefs, "plugin-tabs-compact");
    keypress(&prefs, "right");
    assert_eq!(tab(), PluginTab::Diagnostics);
    drive(&prefs, |_, w, _| w.resize(layout::DEFAULT));
    prefs.open(Target::Settings("clock".into())).unwrap();
    settle(&prefs);
    receipt(&prefs, |p, cx| {
        p.post(Command::Store(Action::AutoUpdate(false)), cx)
    });
    click(&prefs, 892., 55.);
    store_receipt(&prefs);
    assert!(drive(&prefs, |p, _, _| !p.snapshot.store.auto_update
        && p.snapshot.store.auto_update_excluded.is_empty()));
    // 等回执时菜单暂时禁用，返回后焦点仍应恢复。
    action(&prefs, "pending");
    keypress(&prefs, "escape");
    action(&prefs, "done");
    assert!(drive(&prefs, |p, _, _| p.detail.is_none()));
    keypress(&prefs, "enter");
    assert!(settings("clock"));
    let switch = || {
        action(&prefs, "pending");
        click(&prefs, 100., 376.);
        assert!(drive(&prefs, |p, _, _| p.leaving.is_some()
            && p.snapshot.detail.as_deref() == Some("clock")));
    };
    switch();
    click(&prefs, 896., 55.);
    action(&prefs, "done");
    assert!(settings("clock"));
    switch();
    click(&prefs, 1004., 55.);
    // 取消后立即改选，回执只应打开最后一项。
    drive(&prefs, |p, w, cx| {
        assert!(w.has_active_dialog(cx));
        w.close_dialog(cx);
        p.go_settings("timer".into(), None, w, cx);
    });
    action(&prefs, "done");
    assert!(settings("timer"));
    click(&prefs, 100., 412.);
    switch();
    click(&prefs, 1004., 55.);
    assert!(drive(&prefs, |_, w, cx| w.has_active_dialog(cx)));
    // 确认期间的外部直达不能替换用户选择的「日程」和它的菜单焦点。
    prefs.open(Target::Settings("timer".into())).unwrap();
    settle(&prefs);
    keypress(&prefs, "tab");
    keypress(&prefs, "enter");
    assert!(settings("calendar"));
    keypress(&prefs, "escape");
    keypress(&prefs, "enter");
    assert!(settings("calendar"));
    // 最小窗口下，停用插件的诊断直达和长列表末尾的键盘切换仍可用。
    drive(&prefs, |_, w, _| w.resize(layout::MIN));
    prefs.open(Target::Diagnostic("extra-9".into())).unwrap();
    shot(&prefs, "plugin-submenu-scrolled");
    assert_eq!(tab(), PluginTab::Diagnostics);
    assert!(drive(&prefs, |p, _, _| p.plugin_scroll.offset().y < px(0.)));
    click(&prefs, 28., 368.);
    assert!(settings("extra-9"));
    keypress(&prefs, "escape");
    keypress(&prefs, "shift-tab");
    keypress(&prefs, "enter");
    assert!(settings("extra-8"));
    click(&prefs, 28., 456.);
    assert!(drive(&prefs, |p, _, _| p.page == super::panel::Page::About));
    prefs.shutdown().unwrap();
}

// 默认窗宽、显示首图时，首行卡片的「打开」和首装复选框共用同一底栏。
const STORE_ACTION_Y: f32 = 467.;

#[test]
#[ignore = "私有桌面检查发现卡片与商店详情直达插件设置"]
fn discover_open() {
    use island_core::prefs::{SettingSpec, SettingType, SettingsSchema};

    let (tx, rx) = mpsc::channel();
    let prefs = Preferences::new(move || {
        let mut snapshot = data::catalog();
        // 首屏不足一行，「正在播放」在自动加载的下一页。
        let store = Arc::make_mut(&mut snapshot.store);
        store.total_hits = Some(store.items.len());
        store.items.truncate(2);
        store.more = true;
        let music = Arc::make_mut(&mut snapshot.plugins)
            .iter_mut()
            .find(|p| &*p.id == "music")
            .unwrap();
        music.schema = SettingsSchema::new(vec![(
            "show_album_art".into(),
            SettingSpec {
                label: "显示专辑封面".into(),
                default: SettingValue::Bool(true),
                kind: SettingType::Toggle,
                description: None,
                group: None,
            },
        )])
        .unwrap();
        music.settings = music.schema.defaults();
        Box::new(Fixture(snapshot, tx.clone(), Arc::default()))
    });
    prefs.open(Target::Home).unwrap();
    drive(&prefs, |p, w, cx| {
        w.resize(layout::DEFAULT);
        p.colors = Colors::new(false, None);
        p.colors.apply(cx);
        cx.notify();
    });
    settle(&prefs);
    click(&prefs, 86., 290.);
    store_receipt(&prefs);
    shot(&prefs, "discover-after");
    assert!(
        rx.try_iter()
            .any(|c| matches!(c, Command::Store(Action::More)))
    );
    let on_card = |p: &mut Panel, w: &mut Window, _: &mut Context<Panel>| {
        p.detail.is_none()
            && !p.market.open()
            && p.plugin_focus
                .as_ref()
                .is_some_and(|(_, f)| f.is_focused(w) && f.is_rendered(w))
    };
    for drawer in [false, true] {
        if drawer {
            click(&prefs, 885., 232.);
            shot(&prefs, "discover-detail");
            assert!(drive(&prefs, |p, _, _| p.market.open()));
        }
        rx.try_iter().for_each(drop);
        if drawer {
            click(&prefs, 1045., 704.);
        } else {
            click(&prefs, 1025., STORE_ACTION_Y);
        }
        assert!(drive(&prefs, |p, _, _| !p.market.open()
            && p.detail
                .as_ref()
                .is_some_and(|d| d.tab.is_settings() && &*d.id == "music")));
        let commands: Vec<_> = rx.try_iter().collect();
        assert!(
            matches!(commands.as_slice(), [Command::Select(Some(id))] if !drawer && &**id == "music")
                || matches!(commands.as_slice(), [Command::Store(Action::CloseDetail), Command::Select(Some(id))] if drawer && &**id == "music")
        );
        if drawer {
            shot(&prefs, "discover-settings");
            click(&prefs, 1032., 180.);
            assert!(matches!(
                rx.recv_timeout(Duration::from_secs(2)),
                Ok(Command::Setting { plugin, key, value: Some(SettingValue::Bool(false)) })
                    if &*plugin == "music" && key == "show_album_art"
            ));
        }
        keypress(&prefs, "escape");
        assert!(drive(&prefs, on_card));
    }
    drive(&prefs, |p, w, cx| {
        w.resize(layout::MIN);
        p.scroll.set_offset(point(px(0.), px(-10000.)));
        cx.notify();
    });
    shot(&prefs, "discover-open-compact");
    let offset = drive(&prefs, |p, _, _| p.scroll.offset());
    click(&prefs, 314., 430.);
    assert!(drive(&prefs, |p, _, _| p
        .detail
        .as_ref()
        .is_some_and(|d| &*d.id == "calendar")));
    keypress(&prefs, "escape");
    assert_eq!(drive(&prefs, |p, _, _| p.scroll.offset()), offset);
    // 从列表底部上滚 1 DIP 就能操作顶栏，改变排序后才回到第一页。
    mouse(
        &prefs,
        [PlatformInput::Scroll(gpui::ScrollEvent {
            position: point(px(500.), px(340.)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(1.))),
            ..Default::default()
        })],
    );
    assert_eq!(
        drive(&prefs, |p, _, _| p.scroll.offset().y),
        offset.y + px(1.)
    );
    click(&prefs, 315., 80.);
    keypress(&prefs, "down");
    keypress(&prefs, "enter");
    store_receipt(&prefs);
    assert_eq!(drive(&prefs, |p, _, _| p.scroll.offset().y), px(0.));
    drive(&prefs, |_, w, _| w.resize(layout::DEFAULT));
    settle(&prefs);
    click(&prefs, 308., 102.);
    keypress(&prefs, "down");
    keypress(&prefs, "enter");
    store_receipt(&prefs);
    click(&prefs, 942., 102.);
    type_input(&prefs, "正在播放");
    keypress(&prefs, "enter");
    store_receipt(&prefs);
    assert!(rx.try_iter().any(|c| matches!(c,
        Command::Store(Action::Discover(q, Some(_), Sort::Relevance)) if q == "正在播放"
    )));
    click(&prefs, 450., STORE_ACTION_Y);
    assert!(drive(&prefs, |p, _, _| p
        .detail
        .as_ref()
        .is_some_and(|d| &*d.id == "music")));
    click(&prefs, 243., 55.);
    shot(&prefs, "discover-return");
    assert!(drive(&prefs, |p, _, _| p.detail.is_none()
        && p.market.query == "正在播放"
        && p.snapshot.store.filter.is_some()));
    prefs.shutdown().unwrap();

    // 本地能按 ID 命中，慢源只返回名称匹配项。两种回执顺序都不能让焦点留在消失的按钮上。
    for back_first in [false, true] {
        let gate = Arc::<Mutex<()>>::default();
        let (prefs, _rx) = gated_window(Target::Home, gate.clone());
        click(&prefs, 86., 290.);
        store_receipt(&prefs);
        receipt(&prefs, |p, cx| {
            p.post(Command::Enable("music".into(), false), cx)
        });
        click(&prefs, 942., 102.);
        type_input(&prefs, "music");
        let hold = gate.lock().unwrap();
        keypress(&prefs, "enter");
        click(&prefs, 450., STORE_ACTION_Y);
        let opened = drive(&prefs, |p, _, _| {
            p.store_busy() && p.detail.as_ref().is_some_and(|d| &*d.id == "music")
        });
        if back_first {
            keypress(&prefs, "escape");
        }
        let restored = !back_first || drive(&prefs, on_card);
        drop(hold);
        assert!(opened && restored);
        store_receipt(&prefs);
        if !back_first {
            keypress(&prefs, "escape");
        }
        assert!(drive(&prefs, |p, w, _| p.detail.is_none()
            && p.snapshot.store.items.is_empty()
            && p.focus.is_focused(w)));
        keypress(&prefs, "tab");
        assert!(drive(&prefs, |p, w, cx| w
            .focused(cx)
            .is_some_and(|f| f.is_rendered(w) && f != p.focus)));
        prefs.shutdown().unwrap();
    }
}

fn checked_tickets(prefs: &Preferences) -> Vec<String> {
    drive(prefs, |p, _, _| p.market.welcome.clone()).expect("仍应处于首次选择")
}

#[test]
#[ignore = "私有桌面检查离线跳过、搜索移除和票据失效"]
fn welcome_skip() {
    let (prefs, rx) = window(Target::Welcome);
    store_receipt(&prefs);
    click(&prefs, 910., 708.);
    prefs.open(Target::Home).unwrap();
    settle(&prefs);
    assert!(drive(&prefs, |p, _, _| p.market.welcome.is_none()));
    prefs.open(Target::Welcome).unwrap();
    settle(&prefs);
    store_receipt(&prefs);
    click(&prefs, 450., STORE_ACTION_Y);
    click(&prefs, 740., STORE_ACTION_Y);
    click(&prefs, 946., 99.);
    drive(&prefs, |_, w, cx| {
        let input = w.focused_input(cx).unwrap().as_input().unwrap().clone();
        input.update(cx, |s, cx| {
            s.replace_and_mark_text_in_range(None, "zhuan", None, w, cx);
        });
    });
    settle(&prefs);
    assert_eq!(checked_tickets(&prefs), ["timer:1.2.0", "clock:1.2.0"]);
    click(&prefs, 1010., 708.);
    type_input(&prefs, "专注");
    assert_eq!(checked_tickets(&prefs), ["timer:1.2.0", "clock:1.2.0"]);
    type_input(&prefs, "时钟");
    assert_eq!(checked_tickets(&prefs), ["clock:1.2.0"]);
    // 同一个插件的发行票据已换，新版本不能自动续选。
    drive(&prefs, |p, _, cx| {
        let store = Arc::make_mut(&mut Arc::make_mut(&mut p.snapshot).store);
        store.items[1].ticket = "clock:1.2.1".into();
        cx.notify();
    });
    settle(&prefs);
    click(&prefs, 1010., 708.);
    assert!(checked_tickets(&prefs).is_empty());
    click(&prefs, 946., 99.);
    type_input(&prefs, "不存在");
    shot(&prefs, "welcome-empty");
    keypress(&prefs, "escape");
    assert!(drive(&prefs, |p, _, _| p.market.welcome.is_none()));
    prefs.shutdown().unwrap();
    assert!(!rx.try_iter().any(|c| matches!(
        c,
        Command::Store(Action::Install(_) | Action::InstallSelected(_))
    )));
}

#[test]
#[ignore = "私有桌面检查首装多选、连击和部分失败重试"]
fn welcome_install() {
    let gate = Arc::<Mutex<()>>::default();
    let hold = gate.lock().unwrap();
    let (prefs, rx) = gated_window(Target::Welcome, gate.clone());
    shot(&prefs, "welcome-loading");
    drop(hold);
    store_receipt(&prefs);
    shot(&prefs, "welcome-offline");
    assert_eq!(searches(&rx), [(String::new(), None)]);
    click(&prefs, 1040., 47.);
    store_receipt(&prefs);
    assert_eq!(searches(&rx), [(String::new(), None)]);
    shot(&prefs, "welcome-unselected");
    click(&prefs, 1010., 708.);
    assert!(checked_tickets(&prefs).is_empty());
    click(&prefs, 450., STORE_ACTION_Y);
    // 「主题色」不能命中「主题」，切换分类也不能丢掉已勾选的计时器。
    click(&prefs, 302., 147.);
    shot(&prefs, "discover-theme");
    click(&prefs, 320., 320.);
    store_receipt(&prefs);
    shot(&prefs, "welcome-detail");
    assert!(drive(&prefs, |p, _, _| p
        .snapshot
        .store
        .detail
        .as_ref()
        .is_some_and(|i| i.id == "clock")));
    keypress(&prefs, "tab");
    keypress(&prefs, "tab");
    keypress(&prefs, "space");
    keypress(&prefs, "escape");
    click(&prefs, 242., 147.);
    shot(&prefs, "welcome-selected");
    assert!(!drive(&prefs, |p, _, _| p.market.open()));
    assert_eq!(checked_tickets(&prefs), ["timer:1.2.0", "clock:1.2.0"]);
    assert!(!rx.try_iter().any(|c| matches!(
        c,
        Command::Store(Action::Discover(..) | Action::Install(_) | Action::InstallSelected(_))
            | Command::Inspect(_)
            | Command::Select(_)
    )));
    drive(&prefs, |_, w, _| w.resize(layout::MIN));
    shot(&prefs, "welcome-compact");
    click(&prefs, 595., 447.);
    click(&prefs, 595., 447.);
    store_receipt(&prefs);
    shot(&prefs, "welcome-installing");
    assert!(drive(&prefs, |p, _, _| !p.store_busy() && p.installing_selected()));
    drive(&prefs, |_, w, _| w.resize(layout::DEFAULT));
    settle(&prefs);
    // 前两项还在下载时可继续选择并提交第三项。
    click(&prefs, 1015., STORE_ACTION_Y);
    click(&prefs, 1010., 708.);
    store_receipt(&prefs);
    shot(&prefs, "welcome-partial");
    // 商店安装回执先于运行时插件清单到达。
    drive(&prefs, |p, _, cx| {
        let snapshot = Arc::make_mut(&mut p.snapshot);
        assert!(!snapshot.scanning);
        snapshot.plugins = Arc::default();
        cx.notify();
    });
    settle(&prefs);
    click(&prefs, 450., STORE_ACTION_Y);
    assert!(drive(&prefs, |p, _, _| p.error.is_none() && p.detail.is_none()));
    assert_eq!(checked_tickets(&prefs), ["clock:1.2.0"]);
    click(&prefs, 1010., 708.);
    store_receipt(&prefs);
    shot(&prefs, "welcome-complete");
    assert!(drive(&prefs, |p, _, _| p.market.welcome.is_none()
        && p.snapshot.store.managed.len() == 3));
    let mut batches = rx.try_iter().filter_map(|c| match c {
        Command::Store(Action::InstallSelected(t)) => Some(t),
        _ => None,
    });
    assert_eq!(batches.next().unwrap(), ["timer:1.2.0", "clock:1.2.0"]);
    assert_eq!(batches.next().unwrap(), ["music:1.2.0"]);
    assert_eq!(batches.next().unwrap(), ["clock:1.2.0"]);
    assert!(batches.next().is_none());
    click(&prefs, 717., 700.);
    click(&prefs, 740., STORE_ACTION_Y);
    idle(&prefs);
    shot(&prefs, "welcome-settings");
    assert!(drive(&prefs, |p, _, _| p
        .snapshot
        .session
        .as_ref()
        .is_some_and(|s| &*s.plugin == "clock")));
    prefs.shutdown().unwrap();
}

#[test]
#[ignore = "私有桌面检查首装跳过后搜索，已离开列表的失败项仍逐条提示"]
fn welcome_download_errors() {
    let (prefs, _rx) = window(Target::Welcome);
    store_receipt(&prefs);
    click(&prefs, 1040., 47.);
    store_receipt(&prefs);
    // 一项已换版，另两项已受理，不能因过期票据丢弃整批回执。
    receipt(&prefs, |p, cx| {
        let tickets = ["timer:1.2.0", "clock:1.2.0", "music:1.1.0"].map(String::from);
        p.post(Command::Store(Action::InstallSelected(tickets.into())), cx)
    });
    assert!(drive(&prefs, |p, _, _| p.snapshot.store.error.is_some()));
    click(&prefs, 910., 708.);
    assert!(drive(&prefs, |p, _, _| p.market.welcome.is_none()
        && p.installing_selected()));
    click(&prefs, 946., 99.);
    type_input(&prefs, "不存在");
    keypress(&prefs, "enter");
    store_receipt(&prefs);
    assert!(drive(&prefs, |p, _, cx| p.snapshot.store.items.is_empty()
        && p.install_errors
            .iter()
            .map(|(t, _)| t)
            .eq(["timer:1.2.0", "clock:1.2.0"])
        && p.install_error_bar(cx).is_some()));
    prefs.shutdown().unwrap();
}

const NOTE_PACKAGE: &str = r"C:\测试 目录\随手记.island";
const PACKAGES: [&str; 4] = [
    NOTE_PACKAGE,
    r"C:\计时器.ISLAND",
    r"C:\损坏.island",
    r"C:\日程.island",
];

fn drop_files(prefs: &Preferences, paths: &[&str], cancel: bool) {
    use gpui::{ExternalPaths, FileDropEvent::*, PlatformInput::FileDrop};
    // Windows 仅在进入时提供路径。在详情的安装按钮上跨帧拖放，检查松手是否误触。
    let position = point(px(1050.), px(704.));
    let paths = ExternalPaths(paths.iter().map(PathBuf::from).collect());
    mouse(prefs, [FileDrop(Entered { position, paths })]);
    let end = if cancel { Exited } else { Submit { position } };
    mouse(prefs, [FileDrop(Pending { position }), FileDrop(end)]);
}

fn check_note_preview(prefs: &Preferences, rx: &mpsc::Receiver<Command>) {
    store_receipt(prefs);
    assert!(
        matches!(rx.try_recv(), Ok(Command::Store(Action::Import(p))) if p == [PathBuf::from(NOTE_PACKAGE)])
    );
    assert!(drive(prefs, |p, _, _| p.market.open()
        && p.snapshot.store.detail.is_some()));
}

#[test]
#[ignore = "私有桌面检查外部文件拖放、批量确认和部分失败重试"]
fn package_drop() {
    let gate = Arc::<Mutex<()>>::default();
    let (prefs, rx) = gated_window(Target::Home, gate.clone());
    let next = || rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let other = r"C:\测试 目录\说明.txt";
    // 外部拖动已取消，接下来的窗口内拖动只能调整顺位。
    click(&prefs, 80., 136.);
    drop_files(&prefs, &[NOTE_PACKAGE], true);
    drag(&prefs, 242., 182., 242., 244.);
    assert!(matches!(next(), Command::Priorities(_)));
    drop_files(&prefs, &[other], false);
    assert!(rx.try_recv().is_err());
    keypress(&prefs, "tab");
    drop_files(&prefs, &[other, NOTE_PACKAGE], false);
    check_note_preview(&prefs, &rx);
    // 在键盘操作后的抽屉上再拖入一批，不应误触原详情的安装。
    keypress(&prefs, "tab");
    drop_files(&prefs, &PACKAGES, false);
    store_receipt(&prefs);
    assert!(matches!(next(), Command::Store(Action::CloseDetail)));
    assert!(
        matches!(next(), Command::Store(Action::Import(p)) if p == PACKAGES.map(PathBuf::from))
    );
    assert!(drive(&prefs, |p, _, _| p.snapshot.store.detail.is_none()
        && p.snapshot.store.imports.len() == PACKAGES.len()));
    shot(&prefs, "import-batch");
    compact_dark(&prefs);
    keypress(&prefs, "enter");
    assert!(rx.try_recv().is_err());
    keypress(&prefs, "end");
    shot(&prefs, "import-batch-compact");
    keypress(&prefs, "home");
    let install = || click(&prefs, 600., 447.);
    let hold = gate.lock().unwrap();
    for key in ["tab", "tab", "tab", "enter"] {
        keypress(&prefs, key);
    }
    // 先确认键盘已提交，避免后一次点击掩盖键盘失效。
    assert!(matches!(next(), Command::Store(Action::InstallLocal(t))
        if t == ["local:notes:1.2.0", "local:timer:1.2.0"]));
    shot(&prefs, "import-installing");
    install();
    drop(hold);
    store_receipt(&prefs);
    assert!(rx.try_recv().is_err());
    assert!(drive(&prefs, |p, _, _| {
        let store = &p.snapshot.store;
        store.imports[1].error.is_some()
            && store.managed.contains("notes")
            && p.install_errors.is_empty()
    }));
    shot(&prefs, "import-partial");
    install();
    store_receipt(&prefs);
    assert!(
        matches!(next(), Command::Store(Action::InstallLocal(t)) if t == ["local:timer:1.2.0"])
    );
    shot(&prefs, "import-complete");
    install();
    keypress(&prefs, "escape");
    assert!(matches!(next(), Command::Store(Action::CloseDetail)));
    assert!(!drive(&prefs, |p, _, _| p.market.open()));
}

#[test]
#[ignore = "私有桌面检查关闭预览取消待导入批次，已提交的安装失败仍逐条提示"]
fn package_drop_late_error() {
    let gate = Arc::<Mutex<()>>::default();
    let (prefs, _rx) = gated_window(Target::Home, gate.clone());
    let hold = gate.lock().unwrap();
    drop_files(&prefs, &[NOTE_PACKAGE], false);
    drop_files(&prefs, &PACKAGES, false);
    let queued = drive(&prefs, |p, _, _| p.target.is_some());
    keypress(&prefs, "escape");
    drop(hold);
    store_receipt(&prefs);
    assert!(queued && drive(&prefs, |p, _, _| p.target.is_none() && !p.market.open()));

    drop_files(&prefs, &[PACKAGES[1], r"C:\专注时钟.island"], false);
    store_receipt(&prefs);
    let hold = gate.lock().unwrap();
    click(&prefs, 1000., 708.);
    keypress(&prefs, "escape");
    drop(hold);
    store_receipt(&prefs);
    assert!(drive(&prefs, |p, _, cx| !p.market.open()
        && p.install_errors.len() == 2
        && p.install_error_bar(cx).is_some()));
    drop_files(&prefs, &[NOTE_PACKAGE, PACKAGES[2]], false);
    store_receipt(&prefs);
    assert!(drive(&prefs, |p, _, _| p.snapshot.store.imports.len() == 2
        && p.snapshot.store.install_results.is_empty()));
    click(&prefs, 1000., 708.);
    store_receipt(&prefs);
    keypress(&prefs, "tab");
    keypress(&prefs, "tab");
    for (ticket, reason) in [
        ("local:timer:1.2.0", "写入安装记录失败，请重试"),
        ("local:clock:1.2.0", "无法读取插件包"),
    ] {
        assert!(drive(&prefs, move |p, _, cx| p
            .install_errors
            .front()
            .is_some_and(|(t, r)| t == ticket && r == reason)
            && p.install_error_bar(cx).is_some()));
        keypress(&prefs, "enter");
    }
    assert!(drive(&prefs, |p, _, _| p.market.open()
        && p.snapshot.store.managed.contains("notes")
        && p.install_errors.is_empty()));
}

#[test]
#[ignore = "私有桌面检查拖入插件包时保留草稿，插件拒绝离开时取消导入"]
fn package_drop_while_editing() {
    let (prefs, rx) = window(Target::Settings("clock".into()));
    action(&prefs, "new");
    drop_files(&prefs, &PACKAGES, false);
    assert!(drive(&prefs, |p, _, _| p.draft().is_some() && p.target.is_none()));
    action(&prefs, "cancel");
    action(&prefs, "pending");
    drop_files(&prefs, &PACKAGES, false);
    reject_leave(&prefs);
    assert!(!rx.try_iter().any(|cmd| matches!(cmd, Command::Store(_))));
}

#[test]
#[ignore = "私有桌面检查双击插件包、筛选后更新与自动更新设置"]
fn package_updates() {
    let (prefs, rx) = window(Target::Import(vec![NOTE_PACKAGE.into()]));
    check_note_preview(&prefs, &rx);
    shot(&prefs, "import");
    click(&prefs, 1050., 704.);
    store_receipt(&prefs);
    assert!(
        matches!(rx.try_recv(), Ok(Command::Store(Action::Install(t))) if t == "local:notes:1.2.0")
    );
    keypress(&prefs, "escape");
    prefs.open(Target::PluginUpdates).unwrap();
    settle(&prefs);
    assert!(searches(&rx).is_empty());
    assert!(drive(&prefs, |p, _, _| p.snapshot.store.auto_update));
    // 每次回执都会替换快照，点击两个顶栏开关前分别模拟仍在检查更新。
    let toggle_during_check = |x, y| {
        drive(&prefs, |p, _, cx| {
            Arc::make_mut(&mut Arc::make_mut(&mut p.snapshot).store).checking = true;
            cx.notify();
        });
        settle(&prefs);
        click(&prefs, x, y);
        store_receipt(&prefs);
    };
    toggle_during_check(781., 47.);
    assert!(!drive(&prefs, |p, _, _| p.snapshot.store.auto_update));
    click(&prefs, 781., 47.);
    store_receipt(&prefs);
    assert!(drive(&prefs, |p, _, _| p.snapshot.store.auto_update));
    click(&prefs, 1026., 47.);
    assert!(rx.try_iter().any(
        |c| matches!(c, Command::Store(Action::UpdateAll(t)) if t == ["timer:1.2.0", "clock:1.2.0"])
    ));
    click(&prefs, 946., 99.);
    type_input(&prefs, "专注");
    drive(&prefs, |_, w, _| w.resize(layout::MIN));
    shot(&prefs, "updates-compact");
    click(&prefs, 602., 32.);
    assert!(
        rx.try_iter()
            .any(|c| matches!(c, Command::Store(Action::UpdateAll(t)) if t == ["clock:1.2.0"]))
    );
    // 提醒直达应解除旧筛选；再点一级入口才进入「发现」。
    store_receipt(&prefs);
    receipt(&prefs, |p, cx| {
        let filter = Some(p.snapshot.store.sources[0].url.clone());
        p.post(Command::Store(Action::Filter(filter)), cx)
    });
    prefs.open(Target::PluginUpdates).unwrap();
    settle(&prefs);
    store_receipt(&prefs);
    assert!(drive(&prefs, |p, _, _| p.snapshot.store.filter.is_none()));
    click(&prefs, 602., 32.);
    assert!(rx.try_iter().any(
        |c| matches!(c, Command::Store(Action::UpdateAll(t)) if t == ["timer:1.2.0", "clock:1.2.0"])
    ));
    click(&prefs, 28., 222.);
    store_receipt(&prefs);
    assert_eq!(searches(&rx), [(String::new(), None)]);
    toggle_during_check(494., 36.);
    assert!(!drive(&prefs, |p, _, _| p.snapshot.store.show_screenshots));
    prefs.shutdown().unwrap();
}

#[test]
#[ignore = "私有桌面检查放弃确认是否泄露输入"]
fn draft() {
    let (prefs, rx) = window(Target::Settings("clock".into()));
    action(&prefs, "new");
    click(&prefs, 1035., 108.);
    shot(&prefs, "draft");
    click(&prefs, 400., 155.);
    type_input(&prefs, "draft");
    prefs.open(Target::Settings("timer".into())).unwrap();
    settle(&prefs);
    assert!(drive(&prefs, |p, _, _| p.draft().is_some()));
    click(&prefs, 100., 376.);
    assert!(drive(&prefs, |p, _, _| p.draft().is_some()));
    click(&prefs, 50., 92.);
    assert!(drive(&prefs, |_, w, cx| w.has_active_dialog(cx)));
    keypress(&prefs, "escape");
    assert!(drive(&prefs, |p, _, _| p
        .snapshot
        .session
        .as_ref()
        .unwrap()
        .page
        .as_ref()
        .unwrap()
        .subview
        .is_some()));
    assert!(
        !rx.try_iter()
            .any(|cmd| matches!(cmd, Command::Action { event, .. } if event.payload.is_some()))
    );
    click(&prefs, 50., 92.);
    keypress(&prefs, "tab");
    keypress(&prefs, "enter");
    assert!(
        matches!(rx.recv_timeout(Duration::from_secs(2)), Ok(Command::Action { event, .. }) if event.id == ActionId::Named("cancel".into()))
    );
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(2)),
        Ok(Command::Select(None))
    ));
    prefs.open(Target::Settings("clock".into())).unwrap();
    settle(&prefs);
    action(&prefs, "broken");
    click(&prefs, 50., 92.);
    keypress(&prefs, "tab");
    keypress(&prefs, "enter");
    assert!(drive(&prefs, |p, _, _| p.draft().is_some()
        && p.snapshot.session.as_ref().unwrap().error.is_some()));
    action(&prefs, "redraw");
    rx.try_iter().for_each(drop);
    click(&prefs, 50., 92.);
    keypress(&prefs, "tab");
    keypress(&prefs, "enter");
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(2)),
        Ok(Command::Select(None))
    ));
    prefs.open(Target::Settings("clock".into())).unwrap();
    settle(&prefs);
    action(&prefs, "new");
    action(&prefs, "lock");
    assert!(drive(&prefs, |p, _, _| p.snapshot.config_error.is_some()));
    shot(&prefs, "draft-locked");
    rx.try_iter().for_each(drop);
    click(&prefs, 50., 92.);
    keypress(&prefs, "tab");
    keypress(&prefs, "enter");
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(2)),
        Ok(Command::Select(None))
    ));
    prefs.shutdown().unwrap();
}

#[test]
#[ignore = "私有桌面核对放弃确认期间的草稿重建"]
fn discard_uses_the_current_close_action_only_for_the_confirmed_draft() {
    let (prefs, rx) = window(Target::Settings("clock".into()));
    for change in ["switch-account", "rename"] {
        action(&prefs, "notes");
        click(&prefs, 50., 92.);
        assert!(drive(&prefs, |_, w, cx| w.has_active_dialog(cx)));
        action(&prefs, change);
        rx.try_iter().for_each(drop);
        keypress(&prefs, "tab");
        keypress(&prefs, "enter");
        if change == "switch-account" {
            assert!(drive(&prefs, |p, _, _| p.cancel_sent.is_none()
                && p.draft().unwrap().1.draft_id == 2));
            assert!(rx.try_recv().is_err());
        } else {
            assert!(matches!(rx.recv_timeout(Duration::from_secs(2)),
                Ok(Command::Action { event, .. }) if event.id == ActionId::Inline(2)));
        }
    }
}

#[test]
#[ignore = "私有桌面检查关窗等待中的二次唤起"]
fn activation_during_close_waits_for_the_edit_and_opens_the_target() {
    let (prefs, rx) = window(Target::Settings("clock".into()));
    action(&prefs, "pending");
    let close = || assert!(!drive(&prefs, |p, w, cx| p.should_close(w, cx)));
    // 再次关窗打开「放弃等待」，旧确认不能关闭已经更换的会话。
    close();
    close();
    action(&prefs, "replace-session");
    action(&prefs, "done");
    assert!(drive(&prefs, |p, w, cx| w.has_active_dialog(cx)
        && p.error.is_some()));
    keypress(&prefs, "tab");
    keypress(&prefs, "enter");
    action(&prefs, "pending");
    close();
    prefs.open(Target::Settings("timer".into())).unwrap();
    settle(&prefs);
    assert!(drive(&prefs, |p, _, _| p.pending_actions()
        && p.detail.as_ref().is_some_and(|d| &*d.id == "clock")));
    rx.try_iter().for_each(drop);
    action(&prefs, "done");
    assert!(
        rx.try_iter()
            .any(|c| matches!(c, Command::Select(Some(id)) if &*id == "timer"))
    );
    assert!(drive(&prefs, |p, _, _| p
        .detail
        .as_ref()
        .is_some_and(|d| d.tab.is_settings() && &*d.id == "timer")));
}

#[test]
#[ignore = "私有桌面检查直达和切页等待期间生成的草稿"]
fn settings_request_preserves_a_draft_created_by_the_pending_action() {
    let (prefs, rx) = window(Target::Settings("clock".into()));
    for (direct, abandon) in [(true, false), (true, true), (false, true)] {
        action(&prefs, "pending");
        if direct {
            prefs.open(Target::Settings("timer".into())).unwrap();
            settle(&prefs);
        } else {
            click(&prefs, 70., 92.);
        }
        if abandon {
            click(&prefs, 1004., 55.);
            assert!(drive(&prefs, |_, w, cx| w.has_active_dialog(cx)));
        }
        rx.try_iter().for_each(drop);
        action(&prefs, "notes");
        action(&prefs, "done");
        if abandon {
            keypress(&prefs, "tab");
            keypress(&prefs, "enter");
        }
        assert!(drive(&prefs, |p, _, _| p.draft().is_some()
            && p.target.is_none()
            && p.leaving.is_none()));
        assert!(!rx.try_iter().any(|c| matches!(c, Command::Select(_))));
        action(&prefs, "cancel");
    }
}

fn reject_leave(prefs: &Preferences) {
    assert!(drive(prefs, |p, _, _| p.leaving.is_some() && p.target.is_some()));
    action(prefs, "reject");
    assert!(drive(prefs, |p, _, _| p.detail.is_some()
        && p.leaving.is_none()
        && p.target.is_none()));
}

#[test]
#[ignore = "私有桌面检查等待时的返回、关窗和外部直达"]
fn slow_plugin() {
    let gate = Arc::<Mutex<()>>::default();
    let (prefs, rx) = gated_window(Target::Settings("clock".into()), gate.clone());
    action(&prefs, "pending");
    action(&prefs, "pending");
    assert_eq!(
        rx.try_iter()
            .filter(|c| matches!(c, Command::Action { .. }))
            .count(),
        1
    );
    prefs
        .open(Target::Channel(island_core::activity::ChannelId::new(
            "timer", "end",
        )))
        .unwrap();
    settle(&prefs);
    shot(&prefs, "waiting");
    reject_leave(&prefs);
    thread::sleep(Duration::from_millis(350));
    shot(&prefs, "action-rejected");
    // 即使重绘已撤下拒绝提示，也不能再执行旧的直达或普通返回。
    for direct in [true, false] {
        action(&prefs, "pending");
        if direct {
            prefs.open(Target::Settings("timer".into())).unwrap();
            settle(&prefs);
        } else {
            keypress(&prefs, "escape");
        }
        click(&prefs, 1004., 55.);
        assert!(drive(&prefs, |_, w, cx| w.has_active_dialog(cx)));
        action(&prefs, "reject");
        action(&prefs, "redraw");
        keypress(&prefs, "tab");
        keypress(&prefs, "enter");
        assert!(drive(&prefs, |p, w, cx| !w.has_active_dialog(cx)
            && p.detail.as_ref().is_some_and(|d| &*d.id == "clock")));
    }
    action(&prefs, "delete");
    shot(&prefs, "undo");
    // 只模拟复制完成，不触碰系统剪贴板。合并提示中的撤销可用，撤销后仍可关闭复制提示。
    drive(&prefs, |p, w, cx| {
        w.resize(layout::MIN);
        p.completed("已复制 QQ 群号".into(), cx);
    });
    shot(&prefs, "undo-copy-compact");
    click(&prefs, 498., 439.);
    assert!(rx.try_iter().any(|c| matches!(c, Command::Undo(7))));
    let height = || drive(&prefs, |p, _, _| p.scroll.bounds().size.height);
    let with_notice = height();
    click(&prefs, 432., 439.);
    assert!(height() > with_notice);
    drive(&prefs, |_, w, _| w.resize(layout::DEFAULT));
    action(&prefs, "pending");
    assert!(!drive(&prefs, |p, w, cx| p.should_close(w, cx)));
    settle(&prefs);
    keypress(&prefs, "escape");
    assert!(drive(&prefs, |p, _, _| p.leaving.is_none() && p.detail.is_some()));
    click(&prefs, 70., 92.);
    click(&prefs, 1004., 55.);
    assert!(drive(&prefs, |_, w, cx| w.has_active_dialog(cx)));
    keypress(&prefs, "tab");
    keypress(&prefs, "enter");
    assert!(drive(&prefs, |p, _, _| p.detail.is_none()
        && p.page == super::panel::Page::Environment));
    assert!(rx.try_iter().any(|c| matches!(c, Command::Select(None))));
    click(&prefs, 82., 290.);
    click(&prefs, 85., 334.);
    click(&prefs, 650., 193.);
    let next = || rx.recv_timeout(Duration::from_secs(2));
    let fill = || {
        rx.try_iter().for_each(drop);
        let hold = gate.lock().unwrap();
        drive(&prefs, |p, _, cx| p.send(Command::Resume, cx));
        assert!(matches!(next(), Ok(Command::Resume)));
        drive(&prefs, |p, _, cx| {
            for _ in 0..64 {
                p.send(Command::Resume, cx);
            }
        });
        hold
    };
    let drain = |hold| {
        drop(hold);
        for _ in 0..64 {
            assert!(matches!(next(), Ok(Command::Resume)));
        }
        settle(&prefs);
    };
    // 队列满时按住滑条关窗，终值须保留到松手并只提交一次。
    let hold = fill();
    mouse(&prefs, [down(844., 608.)]);
    let refused = drive(&prefs, |p, w, cx| !p.should_close(w, cx));
    drain(hold);
    assert!(refused);
    mouse(&prefs, [up(844., 608.)]);
    assert!(
        matches!(next(), Ok(Command::Setting { value: Some(SettingValue::Integer(v)), .. }) if v > 25)
    );
    assert!(rx.try_recv().is_err());
    // 已受理的值即使中间经历队列满和回执，拖回原位松手也不能再写一次。
    let drag = |x| {
        PlatformInput::MouseMove(gpui::MouseMoveEvent {
            position: point(px(x), px(608.)),
            pressed_button: Some(MouseButton::Left),
            ..Default::default()
        })
    };
    mouse(&prefs, [down(780., 608.)]);
    assert!(
        matches!(next(), Ok(Command::Setting { value: Some(SettingValue::Integer(v)), .. }) if v < 25)
    );
    let hold = fill();
    mouse(&prefs, [drag(810.), drag(844.)]);
    let refused = drive(&prefs, |p, w, cx| !p.should_close(w, cx));
    mouse(&prefs, [drag(780.)]);
    drain(hold);
    assert!(refused);
    mouse(&prefs, [up(780., 608.)]);
    drive(&prefs, |p, _, cx| p.send(Command::Resume, cx));
    assert!(matches!(next(), Ok(Command::Resume)));
    // 编辑框未失焦时点停用，最后一个输入必须先由插件消费。
    click(&prefs, 1036., 501.);
    shot(&prefs, "plugin-edit");
    click(&prefs, 416., 546.);
    type_input(&prefs, "计划");
    let hold = fill();
    let retained = drive(&prefs, |p, w, cx| {
        p.navigate(super::panel::Page::Overview, w, cx);
        p.detail.is_some() && !p.should_close(w, cx) && p.leaving.is_none()
    });
    drain(hold);
    assert!(retained);
    assert!(drive(&prefs, |_, w, cx| w
        .focused_input(cx)
        .and_then(|s| s.as_input().cloned())
        .is_some_and(|input| input
            .read(cx)
            .text()
            .to_string()
            .contains("计划"))));
    click(&prefs, 975., 54.);
    assert!(drive(&prefs, |p, _, _| p.pending_actions()
        && matches!(p.leaving, Some(super::navigation::Leave::Disable))));
    assert!(matches!(next(), Ok(Command::Action { event, .. })
        if event.id == ActionId::Named("name".into())
        && matches!(event.payload.as_ref(), Some(SettingValue::String(text)) if text.contains("计划"))));
    // 以服务收到的顺序为准，绘制完成不代表服务已经处理了停用请求。
    action(&prefs, "done");
    assert!(
        matches!(next(), Ok(Command::Action { event, .. }) if event.id == ActionId::Named("done".into()))
    );
    assert!(matches!(next(), Ok(Command::Enable(id, false)) if &*id == "clock"));
    prefs.shutdown().unwrap();
}

#[test]
#[ignore = "私有桌面检查录制序号、移焦、切页和筛选"]
fn shortcut_capture_and_filters() {
    let (prefs, rx) = window(Target::Home);
    click(&prefs, 80., 224.);
    let recording = || drive(&prefs, |p, _, _| p.shortcuts.capture.as_ref().map(|r| r.1));
    click(&prefs, 970., 281.);
    let previous = recording().unwrap();
    keypress(&prefs, "tab");
    assert_eq!(recording(), None);
    click(&prefs, 970., 281.);
    click(&prefs, 80., 92.);
    assert_eq!(recording(), None);
    click(&prefs, 80., 224.);
    click(&prefs, 970., 281.);
    let current = recording().unwrap();
    let captured = |serial| {
        drive(&prefs, move |p, w, cx| {
            // 确认框截图和随后的搜索点击都需要稳定布局，跳过淡入淡出。
            let env = &mut Arc::make_mut(&mut p.snapshot).environment;
            env.reduced_motion = island_core::ReducedMotionPolicy::Reduced;
            env.captured_hotkey = Some((serial, "Ctrl+Alt+M".parse().unwrap()));
            p.receive_hotkey(w, cx);
        })
    };
    captured(previous);
    assert_eq!(recording(), Some(current));
    captured(current);
    shot(&prefs, "shortcut-conflict");
    assert!(drive(&prefs, |_, w, cx| w.has_active_dialog(cx)));
    keypress(&prefs, "enter");
    assert!(!drive(&prefs, |_, w, cx| w.has_active_dialog(cx)));
    assert_eq!(recording(), None);
    assert!(rx.try_recv().is_err());

    click(&prefs, 330., 123.);
    type_input(&prefs, "播放");
    click(&prefs, 915., 124.);
    shot(&prefs, "shortcut-assigned");
    click(&prefs, 968., 281.);
    keypress(&prefs, "ctrl-alt-n");
    assert!(matches!(rx.recv_timeout(Duration::from_secs(2)),
        Ok(Command::Hotkey { target: (key, _), .. }) if &*key == "music.next@test"));
    settle(&prefs);
    drive(&prefs, |p, _, cx| {
        let rows = &mut Arc::make_mut(&mut p.snapshot).environment.shortcuts;
        let s = Arc::make_mut(rows)
            .iter_mut()
            .find(|s| &*s.key == "music.next@test")
            .unwrap();
        s.error =
            Some("Ctrl+Alt+F 无法注册，可能已被系统或其他应用占用。保留原快捷键 Ctrl+Alt+N".into());
        cx.notify();
    });
    click(&prefs, 1025., 124.);
    shot(&prefs, "shortcut-problems");
    click(&prefs, 968., 220.);
    keypress(&prefs, "ctrl-shift-9");
    assert!(matches!(rx.recv_timeout(Duration::from_secs(2)),
        Ok(Command::Hotkey { target: (key, _), next: Some(c), .. })
            if &*key == "music.next@test" && c.binding == "Ctrl+Shift+9".parse().unwrap()));
    prefs.shutdown().unwrap();
}

#[test]
#[ignore = "私有桌面检查外部改绑后旧菜单和录制失效"]
fn shortcut_external_change_invalidates_menu_and_recording() {
    let (prefs, rx) = window(Target::Home);
    click(&prefs, 80., 224.);
    let external = |key: &'static str| {
        drive(&prefs, move |p, w, cx| {
            let rows = &mut Arc::make_mut(&mut p.snapshot).environment.shortcuts;
            let row = &mut Arc::make_mut(rows)[0];
            let binding = key.parse().unwrap();
            row.active = Some(binding);
            row.binding = Some(island_core::HotkeyConfig {
                binding,
                enabled: true,
            });
            p.receive_hotkey(w, cx);
            cx.notify();
        });
        settle(&prefs);
    };
    external("Ctrl+Alt+P");
    click(&prefs, 1036., 221.);
    external("Ctrl+Alt+A");
    keypress(&prefs, "down");
    keypress(&prefs, "down");
    keypress(&prefs, "enter");
    assert!(drive(&prefs, |p, _, _| p.error.is_some()));
    assert!(rx.try_recv().is_err());
    // 过期提示在列表上方占一行。用户重新选择有效行后自动撤下。
    click(
        &prefs,
        970.,
        221. + f32::from(control::BAR_MIN_HEIGHT + space::SECTION),
    );
    assert!(drive(&prefs, |p, _, _| p.shortcuts.capture.is_some()
        && p.error.is_none()));
    external("Ctrl+Alt+B");
    assert!(drive(&prefs, |p, _, _| p.shortcuts.capture.is_none()));
    assert!(rx.try_recv().is_err());

    // 窗口先用旧值提交，宿主拒绝后返回实际绑定。重新提交成功才撤下对应的失败提示。
    let retry = || {
        receipt(&prefs, |p, cx| {
            p.post(
                Command::Hotkey {
                    target: p.snapshot.environment.shortcuts[0].selection(),
                    next: None,
                    replace: None,
                },
                cx,
            )
        })
    };
    retry();
    assert!(drive(&prefs, |p, _, _| p.error.as_deref()
        == Some("快捷键已变更，请重试")));
    retry();
    assert!(drive(&prefs, |p, _, _| p.error.is_none()
        && p.snapshot.environment.shortcuts[0].binding.is_none()));

    // 活动撤下后，插件最后一条快捷命令和录制控件一同消失。
    prefs.open(Target::Settings("clock".into())).unwrap();
    drive(&prefs, |_, w, _| w.resize(layout::MIN));
    settle(&prefs);
    click(&prefs, 255., 106.);
    click(&prefs, 566., 210.);
    assert!(drive(&prefs, |p, _, _| p.shortcuts.capture.is_some()));
    action(&prefs, "unpublish");
    assert!(drive(&prefs, |p, w, cx| p.shortcuts.capture.is_none()
        && p.detail.as_ref().unwrap().tab == PluginTab::Diagnostics
        && w.focused(cx).is_some_and(|f| f.is_rendered(w))));
    keypress(&prefs, "escape");
    assert!(drive(&prefs, |p, _, _| p.detail.is_none()));
    prefs.shutdown().unwrap();
}

#[test]
#[ignore = "私有桌面检查快捷键冲突、反查和插件详情"]
fn shortcut_commands() {
    let (prefs, rx) = window(Target::Home);
    click(&prefs, 80., 224.);
    idle(&prefs);
    click(&prefs, 970., 221.);
    keypress(&prefs, "escape");
    for accept in [false, true] {
        // Esc 和取消冲突都应回到刚才那一行，Enter 可直接重新录制。
        keypress(&prefs, "enter");
        keypress(&prefs, "ctrl-alt-m");
        assert!(drive(&prefs, |_, w, cx| w.has_active_dialog(cx)));
        if accept {
            keypress(&prefs, "tab");
        }
        keypress(&prefs, "enter");
        assert!(!drive(&prefs, |_, w, cx| w.has_active_dialog(cx)));
        if !accept {
            assert!(rx.try_recv().is_err());
        }
    }
    assert!(matches!(rx.recv_timeout(Duration::from_secs(2)),
        Ok(Command::Hotkey { target: (key, None), next, replace: Some((other, previous)) })
        if &*key == "host.preferences" && &*other == "music.activity@test/live"
            && previous.is_some_and(|c| c.enabled && Some(c) == next)));

    click(&prefs, 495., 124.);
    keypress(&prefs, "ctrl-alt-m");
    shot(&prefs, "shortcut-search");
    assert!(rx.try_recv().is_err());
    click(&prefs, 1036., 221.);
    shot(&prefs, "shortcut-menu");
    keypress(&prefs, "down");
    keypress(&prefs, "down");
    keypress(&prefs, "enter");
    assert!(matches!(rx.recv_timeout(Duration::from_secs(2)),
        Ok(Command::Hotkey { target: (key, _), next: Some(value), .. }) if &*key == "host.preferences" && !value.enabled));
    drive(&prefs, |p, w, cx| {
        w.resize(layout::MIN);
        p.colors = Colors::new(true, None);
        p.colors.apply(cx);
        cx.notify();
    });
    shot(&prefs, "shortcuts-compact-dark");
    // 窄窗下从同一个行尾菜单重新启用，再清除，核对宿主收到的旧值和新值。
    for enable in [true, false] {
        click(&prefs, 627., 253.);
        keypress(&prefs, "down");
        keypress(&prefs, "down");
        if !enable {
            keypress(&prefs, "down");
        }
        keypress(&prefs, "enter");
        assert!(matches!(rx.recv_timeout(Duration::from_secs(2)),
            Ok(Command::Hotkey { target: (key, Some(old)), next, replace: None })
                if &*key == "host.preferences" && old.enabled != enable
                    && next == enable.then_some(island_core::HotkeyConfig { enabled: true, ..old })));
    }
    prefs.open(Target::Settings("music".into())).unwrap();
    settle(&prefs);
    click(&prefs, 255., 106.);
    shot(&prefs, "shortcut-detail");
    let record = || {
        click(&prefs, 566., 210.);
        assert!(drive(&prefs, |p, _, _| p.shortcuts.capture.is_some()));
    };
    // 外部切换分段不会先点击其他控件，也要立即退出录制。
    record();
    prefs.open(Target::Diagnostic("music".into())).unwrap();
    settle(&prefs);
    assert!(drive(&prefs, |p, w, cx| p.shortcuts.capture.is_none()
        && p.detail.as_ref().unwrap().tab == PluginTab::Diagnostics
        && w.focused(cx).is_some_and(|f| f.is_rendered(w))));
    keypress(&prefs, "tab");
    assert!(drive(&prefs, |p, w, cx| w
        .focused(cx)
        .is_some_and(|f| f != p.focus && f.is_rendered(w))));
    // 手动切换分段时保留点击得到的焦点，方向键和 Tab 可继续操作。
    click(&prefs, 255., 106.);
    record();
    click(&prefs, 375., 106.);
    keypress(&prefs, "left");
    assert!(drive(&prefs, |p, _, _| p.detail.as_ref().unwrap().tab
        == PluginTab::Shortcuts));
    keypress(&prefs, "tab");
    keypress(&prefs, "enter");
    assert_eq!(
        drive(&prefs, |p, _, _| p.page),
        super::panel::Page::Shortcuts
    );
    shot(&prefs, "shortcuts-all-compact-dark");
    prefs.shutdown().unwrap();
}

#[test]
#[ignore = "私有桌面核对开发者分段和关于直达"]
fn about_developers() {
    let (prefs, _rx) = window(Target::About);
    shot(&prefs, "overview");
    // 模拟上次请求失败，截图和分段切换不依赖外部网络。
    drive(&prefs, |p, _, _| p.developers.failed = true);
    click(&prefs, 1010., 48.);
    assert!(drive(&prefs, |p, _, _| p.developers.active));
    shot(&prefs, "developers-offline");
    keypress(&prefs, "left");
    assert!(!drive(&prefs, |p, _, _| p.developers.active));
    keypress(&prefs, "right");
    assert!(drive(&prefs, |p, _, _| p.developers.active));
    compact_dark(&prefs);
    shot(&prefs, "developers-offline-compact-dark");
    prefs.open(Target::About).unwrap();
    settle(&prefs);
    assert!(!drive(&prefs, |p, _, _| p.developers.active));
    prefs.shutdown().unwrap();
}

#[test]
#[ignore = "私有桌面检查环境配置及快捷键录制"]
fn environment() {
    use super::panel::Page;
    use island_core::DockPosition::*;
    use island_core::prefs::window::{AppUpdate, ThemeChoice, UpdateStage};
    use island_core::stage::WindowMode;

    let (prefs, rx) = window(Target::Home);
    let next = || rx.recv_timeout(Duration::from_secs(2));
    click(&prefs, 80., 92.);
    click(&prefs, 950., 317.);
    thread::sleep(Duration::from_millis(200));
    shot(&prefs, "environment-monitor-open");
    for _ in 0..3 {
        keypress(&prefs, "down");
    }
    keypress(&prefs, "enter");
    assert!(matches!(
        next(),
        Ok(Command::Monitor(island_core::MonitorPolicy::Monitor(
            0x1111_1111
        )))
    ));
    shot(&prefs, "environment-monitor-primary");
    click(&prefs, 950., 317.);
    keypress(&prefs, "down");
    keypress(&prefs, "enter");
    assert!(matches!(
        next(),
        Ok(Command::Monitor(island_core::MonitorPolicy::Monitor(
            0x2222_2222
        )))
    ));
    shot(&prefs, "environment-monitor");
    let full_monitors = drive(&prefs, |p, _, cx| {
        let env = &mut Arc::make_mut(&mut p.snapshot).environment;
        let saved = env.monitors.clone();
        env.monitors = env.monitors[..1].into();
        cx.notify();
        saved
    });
    shot(&prefs, "environment-monitor-disconnected");
    drive(&prefs, move |p, _, cx| {
        Arc::make_mut(&mut p.snapshot).environment.monitors = full_monitors;
        cx.notify();
    });
    settle(&prefs);
    click(&prefs, 950., 317.);
    for _ in 0..4 {
        keypress(&prefs, "up");
    }
    keypress(&prefs, "enter");
    assert!(matches!(
        next(),
        Ok(Command::Monitor(island_core::MonitorPolicy::Cursor))
    ));
    let edge = island_core::DockEdge::Right;
    for (pos, name) in [
        (Custom { edge, offset: 3500 }, "environment-custom"),
        (TaskbarRight, "environment-taskbar"),
        (Free { x: 3500, y: 6200 }, "environment-free"),
    ] {
        drive(&prefs, move |p, _, cx| {
            Arc::make_mut(&mut p.snapshot).environment.dock_position = pos;
            cx.notify();
        });
        shot(&prefs, name);
    }
    click(&prefs, 388., 391.);
    let position = || match next() {
        Ok(Command::DockPosition(pos)) => pos,
        _ => panic!("未收到停靠区位置"),
    };
    assert_eq!(position(), BottomRight);
    shot(&prefs, "environment");
    keypress(&prefs, "right");
    assert!(rx.try_recv().is_err());
    for (key, expected) in [
        ("up", RightCenter),
        ("up", TopRight),
        ("left", TopCenter),
        ("left", TopLeft),
        ("down", LeftCenter),
        ("down", BottomLeft),
        ("right", BottomCenter),
    ] {
        keypress(&prefs, key);
        assert_eq!(position(), expected);
    }
    click(&prefs, 1030., 376.);
    keypress(&prefs, "down");
    keypress(&prefs, "enter");
    assert!(matches!(next(), Ok(Command::Scale(scale)) if scale.percent() == Some(75)));
    click(&prefs, 1030., 437.);
    for _ in 0..6 {
        keypress(&prefs, "down");
    }
    keypress(&prefs, "enter");
    assert!(matches!(next(), Ok(Command::MinimalThreshold(t)) if t.percent() == Some(30)));
    click(&prefs, 950., 577.);
    shot(&prefs, "environment-themes");
    keypress(&prefs, "down");
    keypress(&prefs, "down");
    keypress(&prefs, "enter");
    assert!(matches!(next(), Ok(Command::Theme(ThemeChoice::Plugin(id))) if &*id == "clock"));
    click(&prefs, 1030., 642.);
    assert!(matches!(next(), Ok(Command::ExpandOnHover(true))));
    shot(&prefs, "environment-hover");
    drive(&prefs, |p, _, cx| {
        p.scroll.set_offset(point(px(0.), px(-433.)));
        cx.notify();
    });
    settle(&prefs);
    click(&prefs, 1030., 391.);
    assert!(matches!(next(), Ok(Command::AutoHideDock(true))));
    click(&prefs, 900., 391.);
    for _ in 0..3 {
        keypress(&prefs, "up");
    }
    keypress(&prefs, "enter");
    assert!(matches!(next(), Ok(Command::AutoHideDelay(delay)) if delay.seconds() == 0));
    for enabled in [false, true] {
        click(&prefs, 1030., 455.);
        assert!(
            matches!(next(), Ok(Command::KeepVisibleDuringActivity(value)) if value == enabled)
        );
    }
    drive(&prefs, |p, _, cx| {
        // 自动隐藏展开后再滚过一行，让全屏与最大化开关回到原点击位置。
        p.scroll.set_offset(point(px(0.), px(-498.)));
        cx.notify();
    });
    settle(&prefs);
    click(&prefs, 1030., 521.);
    assert!(matches!(
        next(),
        Ok(Command::WindowHide(WindowMode::Maximized, true))
    ));
    for (mode, name) in [
        (WindowMode::Fullscreen, "player.exe"),
        (WindowMode::Maximized, "browser.exe"),
        (WindowMode::Maximized, "editor.exe"),
    ] {
        receipt(&prefs, move |p, cx| {
            p.post(Command::AllowApp(mode, name.into(), true), cx)
        });
        assert!(matches!(next(), Ok(Command::AllowApp(m, app, true)) if m == mode && app == name));
    }
    shot(&prefs, "environment-allowlists");
    click(&prefs, 469., 618.);
    assert!(
        matches!(next(), Ok(Command::AllowApp(WindowMode::Maximized, name, false)) if name == "editor.exe")
    );
    click(&prefs, 1030., 461.);
    assert!(matches!(
        next(),
        Ok(Command::WindowHide(WindowMode::Fullscreen, false))
    ));
    drive(&prefs, |p, _, cx| {
        p.scroll.set_offset(point(px(0.), px(-10000.)));
        cx.notify();
    });
    settle(&prefs);
    shot(&prefs, "startup");
    click(&prefs, 80., 224.);
    shot(&prefs, "shortcuts");
    assert_eq!(drive(&prefs, |p, _, _| p.page), Page::Shortcuts);
    click(&prefs, 958., 214.);
    keypress(&prefs, "ctrl-f12");
    assert!(rx.try_recv().is_err());
    thread::sleep(Duration::from_millis(350));
    shot(&prefs, "recording");
    keypress(&prefs, "escape");
    keypress(&prefs, "ctrl-alt-k");
    assert!(rx.try_recv().is_err());
    click(&prefs, 958., 214.);
    keypress(&prefs, "ctrl-alt-k");
    assert!(
        matches!(next(), Ok(Command::Hotkey { target: (key, None), next: Some(config), .. }) if key.as_ref() == "host.preferences" && config.binding == "Ctrl+Alt+K".parse().unwrap())
    );
    prefs.open(Target::About).unwrap();
    shot(&prefs, "about");
    assert_eq!(drive(&prefs, |p, _, _| p.page), Page::About);
    drive(&prefs, |_, w, _| w.resize(layout::MIN));
    shot(&prefs, "about-compact");
    click(&prefs, 590., 115.);
    assert!(matches!(next(), Ok(Command::CheckUpdate)));
    drive(&prefs, |p, _, cx| {
        p.colors = Colors::new(true, None);
        p.colors.apply(cx);
        cx.notify();
    });
    shot(&prefs, "about-update-dark");
    let second_click = |x, y| {
        let mut events = [down(x, y), up(x, y)];
        if let [PlatformInput::MouseDown(d), PlatformInput::MouseUp(u)] = &mut events {
            d.click_count = 2;
            u.click_count = 2;
        }
        mouse(&prefs, events);
        assert!(rx.try_recv().is_err());
    };
    click(&prefs, 590., 115.);
    assert!(
        matches!(next(), Ok(Command::DownloadUpdate(installer)) if installer.version == "1.2.3")
    );
    shot(&prefs, "about-downloading");
    second_click(590., 115.);
    click(&prefs, 30., 36.);
    shot(&prefs, "environment-compact-dark");
    drive(&prefs, |p, _, cx| {
        p.scroll.set_offset(point(px(0.), px(-435.)));
        cx.notify();
    });
    shot(&prefs, "allowlists-compact-dark");
    assert!(drive(&prefs, |p, _, _| !p.installing()
        && p.page == Page::Environment));
    click(&prefs, 30., 444.);
    click(&prefs, 590., 115.);
    assert!(matches!(next(), Ok(Command::CancelDownload(7))));
    click(&prefs, 590., 115.);
    assert!(matches!(next(), Ok(Command::DownloadUpdate(_))));
    drive(&prefs, |p, _, cx| {
        let AppUpdate::Available(_, _, stage) =
            &mut Arc::make_mut(&mut p.snapshot).environment.update
        else {
            panic!("下载尚未开始");
        };
        *stage = UpdateStage::Ready;
        cx.notify();
    });
    shot(&prefs, "about-ready-compact");
    drive(&prefs, |_, w, _| w.resize(gpui::size(px(1100.), px(740.))));
    shot(&prefs, "about-ready");
    click(&prefs, 875., 164.);
    assert!(matches!(next(), Ok(Command::UpdateOnExit(_, true))));
    assert!(!drive(&prefs, |p, _, _| p.installing()));
    shot(&prefs, "about-scheduled");
    click(&prefs, 875., 164.);
    assert!(matches!(next(), Ok(Command::UpdateOnExit(_, false))));
    second_click(875., 164.);
    click(&prefs, 875., 164.);
    assert!(matches!(next(), Ok(Command::UpdateOnExit(_, true))));
    click(&prefs, 985., 164.);
    assert!(matches!(
        next(),
        Ok(Command::InstallUpdate(installer)) if installer.version == "1.2.3"
    ));
    prefs.open(Target::Diagnostic("clock".into())).unwrap();
    click(&prefs, 30., 222.);
    shot(&prefs, "about-installing");
    assert!(drive(&prefs, |p, _, _| p.installing()
        && p.page == Page::About
        && p.detail.is_none()));
    let paths = vec![PathBuf::from(r"C:\测试 目录\升级期间.island")];
    prefs.open(Target::Import(paths.clone())).unwrap();
    settle(&prefs);
    assert!(rx.try_recv().is_err());
    drive(&prefs, |p, w, cx| {
        Arc::make_mut(&mut p.snapshot).environment.update = AppUpdate::Failed("已取消".into());
        p.refresh(None, w, cx);
    });
    assert!(matches!(next(), Ok(Command::Store(Action::Import(p))) if p == paths));
    prefs.shutdown().unwrap();
}

pub(super) struct Sample {
    input: Entity<InputState>,
    selected: usize,
    enabled: bool,
    policy: usize,
    pub form: bool,
}

impl Sample {
    pub fn render(&self, panel: &Panel, cx: &Context<Panel>) -> Div {
        let c = panel.colors;
        let weak = cx.weak_entity();
        let select = selector(
            key("tabs"),
            vec!["已安装 5".into(), "发现".into(), "可更新 2".into()],
            self.selected,
            move |index, _, cx| {
                weak.update(cx, |p, cx| {
                    p.sample.as_mut().unwrap().selected = index;
                    cx.notify();
                })
                .unwrap();
            },
        );
        let policy = combo(
            key("policy"),
            "目标显示器",
            vec!["主显示器".into(), "跟随指针".into(), "跟随前台窗口".into()],
            self.policy,
            false,
            {
                let weak = cx.weak_entity();
                move |i, _, cx| {
                    weak.update(cx, |p, cx| {
                        p.sample.as_mut().unwrap().policy = i;
                        cx.notify();
                    })
                    .unwrap();
                }
            },
        );
        let switch = toggle(
            "enabled",
            "自动隐藏停靠区",
            self.enabled,
            false,
            cx.listener(|panel, &enabled, _, cx| {
                panel.sample.as_mut().unwrap().enabled = enabled;
                cx.notify();
            }),
        );
        let symbol = island_core::prefs::PluginIcon::parse("Timer");
        column()
            .gap(px(22.))
            .child(title("组件"))
            .child(
                row()
                    .justify_between()
                    .child(div().w(px(350.)).child(select))
                    .child(search_box(&self.input, "搜索插件")),
            )
            .child(section(
                "显示",
                group(c)
                    .child(setting(c, "目标显示器", None, policy))
                    .child(divider(c))
                    .child(setting(
                        c,
                        "自动隐藏停靠区",
                        Some(super::environment::AUTO_HIDE_HINT),
                        switch,
                    ))
                    .child(divider(c))
                    .child(setting(
                        c,
                        "登录时启动",
                        None,
                        toggle("startup", "登录时启动", false, true, |_, _, _| {}),
                    )),
            ))
            .child(
                row()
                    .child(button("accept", "安装").primary())
                    .child(button("remove", "卸载").danger().outline())
                    .child(button("disabled", "检查更新").disabled(true))
                    .child(icon_button("refresh", "\u{e72c}", "刷新列表")),
            )
            .child(
                info_bar(c, Severity::Warning, "测试源暂时无法连接，其他源仍可使用。")
                    .child(button("retry", "重试")),
            )
            .child(
                info_bar(c, Severity::Error, "配置文件有语法错误。")
                    .child(button("repair", "修复配置")),
            )
            .child(
                row()
                    .child(tile_icon(c, "timer", symbol.as_ref(), None, tile::ICON))
                    .child(
                        column()
                            .gap_0()
                            .flex_1()
                            .child(heading("计时器"))
                            .child(version(c, Some("0.1.0"), "1.2.0")),
                    )
                    .child(notice(c, "已移除测试源")),
            )
    }
}

#[test]
#[ignore = "私有桌面检查真实控件、焦点与对话框"]
fn controls() {
    let (tx, rx) = mpsc::channel();
    let prefs = Preferences::new(move || {
        let mut snapshot = data::catalog();
        snapshot.detail = Some("timer".into());
        Box::new(Fixture(snapshot, tx.clone(), Arc::default()))
    });
    prefs.open(Target::Home).unwrap();
    drive(&prefs, |p, w, cx| {
        w.resize(gpui::size(px(1100.), px(740.)));
        p.sample = Some(Sample {
            input: cx.new(|cx| InputState::new(w, cx).placeholder("搜索插件")),
            selected: 1,
            enabled: true,
            policy: 0,
            form: false,
        });
    });
    for (name, dark) in [("controls-dark", true), ("controls-light", false)] {
        drive(&prefs, move |p, _, cx| {
            p.colors = Colors::new(dark, None);
            p.colors.apply(cx);
            cx.notify();
        });
        shot(&prefs, name);
    }
    click(&prefs, 284., 104.);
    assert_eq!(
        drive(&prefs, |p, _, _| p.sample.as_ref().unwrap().selected),
        0
    );
    keypress(&prefs, "right");
    assert_eq!(
        drive(&prefs, |p, _, _| p.sample.as_ref().unwrap().selected),
        1
    );
    click(&prefs, 1032., 266.);
    assert!(!drive(&prefs, |p, _, _| p.sample.as_ref().unwrap().enabled));
    click(&prefs, 950., 204.);
    keypress(&prefs, "down");
    keypress(&prefs, "enter");
    assert_eq!(
        drive(&prefs, |p, _, _| p.sample.as_ref().unwrap().policy),
        1
    );
    drive(&prefs, |p, w, cx| {
        p.confirm(
            "移除测试源？".into(),
            "已安装的插件会保留。".into(),
            "移除",
            Command::Resume,
            w,
            cx,
        )
    });
    settle(&prefs);
    assert!(drive(&prefs, |_, w, cx| w.has_active_dialog(cx)));
    thread::sleep(Duration::from_millis(300));
    shot(&prefs, "confirm");
    keypress(&prefs, "escape");
    assert!(!drive(&prefs, |_, w, cx| w.has_active_dialog(cx)));
    drive(&prefs, |p, _, cx| {
        p.sample.as_mut().unwrap().form = true;
        cx.notify();
    });
    thread::sleep(Duration::from_millis(350));
    shot(&prefs, "controls-form");
    idle(&prefs);
    prefs.shutdown().unwrap();
    assert!(rx.try_recv().is_err(), "取消不能发出命令");
}

#[test]
#[ignore = "真实窗口检查分组、示例、窄窗及插件设置"]
fn appearance_gallery() {
    use super::panel::Page;
    let (tx, _rx) = mpsc::channel();
    let mut prefs =
        Preferences::new(move || Box::new(Fixture(data::catalog(), tx.clone(), Arc::default())));
    prefs.interactive = true;
    prefs.open(Target::Home).unwrap();
    drive(&prefs, |_, w, _| w.resize(layout::DEFAULT));
    assert_eq!(drive(&prefs, |p, _, _| p.page), Page::Environment);
    shot(&prefs, "appearance");
    click(&prefs, 1010., 200.);
    assert!(drive(&prefs, |p, _, _| p.home_preview.is_some()));
    thread::sleep(Duration::from_millis(450));
    assert!(drive(&prefs, |p, _, _| p
        .home_preview
        .as_ref()
        .is_some_and(|id| matches!(
            p.snapshot.previews.get(id),
            Some(Ok(_))
        ))));
    shot(&prefs, "expanded");
    click(&prefs, 80., 136.);
    assert_eq!(drive(&prefs, |p, _, _| p.page), Page::Overview);
    shot(&prefs, "dock");
    click(&prefs, 80., 92.);
    assert_eq!(drive(&prefs, |p, _, _| p.page), Page::Environment);
    drive(&prefs, |p, w, cx| {
        p.colors = Colors::new(true, None);
        p.colors.apply(cx);
        w.resize(layout::MIN);
        cx.notify();
    });
    shot(&prefs, "compact");
    drive(&prefs, |p, w, cx| {
        p.colors = Colors::new(false, None);
        p.colors.apply(cx);
        w.resize(layout::DEFAULT);
        p.go_settings("clock".into(), None, w, cx);
    });
    settle(&prefs);
    thread::sleep(Duration::from_millis(350));
    assert!(drive(&prefs, |p, _, _| p
        .detail
        .as_ref()
        .is_some_and(|d| &*d.id == "clock")));
    shot(&prefs, "clock");
    click(&prefs, 85., 290.);
    store_receipt(&prefs);
    assert_eq!(drive(&prefs, |p, _, _| p.page), Page::Store);
    shot(&prefs, "store");
    click(&prefs, 85., 334.);
    assert_eq!(drive(&prefs, |p, _, _| p.page), Page::Plugins);
    shot(&prefs, "installed");
    click(&prefs, 396., 102.);
    shot(&prefs, "updates");
}

#[test]
#[ignore = "手动预览：仅使用内存示例，关闭窗口后退出"]
fn interactive_preview() {
    let (tx, _rx) = mpsc::channel();
    let mut prefs =
        Preferences::new(move || Box::new(Fixture(data::catalog(), tx.clone(), Arc::default())));
    prefs.interactive = true;
    prefs.open(Target::Home).unwrap();
    settle(&prefs);
    if std::env::var_os("ISLAND_PREFS_SHOTS").is_some() {
        shot(&prefs, "interactive");
    }
    // 关窗时工作线程也要锁住状态，先释放锁再等待退出。
    let worker = prefs.state.lock().unwrap().worker.take();
    if let Some(worker) = worker {
        worker.join().unwrap();
    }
}
