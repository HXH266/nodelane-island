mod editor;
mod transient;

#[cfg(any(test, debug_assertions, feature = "dev-tools"))]
use crate::probe::{self, Sample};
use crate::{
    DisplayCounts, Error, HotkeyStatus, InputSender, Options, Stats, foreground, hook,
    keyboard::{self, Hotkeys, KeyboardFocus, Registration},
    mailbox::{self, Message},
    monitor,
    native::*,
    region::InputRegion,
    render::{Renderer, TextLayouts, device_loss},
    taskbar, top_bar,
};
use island_core::{
    IslandScale, MonitorPolicy, Stage,
    activity::{ActivityId, HostCommand, TransientStart},
    arbiter::Owner,
    geometry::Point,
    hotkey::Bindings,
    prefs::window::Target as PreferencesTarget,
    scene::{Anchor, BlobId, Frame},
    stage::{Gesture, HidePolicy, Input, MenuAction, NavigationKey, StageEvent},
};
use std::{
    os::windows::io::{AsRawHandle, OwnedHandle},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            Dxgi::*,
            Gdi::{ClientToScreen, HMONITOR},
        },
        System::{
            SystemInformation::GetTickCount64,
            SystemServices::{MK_LBUTTON, MK_MBUTTON, MK_RBUTTON, MK_XBUTTON1, MK_XBUTTON2},
            Threading::INFINITE,
        },
        UI::{Controls::WM_MOUSELEAVE, Input::KeyboardAndMouse::*, Shell, WindowsAndMessaging::*},
    },
    core::w,
};

pub(crate) const CANCEL_PRESS: u32 = WM_APP + 4;
const WINDOW_BATCH: usize = 64;
const MOUSE_BUTTONS: usize =
    (MK_LBUTTON.0 | MK_RBUTTON.0 | MK_MBUTTON.0 | MK_XBUTTON1.0 | MK_XBUTTON2.0) as usize;

fn input_time(msg: &MSG, start: Instant) -> Duration {
    if !matches!(
        msg.message,
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP
    ) {
        return start.elapsed();
    }
    // 按下和松手都可能积压。MSG.time 只保留开机毫秒数低 32 位，按回绕差扣除排队时间。
    // 两个时钟要在同一系统刻度采样，避免线程在两次读取之间被抢占而多扣排队时间。
    // SAFETY: GetTickCount64 只读取系统运行时间，无参数和线程限制。
    let tick = || unsafe { GetTickCount64() as u32 };
    let mut before = tick();
    loop {
        let now = start.elapsed();
        let after = tick();
        if before == after {
            return now.saturating_sub(Duration::from_millis(after.wrapping_sub(msg.time).into()));
        }
        before = after;
    }
}

fn cursor_position() -> Option<POINT> {
    #[cfg(test)]
    if let Some(sample) = tests::cursor_override() {
        return sample;
    }
    let mut point = POINT::default();
    // SAFETY: USER32 writes a screen point when this thread can read the input desktop.
    unsafe { GetCursorPos(&mut point) }.ok().map(|()| point)
}

fn dropped_target(drop: Shell::HDROP) -> Option<PreferencesTarget> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};

    if drop.is_invalid() {
        return None;
    }
    let mut buffer = Vec::new();
    // SAFETY: WM_DROPFILES 移交 HDROP。按不含 NUL 的长度读取，路径迭代结束后只释放一次。
    unsafe {
        let paths = (0..Shell::DragQueryFileW(drop, u32::MAX, None)).filter_map(|i| {
            let len = Shell::DragQueryFileW(drop, i, None);
            buffer.resize(len as usize + 1, 0);
            (len != 0 && Shell::DragQueryFileW(drop, i, Some(&mut buffer)) == len)
                .then(|| OsString::from_wide(&buffer[..len as usize]))
        });
        let target = crate::preferences::dropped_packages(paths);
        Shell::DragFinish(drop);
        target
    }
}

// 窗口满批和试绘结束时只让未处理的新操作先行。保留原消息，由消息泵按顺序交给原窗口。
fn pending_gesture(hook: Option<&hook::OutsideHook>) -> bool {
    let peek = |kind| {
        let mut msg = MSG::default();
        // SAFETY: 只查看本线程指定种类的消息，不移除或分发它。
        unsafe { PeekMessageW(&mut msg, None, kind, kind, PM_NOREMOVE) }
            .as_bool()
            .then_some(msg)
    };
    [WM_HOTKEY, WM_LBUTTONDOWN, WM_RBUTTONDOWN, WM_MOUSEWHEEL]
        .into_iter()
        .any(|kind| peek(kind).is_some())
        || hook.is_some_and(|h| {
            peek(hook::DOWN).is_some_and(|msg| h.take_down(&msg).is_some())
                || peek(hook::MENU_KEY)
                    .is_some_and(|msg| h.take_menu_key(&msg) == Some((VK_ESCAPE, false)))
        })
}

struct App {
    transient: Option<Box<transient::Transient>>,
    foreground: Option<foreground::Watcher>,
    hook: Option<hook::OutsideHook>,
    menu_keys: hook::MenuKeys,
    failed_hook: Option<(Option<hook::KeyScope>, Vec<Owner>)>,
    hotkeys: Option<Hotkeys<Registration>>,
    command_pointer: Option<POINT>,
    editor: Option<editor::Editor>,
    keyboard_focus: Option<KeyboardFocus>,
    /// 同一次指针按下结束编辑时，等松手后再归还前台与焦点；提前归还会让
    /// 系统发送 WM_CANCELMODE，撤销这次刚按下的按钮手势。
    return_focus_after_press: bool,
    tracker: monitor::Tracker,
    renderer: Option<Renderer>,
    backdrop: bool,
    _power: Option<DisplayPower>,
    display_on: Option<bool>,
    render_window: Window,
    input_window: Window,
    target: HMONITOR,
    scale: IslandScale,
    system_scale: f32,
    display: Display,
    desktop: Option<Desktop>,
    taskbar: Option<taskbar::Watcher>,
    appearance_changed: Option<mpsc::SyncSender<()>>,
    gaps: Vec<taskbar::Gaps>,
    monitor_point: Arc<Mutex<(i32, i32)>>,
    inputs: Vec<Message>,
    region: InputRegion,
    stage: Stage<TextLayouts>,
    layouts: TextLayouts,
    #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
    test: bool,
    windows_visible: bool,
    redraw: bool,
    captured: Option<Gesture>,
    tracking_leave: bool,
    #[cfg(test)]
    cursor_checked: Duration,
    stats: Stats,
    burst: Option<(usize, u32)>,
    displayed: Option<(u32, u32)>,
}

impl App {
    // 正式构建没有模拟输入模式，所有输入判断都走真实桌面路径。
    fn testing(&self) -> bool {
        std::cfg_select! {
            any(test, debug_assertions, feature = "dev-tools") => self.test,
            _ => false,
        }
    }

    fn new(test: bool) -> Result<Self, Error> {
        let target = primary_monitor();
        let mut app = Self::on_monitor(test, target, IslandScale::default())?;
        // SAFETY: 只给本线程的常驻输入窗注册拖放，由现有 HRGN 排除透明区域和胶囊间隙。
        unsafe { Shell::DragAcceptFiles(app.input_window.0, true) };
        app._power = Some(DisplayPower::subscribe(app.render_window.0)?);
        app.inputs.reserve(mailbox::CAPACITY);
        Ok(app)
    }

    fn on_monitor(test: bool, target: HMONITOR, scale: IslandScale) -> Result<Self, Error> {
        let system = Display::on(target)?;
        let display = system.for_island(scale);
        let render_window = Window::new(
            w!("NodeLane Island"),
            WS_EX_LAYERED | WS_EX_TRANSPARENT,
            display.rect,
        )?;
        let input_window = Window::new(
            w!("NodeLane Island input"),
            WINDOW_EX_STYLE(0),
            display.work,
        )?;
        // Cached text can retain selection content and device-specific Direct2D brushes.
        let layouts = TextLayouts::new()?;
        let mut stage = Stage::new(
            display.viewport(),
            !test && reduced_motion()?,
            layouts.clone(),
        );
        stage.set_position_displays([(
            display.viewport().monitor,
            display.origin(),
            display.scale,
        )]);
        Ok(Self {
            transient: None,
            foreground: None,
            hook: None,
            menu_keys: hook::MenuKeys::default(),
            failed_hook: None,
            hotkeys: None,
            command_pointer: None,
            editor: None,
            keyboard_focus: None,
            return_focus_after_press: false,
            tracker: monitor::Tracker::default(),
            renderer: None,
            backdrop: false,
            _power: None,
            display_on: None,
            render_window,
            input_window,
            target,
            scale,
            system_scale: system.scale,
            display,
            desktop: None,
            taskbar: None,
            appearance_changed: None,
            gaps: Vec::new(),
            monitor_point: Arc::new(Mutex::new((display.work.left, display.work.top))),
            inputs: Vec::new(),
            region: InputRegion::default(),
            stage,
            layouts,
            #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
            test,
            windows_visible: false,
            redraw: true,
            captured: None,
            tracking_leave: false,
            #[cfg(test)]
            cursor_checked: Duration::ZERO,
            stats: Stats::default(),
            burst: None,
            displayed: None,
        })
    }

    fn set_scale(&mut self, scale: IslandScale, now: Duration) -> Result<(), Error> {
        if let Some(t) = &mut self.transient
            && let Err(error) = t.window.set_scale(scale, now)
        {
            self.transient_failed(error, now);
        }
        self.scale = scale;
        let mut system = self.display;
        system.scale = self.system_scale;
        self.apply_display(self.target, system, now)
    }

    fn apply_display(
        &mut self,
        target: HMONITOR,
        system: Display,
        now: Duration,
    ) -> Result<(), Error> {
        let desktop = if self.desktop.is_some() {
            // HMONITOR 可能在采样与枚举之间失效。保留完整旧布局，等下一次系统通知重采样。
            match Desktop::load(target, system.for_island(self.scale), self.scale) {
                Ok(layout) => Some(layout),
                Err(error) => {
                    tracing::warn!(%error, "display transition deferred");
                    return Ok(());
                }
            }
        } else {
            None
        };
        self.apply_layout(target, system, desktop, now)
    }

    fn apply_layout(
        &mut self,
        target: HMONITOR,
        system: Display,
        replacement: Option<Desktop>,
        now: Duration,
    ) -> Result<(), Error> {
        // 即使固定比例下画面没变，恢复跟随时也要用该屏最新的系统 DPI。
        self.system_scale = system.scale;
        let display = system.for_island(self.scale);
        let moved = target != self.target;
        let old = self.display;
        let desktop = replacement.as_ref().or(self.desktop.as_ref());
        let layout_changed = replacement.is_some() && self.desktop.as_ref() != desktop;
        if !moved && old == display && !layout_changed {
            return Ok(());
        }
        // 换屏或缩放都切换了 DIP 坐标系。先在原工作区结束拖动，避免旧抓取偏移改变停放位置。
        let rebase = moved
            || old.scale != display.scale
            || layout_changed
                && self
                    .desktop
                    .as_ref()
                    .zip(desktop)
                    .is_none_or(|(old, new)| !old.same_coordinates(new));
        let rect = desktop.map_or(display.rect, |d| d.rect);
        let local = desktop.is_none();
        if rebase && self.captured.is_some() {
            self.release_capture()?;
        }
        let (old_rect, _) = self.window_bounds();
        // 仅 Dock 换屏时不移动窗口或清空合成树，避免其他屏的停放内容闪烁。
        if (old_rect != rect || moved && local)
            && let Some(renderer) = &mut self.renderer
        {
            self.redraw = true;
            if let Err(error) = renderer.detach_visuals() {
                tracing::warn!(%error, "rebuilding composition after a monitor change");
                self.discard_renderer();
            }
        }
        if old_rect != rect {
            self.render_window.position(rect)?;
        }
        if local
            && old.scale != display.scale
            && let Some(renderer) = &mut self.renderer
        {
            renderer.set_scale(display.scale);
        }
        self.target = target;
        self.display = display;
        if replacement.is_some() {
            self.desktop = replacement;
        }
        *self.monitor_point.lock().unwrap_or_else(|e| e.into_inner()) =
            (display.work.left, display.work.top);
        let bars = if let Some(d) = &self.desktop {
            self.stage.set_position_displays(d.position_displays());
            if rebase {
                self.stage.set_desktop(d.dock(display), d.monitors(), now);
            } else {
                self.stage
                    .resize_desktop(d.dock(display), d.monitors(), now);
            }
            self.sync_taskbars(now);
            Some(self.sync_top_bars(now))
        } else {
            self.stage.set_position_displays([(
                display.viewport().monitor,
                display.origin(),
                display.scale,
            )]);
            if rebase {
                self.stage.move_to_monitor(display.viewport(), now);
            } else {
                self.stage.handle(Input::Viewport(display.viewport()), now);
            }
            None
        };
        self.burst = None;
        self.displayed = None;
        if layout_changed || rebase || old.rect != display.rect || old.work != display.work {
            self.region = InputRegion::default();
            self.redraw = true;
            self.sample_foreground_with(now, None, bars.as_deref());
            self.update_region()?;
            self.sync_cursor(now)?;
        }
        Ok(())
    }

    fn window_bounds(&self) -> (RECT, RECT) {
        self.desktop
            .as_ref()
            .map_or((self.display.rect, self.display.work), |d| {
                (d.rect, d.input)
            })
    }

    fn sync_taskbars(&mut self, now: Duration) {
        if let Some(d) = &self.desktop {
            // 静止时 Stage 的时钟停在上次输入，退回工作区的 3 秒应从本次空隙变化算起。
            self.stage.expire(now);
            self.stage
                .set_taskbars(self.gaps.iter().filter_map(|bar| d.taskbar(bar)).collect());
            // 重排通知可能先于新边界到达；Explorer 重建也可能只换 HWND 而不产生新帧。
            self.sync_taskbar_order(true);
        }
    }

    fn sync_top_bars(&mut self, now: Duration) -> Vec<(HWND, RECT)> {
        let (Some(d), Some(watcher)) = (&self.desktop, &self.foreground) else {
            return Vec::new();
        };
        let bars = top_bar::windows(d);
        watcher.record_top_bar(bars.first().map(|&(hwnd, _)| hwnd));
        self.stage.expire(now);
        self.stage
            .set_top_bars(d.top_bars(bars.iter().map(|&(_, r)| r)));
        bars
    }

    fn point(&self, screen: POINT) -> Point {
        self.desktop
            .as_ref()
            .map_or_else(|| self.display.point(screen), |d| d.point(screen))
    }

    fn apply_screenshot_hide(&self, hide: bool) -> bool {
        // 正文编辑框是输入窗的子窗口。Windows 只能在顶层窗口设置捕获限制，两个窗口须同步切换。
        let mut applied = true;
        for window in self
            .surfaces()
            .flat_map(|w| [&w.render_window, &w.input_window])
        {
            if let Err(error) = window.exclude_from_capture(hide) {
                applied = false;
                tracing::warn!(%error, "screenshot exclusion failed");
            }
        }
        applied
    }

    fn sync_backdrop(&mut self) {
        // 新色板主题关闭透明效果或进入高对比度后释放桌面取样，材质仍可绘制实色。
        let requested = self.stage.theme().is_some_and(|t| {
            t.backdrop
                && t.shader.is_some()
                && (t.palette.is_none() || !(t.high_contrast || t.reduce_transparency))
        });
        if self.backdrop != requested {
            self.set_backdrop(requested);
        }
    }

    fn set_backdrop(&mut self, requested: bool) {
        // 诊断模式会回读最终合成结果。任何一个顶层窗无法排除时，所有簇一起退回无桌面材质。
        let requested = requested && !self.testing();
        let hide = self.stage.hide_policy().screenshot;
        let excluded = self.apply_screenshot_hide(hide || requested);
        if requested && !excluded && !hide {
            self.apply_screenshot_hide(false);
        }
        self.backdrop = requested && excluded;
        if let Some(t) = &mut self.transient {
            t.window.backdrop = self.backdrop;
        }
        if !self.backdrop {
            self.reset_backdrop();
        }
    }

    fn reset_backdrop(&mut self) {
        let reset = |w: &mut Self| {
            if let Some(renderer) = &mut w.renderer {
                renderer.begin_backdrop(None, Duration::ZERO);
                w.redraw = true;
            }
        };
        reset(self);
        if let Some(t) = &mut self.transient {
            reset(&mut t.window);
        }
    }

    fn sample_foreground(&mut self, now: Duration, update: Option<HidePolicy>) {
        self.sample_foreground_with(now, update, None);
    }

    fn sample_foreground_with(
        &mut self,
        now: Duration,
        update: Option<HidePolicy>,
        bars: Option<&[(HWND, RECT)]>,
    ) {
        let policy = update.as_ref().unwrap_or_else(|| self.stage.hide_policy());
        let (changed, ordinary, check_bars) = self
            .foreground
            .as_mut()
            .map(|watcher| watcher.sample(self.display.rect, policy, update.is_some()))
            .unwrap_or_default();
        if let Some(policy) = update {
            // 名单编辑不一定伴随窗口事件，按新名单重采样后一次提交。
            self.stage.handle(Input::HidePolicy(policy, changed), now);
        } else if let Some(context) = changed {
            self.stage.handle(Input::Foreground(context), now);
        }
        self.check_transient_visibility(now);
        if let Some(hwnd) = ordinary {
            self.restore_topmost(hwnd);
        }
        if check_bars {
            self.raise_above_top_bars(bars);
        }
    }

    fn visible_windows(&self) -> impl Iterator<Item = &Window> {
        self.surfaces()
            .filter(|w| w.windows_visible && !w.stage.concealed())
            .flat_map(|w| [&w.render_window, &w.input_window])
            // SAFETY: 临时岛退场时输入窗已隐藏，两个 HWND 仍由 UI 线程持有。
            .filter(|w| unsafe { IsWindowVisible(w.0) }.as_bool())
    }

    fn place_windows_after(&self, after: HWND) {
        // 固定同一插入点，依次放回绘制窗、输入窗和临时岛，后放的在前。
        for window in self.visible_windows() {
            if let Err(error) =
                window.place_after(after, SWP_NOREDRAW | SWP_NOSENDCHANGING | SWP_NOOWNERZORDER)
            {
                tracing::warn!(%error, "restoring Island window order failed");
            }
        }
    }

    fn sync_taskbar_order(&mut self, desktop_changed: bool) {
        let (Some(d), Some(watcher)) = (&self.desktop, &mut self.foreground) else {
            return;
        };
        let slots = self
            .stage
            .frame()
            .blobs
            .iter()
            .filter(|b| b.interactive)
            .filter_map(|b| b.taskbar_slot.map(|r| r.midpoint()));
        let visible =
            self.windows_visible && !self.stage.concealed() && slots.clone().next().is_some();
        let occupied = |gap: &taskbar::Gaps| {
            visible
                && d.taskbar(gap)
                    .is_some_and(|bar| slots.clone().any(|p| bar.bounds.contains(p.x, p.y)))
        };
        let changed = watcher.track_taskbars(
            [self.render_window.0, self.input_window.0],
            self.gaps
                .iter()
                .map(|g| if occupied(g) { g.window } else { 0 }),
        );
        if !visible || !changed && !desktop_changed {
            return;
        }
        for gap in self.gaps.iter().filter(|g| occupied(g)) {
            let tray = gap.hwnd();
            if !self.visible_windows().any(|w| w.below(tray))
                || !gap.can_reseat(self.render_window.0)
            {
                continue;
            }
            // 按 taskbar-monitor / NetSpeedTray 插到任务栏正上方，不越过菜单和其他置顶窗。
            let after = windows_above(tray)
                .find(|&h| !self.visible_windows().any(|w| w.0 == h))
                .unwrap_or(HWND_TOPMOST);
            self.place_windows_after(after);
        }
    }

    fn raise_above_top_bars(&self, prefetched: Option<&[(HWND, RECT)]>) {
        // 单元测试（App::new(true)）不挂载前台监听，隔离宿主桌面上的真实顶栏进程。
        let (Some(d), Some(_)) = (&self.desktop, &self.foreground) else {
            return;
        };
        let owned;
        let bars = match prefetched {
            Some(bars) => bars,
            None => {
                owned = top_bar::windows(d);
                &owned
            }
        };
        if !bars.is_empty()
            && self
                .visible_windows()
                .any(|w| bars.iter().any(|&(bar, _)| w.below(bar)))
            && !top_bar::is_interacting(bars)
        {
            self.place_windows_after(HWND_TOPMOST);
        }
    }

    fn restore_topmost(&self, foreground: HWND) {
        if self.visible_windows().any(|w| w.below(foreground))
            && keyboard::foreground_window() == foreground
        {
            self.place_windows_after(HWND_TOPMOST);
        }
    }

    fn requested_monitor(&mut self, current: Option<HMONITOR>) -> Option<HMONITOR> {
        let blocked = self.transient.is_some()
            || self.captured.is_some()
            || self.stage.capturing()
            || self.stage.menu_open()
            || self.stage.navigating()
            || self.stage.arbiter().decision().any_expanded();
        self.tracker.target(
            current,
            blocked,
            || {
                self.stage
                    .frame()
                    .blobs
                    .iter()
                    .any(|b| matches!(b.id, BlobId::Expanded(_) | BlobId::Anchor(Anchor::More(..))))
            },
            cursor_position,
        )
    }

    fn follow_monitor(&mut self, now: Duration) -> Result<(), Error> {
        if let Some(target) = self.requested_monitor(Some(self.target))
            && let Ok(display) = Display::on(target)
        {
            // 光标频繁跨屏时复用同一份桌面快照，避免反复枚举设备和查询接口路径。
            if self
                .desktop
                .as_ref()
                .is_some_and(|d| d.contains(display.for_island(self.scale)))
            {
                self.apply_layout(target, display, None, now)?;
            } else {
                self.apply_display(target, display, now)?;
            }
        }
        Ok(())
    }

    fn environment(&mut self, msg: &MSG, now: Duration) -> Result<(), Error> {
        if let Some(w) = &self.taskbar {
            w.refresh();
        }
        let reason = msg.wParam.0 as u32;
        if reason == WM_POWERBROADCAST && msg.lParam.0 != 0 {
            self.display_on = Some(msg.lParam.0 > 0);
        }
        if self.backdrop
            && matches!(
                reason,
                WM_DISPLAYCHANGE | WM_WTSSESSION_CHANGE | WM_POWERBROADCAST
            )
        {
            // 换桌面或熄屏可能先于下一次绘制，立即归还旧会话持有的桌面帧。
            self.reset_backdrop();
        }
        if !self.testing() {
            match reduced_motion() {
                Ok(reduced) => self.stage.handle(Input::ReducedMotion(reduced), now),
                Err(error) => tracing::warn!(%error, "animation setting temporarily unavailable"),
            }
        }
        let previous = self.target;
        let current = Display::on(previous);
        // A temporarily unavailable mode or DPI does not retire a live HMONITOR.
        let attached = current.is_ok() || monitor_attached(previous);
        if !matches!(
            self.tracker.policy(),
            MonitorPolicy::Cursor | MonitorPolicy::Foreground
        ) || matches!(
            reason,
            WM_DISPLAYCHANGE | WM_WTSSESSION_CHANGE | WM_POWERBROADCAST
        ) {
            self.tracker.request();
        }
        let next = self
            .requested_monitor(attached.then_some(previous))
            .and_then(|target| Display::on(target).ok().map(|display| (target, display)));
        let (target, display) = match next {
            Some(next) => next,
            None => (previous, current?),
        };
        self.apply_display(target, display, now)?;
        let bars = self.sync_top_bars(now);
        if previous == target {
            self.sample_foreground_with(now, None, Some(&bars));
        }
        self.raise_above_top_bars(Some(&bars));
        self.restore_positions(reason)
    }

    fn restore_positions(&self, reason: u32) -> Result<(), Error> {
        if matches!(reason, WM_MOVE | WM_DISPLAYCHANGE) {
            let (rect, _) = self.window_bounds();
            if self.render_window.rect()? != rect {
                self.render_window.position(rect)?;
            }
            // 系统可能单独挪动弹窗。即使轮廓没变也要复位，沿用窗口内已有的命中区域。
            if let Some(target) = self.region.window_rect()
                && self.input_window.rect()? != target
            {
                self.input_window.position(target)?;
            }
        }
        Ok(())
    }

    fn apply_inputs(
        &mut self,
        inputs: impl Iterator<Item = Message>,
        rx: &mailbox::InputReceiver,
        start: Instant,
    ) -> Result<bool, Error> {
        // 合并通知可能跳过中间前台。先作废旧授权，再处理本批操作或迟到的快照。
        if self
            .foreground
            .as_ref()
            .is_some_and(foreground::Watcher::take_switch)
        {
            self.stage.next_interaction();
        }
        for input in inputs {
            if rx.quitting() {
                return Ok(false);
            }
            let now = start.elapsed();
            self.check_cursor_deadline(now)?;
            match input {
                Message::Input(Input::MonitorPolicy(policy)) => {
                    if let Err(error) = self.tracker.set_policy(policy, self.render_window.0) {
                        tracing::warn!(%error, "monitor policy subscription failed");
                    }
                }
                Message::Input(Input::Scale(scale)) => self.set_scale(scale, now)?,
                Message::Input(Input::Hotkeys(config)) => {
                    self.configure_hotkeys(config, rx);
                }
                Message::Input(Input::Commands(plugin, generation, commands)) => {
                    if let Some(keys) = &mut self.hotkeys
                        && keys.commands(plugin, generation, commands)
                    {
                        let config = keys.bindings.clone();
                        self.configure_hotkeys(config, rx);
                    }
                }
                Message::Input(Input::ExpandCommand(id, generation, serial, lifetime)) => {
                    if lifetime.active() && self.allow_command(&id, generation, serial) {
                        self.open_activity(id, false, now);
                    }
                }
                Message::Input(Input::ExpandActivity(id, serial, lifetime)) => {
                    if lifetime.active() && self.stage.take_expansion(serial) {
                        self.open_activity(id, false, now);
                    }
                }
                Message::Input(Input::Command(HostCommand::Transient(snapshot))) => {
                    self.publish_transient(snapshot, now);
                }
                Message::ReserveHotkey(key, binding, reply) => {
                    let window = self.input_window.0;
                    let status = self
                        .hotkeys
                        .as_mut()
                        .map(|keys| {
                            let result = keys
                                .reserve(&key, binding, |id, k| Registration::new(window, id, k));
                            if matches!(result, HotkeyStatus::Conflict { .. }) {
                                rx.publish_conflict(key, result);
                            }
                            result
                        })
                        .ok_or(Error::Check("global hotkey registration unavailable"));
                    // 每个请求独占一个容量为 1 的应答槽；后台退出也不阻塞 UI。
                    let _ = reply.try_send(status);
                }
                Message::FinishHotkeys(config) => {
                    if let Some(config) = config {
                        self.configure_hotkeys(config, rx);
                    }
                    if let Some(keys) = &mut self.hotkeys {
                        keys.release_reservation();
                    }
                }
                Message::Input(Input::BeginNavigation) => self.begin_navigation(now)?,
                Message::Input(input @ (Input::Theme(_) | Input::ThemeEnvironment(_))) => {
                    self.stage.handle(input, now);
                    self.sync_backdrop();
                }
                Message::Input(Input::HidePolicy(policy, _)) => {
                    if policy != *self.stage.hide_policy() {
                        // 桌面取样期间必须保持自排除；撤销时按最新用户偏好恢复。
                        if !self.backdrop {
                            self.apply_screenshot_hide(policy.screenshot);
                        }
                        self.sample_foreground(now, Some(policy));
                    }
                }
                Message::Input(other) => self.stage.handle(other, now),
            }
            self.sync_hook(now)?;
            self.follow_monitor(now)?;
        }
        Ok(true)
    }

    fn messages(
        &mut self,
        rx: &mailbox::InputReceiver,
        start: Instant,
        dispatch: &mut impl FnMut(&mut Stage<TextLayouts>),
    ) -> Result<bool, Error> {
        if rx.quitting() {
            return Ok(false);
        }
        let was_concealed = self.stage.concealed();
        let mut inputs = std::mem::take(&mut self.inputs);
        if inputs.is_empty() {
            rx.batch(&mut inputs)?;
        }
        // 配置和目录按原顺序生效。首帧及其后续更新要等旧窗口已投递的 Esc、外按和新手势。
        let split = inputs
            .iter()
            .position(|m| {
                matches!(
                    m,
                    Message::Input(
                        Input::Command(HostCommand::Transient(_))
                            | Input::ExpandCommand(..)
                            | Input::ExpandActivity(..)
                            | Input::TemporaryPositions { .. }
                    )
                )
            })
            .unwrap_or(inputs.len());
        if !self.apply_inputs(inputs.drain(..split), rx, start)? {
            return Ok(false);
        }
        let mut cursor_moved = false;
        let mut full = false;
        let mut msg = MSG::default();
        for i in 0..=WINDOW_BATCH {
            if rx.quitting() {
                return Ok(false);
            }
            // 满批只再取 WM_QUIT，避免持续投递拖住退出；余下消息由 MWMO_INPUTAVAILABLE 唤醒。
            let filter = if i == WINDOW_BATCH { WM_QUIT } else { 0 };
            // 查空后线程可能被抢占，期间入队的取消操作须先于下一次长按或悬停展开判定。
            let checked_at = start.elapsed();
            // SAFETY: 只移除本线程即将处理的消息，MSG 在分发期间有效。
            if !unsafe { PeekMessageW(&mut msg, None, filter, filter, PM_REMOVE) }.as_bool() {
                // 满批仅查询了 WM_QUIT，下一批可能还有更早的指针或键盘消息。
                let through = if i == WINDOW_BATCH {
                    full = true;
                    Duration::ZERO
                } else {
                    checked_at
                };
                self.stage.set_input_through(through);
                if let Some(t) = self.transient.as_mut() {
                    t.window.stage.set_input_through(through);
                }
                break;
            }
            if msg.message == WM_QUIT {
                return Ok(false);
            }
            let now = input_time(&msg, start);
            if msg.hwnd == self.input_window.0 && msg.message == WM_DROPFILES {
                // 先接收并释放 HDROP；有未松开的按压时，EndNavigation 会取消原手势。
                if let Some(target) = dropped_target(Shell::HDROP(msg.wParam.0 as _))
                    && self.surfaces().all(|w| w.captured.is_none())
                {
                    self.open_preferences(target, now)?;
                }
                continue;
            }
            self.check_cursor_deadline(now)?;
            if self
                .foreground
                .as_ref()
                .is_some_and(|w| w.taskbar_reordered(&msg))
            {
                self.sync_taskbar_order(true);
                continue;
            }
            if let Some(refresh) = self.foreground.as_mut().and_then(|w| w.message(&msg)) {
                let bars = refresh.then(|| self.sync_top_bars(now));
                self.sample_foreground_with(now, None, bars.as_deref());
                // 复用前台切换和移动通知刷新静态玻璃，不订阅桌面逐帧更新。
                if self.backdrop {
                    self.redraw |= self.windows_visible && !self.stage.concealed();
                    if let Some(t) = &mut self.transient {
                        let w = &mut t.window;
                        w.redraw |= w.windows_visible && !w.stage.concealed();
                    }
                }
                // Explorer 重启和窗口切换时复核旧订阅，弥补任务栏没有发出 UIA 事件的情况。
                if refresh && let Some(w) = self.taskbar.as_ref().filter(|w| w.active()) {
                    w.refresh();
                }
            }
            if msg.hwnd == self.render_window.0 {
                cursor_moved |= self.tracker.message(&msg);
                // 仅主窗合并设置广播；移动、换屏和逐帧绘制都不触发注册表读取。
                if (msg.message == APPEARANCE_CHANGED
                    || msg.message == ENVIRONMENT
                        && matches!(
                            msg.wParam.0 as u32,
                            WM_SETTINGCHANGE | WM_WTSSESSION_CHANGE | WM_POWERBROADCAST
                        ))
                    && let Some(signal) = &self.appearance_changed
                {
                    let _ = signal.try_send(());
                }
                if msg.message == taskbar::CHANGED
                    && let Some(gaps) = self.taskbar.as_ref().and_then(taskbar::Watcher::take)
                {
                    self.gaps = gaps;
                    self.sync_taskbars(now);
                }
                if msg.message == ENVIRONMENT {
                    if let Err(error) = self.environment(&msg, now) {
                        tracing::warn!(%error, "display transition deferred");
                    }
                    if matches!(msg.wParam.0 as u32, WM_DISPLAYCHANGE | WM_WTSSESSION_CHANGE) {
                        rx.notify_displays();
                    }
                }
            }
            if msg.message == CHECK_DEVICE
                && self.surfaces().any(|w| {
                    w.render_window.0 == msg.hwnd
                        && w.renderer
                            .as_ref()
                            .is_some_and(|r| !r.is_valid().unwrap_or(false))
                })
            {
                self.discard_renderer();
            }
            // 临时岛和编辑框有独立的输入窗，主 Stage 也要知道用户已开始新手势。
            if matches!(msg.message, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MOUSEWHEEL)
                && msg.hwnd != self.input_window.0
            {
                self.stage.next_interaction();
            }
            if msg.message == FOCUS_LOST {
                let owner = self.surfaces().find(|w| w.input_window.0 == msg.hwnd);
                if let Some(owner) = owner {
                    // 异步通知可能已过期，父窗与 EDIT 之间移焦也不算离岛。
                    if owner.keyboard_focus.is_none() {
                        continue;
                    }
                    // SAFETY: 主窗和临时岛共用 UI 线程，只读取该线程当前的焦点。
                    let focus = unsafe { GetFocus() };
                    if self.surfaces().any(|w| w.owns_input(focus)) {
                        continue;
                    }
                    // 两个输入窗在编辑时都停用岛外监听，实际失焦统一交给主 Stage。
                    if owner.editor.is_some() {
                        self.stage.handle(Input::OutsideDown, now);
                    } else {
                        self.stage.handle(Input::EndNavigation, now);
                        self.stage.dismiss_more();
                    }
                    self.return_focus_after_press = false;
                    self.sync_hook(now)?;
                    continue;
                }
            }
            if let Some(t) = &mut self.transient
                && t.window.dispatch_editor(&msg, now)?
            {
                // 编辑框已翻译并分发过字符；先把本次输入交给主 Stage，再处理下一条消息。
                self.sync_hook(now)?;
                continue;
            }
            self.transient_message(&msg, now);
            if msg.hwnd == self.input_window.0 && msg.message == WM_HOTKEY {
                self.hotkey_message(&msg, now, rx)?;
                continue;
            }
            if self.dispatch_editor(&msg, now)? {
                continue;
            }
            if (msg.hwnd == self.input_window.0
                || msg.hwnd.is_invalid() && msg.message == hook::MENU_KEY)
                && self.keyboard_message(&msg, now)?
            {
                continue;
            }
            if msg.hwnd == self.input_window.0
                || msg.hwnd.is_invalid()
                    && matches!(
                        msg.message,
                        hook::MOVE
                            | hook::DOWN
                            | hook::POINTER_INTERACTION
                            | hook::WINDOW_INTERACTION
                            | hook::HOST_FOREGROUND
                            | hook::INSTALLED
                    )
            {
                self.pointer_message(&msg, now)?;
            }
            // SAFETY: MSG came from this thread's queue.
            unsafe {
                DispatchMessageW(&msg);
            }
        }
        let pending = full && !inputs.is_empty() && pending_gesture(self.hook.as_ref());
        if !pending && !inputs.is_empty() && !self.apply_inputs(inputs.drain(..), rx, start)? {
            return Ok(false);
        }
        self.inputs = inputs;
        let now = start.elapsed();
        if let Some(hook) = &self.hook {
            // Only the current activation can contribute a sample or an installation error.
            match hook.take_cursor_update() {
                Ok(sample) => cursor_moved |= sample,
                Err(error) => self.hook_failed(error, now)?,
            }
        }
        if cursor_moved && self.user_expanded() {
            self.sync_cursor(now)?;
        }
        self.check_cursor_deadline(now)?;
        self.stage.expire(now);
        if was_concealed && !self.stage.concealed() && self.windows_visible {
            self.raise_above_top_bars(None);
        }
        if let Some(t) = self.transient.as_mut() {
            t.window.stage.expire(now);
        }
        self.follow_monitor(now)?;
        self.sync_hook(now)?;
        if let Some(w) = &self.taskbar {
            w.set_active(self.stage.watches_taskbar());
        }
        dispatch(&mut self.stage);
        Ok(!rx.quitting())
    }

    fn discard_renderer(&mut self) {
        if let Some(t) = &mut self.transient {
            t.window.discard_renderer();
        }
        if let Some(editor) = &mut self.editor {
            let _ = editor.presented(false);
        }
        self.renderer = None;
        self.burst = None;
        self.displayed = None;
        self.redraw = true;
    }

    fn configure_hotkeys(&mut self, config: Bindings, rx: &mailbox::InputReceiver) {
        if let Some(keys) = &mut self.hotkeys {
            let window = self.input_window.0;
            rx.publish_hotkey(keys.apply(config, |id, key| Registration::new(window, id, key)));
        }
    }

    fn open_preferences(&mut self, target: PreferencesTarget, now: Duration) -> Result<(), Error> {
        self.stage
            .queue_command(StageEvent::Menu(MenuAction::Preferences(target)));
        self.stage.handle(Input::EndNavigation, now);
        self.sync_hook(now)
    }

    fn hotkey_message(
        &mut self,
        msg: &MSG,
        now: Duration,
        rx: &mailbox::InputReceiver,
    ) -> Result<(), Error> {
        use keyboard::Target;
        let Some(keys) = &mut self.hotkeys else {
            return Ok(());
        };
        let Some((binding, target)) = keys.matched(msg) else {
            return Ok(());
        };
        if keyboard::intercepted(msg, |id| rx.capture_hotkey(id, binding)) {
            return Ok(());
        }
        keys.trigger(&target);
        let serial = self.stage.next_interaction();
        match target {
            Target::Preferences => self.open_preferences(PreferencesTarget::Home, now)?,
            Target::Pause => self.stage.queue_command(StageEvent::TogglePause),
            Target::Navigation => self.begin_navigation(now)?,
            Target::Action {
                plugin,
                generation,
                id,
            } => {
                // Lua 回调可能稍后才完成，指针锚点取触发时的位置。
                self.command_pointer = cursor_position();
                self.stage.queue_command(StageEvent::Command {
                    plugin,
                    generation,
                    id,
                    serial,
                });
            }
            Target::Toggle(id) => {
                self.open_activity(id, true, now);
                self.sync_hook(now)?;
            }
        }
        Ok(())
    }

    fn allow_command(&mut self, id: &ActivityId, generation: u64, serial: u64) -> bool {
        self.stage.take_expansion(serial)
            && self
                .hotkeys
                .as_mut()
                .is_some_and(|keys| keys.allow_expand(id, generation))
    }

    fn open_activity(&mut self, id: ActivityId, toggle: bool, now: Duration) {
        if self.surfaces().all(|w| w.captured.is_none()) {
            self.stage.handle(Input::OpenActivity(id, toggle), now);
        }
    }

    fn begin_navigation(&mut self, now: Duration) -> Result<(), Error> {
        // 临时岛的 EDIT 和主窗共用同一份前台授权，不能在编辑或指针捕获期间再借一次。
        if self
            .surfaces()
            .any(|w| w.captured.is_some() || w.stage.pointer_captured() || w.stage.editing())
            || !self.stage.can_navigate()
        {
            return Ok(());
        }
        if !self.testing() && self.keyboard_focus.is_none() {
            self.set_windows_visible(true)?;
            let Some(focus) = KeyboardFocus::enter(self.input_window.0)? else {
                return Ok(());
            };
            self.keyboard_focus = Some(focus);
        }
        self.stage.handle(Input::BeginNavigation, now);
        self.failed_hook = None;
        self.sync_hook(now)
    }

    fn escape_only(&self) -> bool {
        self.stage.needs_escape() || self.stage.transient().is_some()
    }

    fn keyboard_message(&mut self, msg: &MSG, now: Duration) -> Result<bool, Error> {
        let escape_only = self.escape_only();
        let navigating = self.stage.navigating();
        if !navigating && !self.return_focus_after_press && !self.stage.menu_open() && !escape_only
        {
            return Ok(false);
        }
        let (key, up, modifiers) = if msg.message == hook::MENU_KEY {
            let Some((key, up)) = self.hook.as_ref().and_then(|h| h.take_menu_key(msg)) else {
                return Ok(true);
            };
            (key, up, HOT_KEY_MODIFIERS(0))
        } else if matches!(
            msg.message,
            WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP
        ) {
            // SAFETY: Read the modifier state corresponding to this dequeued key message.
            let down = |key: VIRTUAL_KEY| unsafe { GetKeyState(i32::from(key.0)) < 0 };
            let mut modifiers = HOT_KEY_MODIFIERS(0);
            for (modifier, held) in [
                (MOD_SHIFT, down(VK_SHIFT)),
                (MOD_CONTROL, down(VK_CONTROL)),
                (MOD_ALT, down(VK_MENU) || msg.lParam.0 & (1 << 29) != 0),
                (MOD_WIN, down(VK_LWIN) || down(VK_RWIN)),
            ] {
                if held {
                    modifiers |= modifier;
                }
            }
            (
                VIRTUAL_KEY(msg.wParam.0 as u16),
                matches!(msg.message, WM_KEYUP | WM_SYSKEYUP),
                modifiers,
            )
        } else {
            return Ok(false);
        };
        if (navigating || self.return_focus_after_press)
            && key == VK_F4
            && modifiers == MOD_ALT
            && !up
        {
            // 即使同时捕获滑块或延后归还编辑焦点，也要先拦截 Alt+F4，DefWindowProc 会关闭常驻输入窗。
            let end = if navigating {
                Input::EndNavigation
            } else {
                Input::OutsideDown
            };
            self.return_focus_after_press = false;
            self.stage.handle(end, now);
            self.sync_hook(now)?;
            return Ok(true);
        }
        if escape_only && key != VK_ESCAPE || !navigating && !self.stage.menu_open() && !escape_only
        {
            return Ok(false);
        }
        // 抬起前按下修饰键不能让菜单或长按按钮卡在按下态。
        let modifiers = if up && matches!(key, VK_RETURN | VK_SPACE) {
            HOT_KEY_MODIFIERS(0)
        } else {
            modifiers
        };
        let Some(key) = keyboard::navigation_key(key, modifiers) else {
            return Ok(false);
        };
        let input = if up {
            if !matches!(key, NavigationKey::Enter | NavigationKey::Space) {
                return Ok(true);
            }
            Input::KeyUp(key)
        } else {
            if msg.lParam.0 & (1 << 30) != 0
                && matches!(
                    key,
                    NavigationKey::Enter
                        | NavigationKey::Space
                        | NavigationKey::Escape
                        | NavigationKey::ContextMenu
                        | NavigationKey::Preferences
                )
            {
                return Ok(true);
            }
            Input::Key(key)
        };
        self.handle_gesture(input, now);
        if !up && let Some(focus) = &mut self.keyboard_focus {
            use NavigationKey::*;
            focus.slider_key = matches!(key, Left | Right | Up | Down);
        }
        self.sync_hook(now)?;
        Ok(true)
    }

    fn handle_gesture(&mut self, input: Input, now: Duration) {
        // 钩子也用 Esc 转发前台切换。只在收到事件时复核归属，不能逐帧采样前台。
        let switched = matches!(input, Input::Key(NavigationKey::Escape))
            && self.stage.more_open()
            && self
                .hook
                .as_ref()
                .and_then(hook::OutsideHook::foreground)
                .is_some_and(|owner| keyboard::foreground_window() != owner);
        self.stage.handle(input, now);
        if switched {
            self.stage.dismiss_more();
        }
    }

    fn hook_scope(&self) -> Option<hook::KeyScope> {
        if self.stage.navigating() || self.testing() {
            None
        } else if self.escape_only() {
            Some(hook::KeyScope::Escape)
        } else if self.stage.menu_open() {
            Some(hook::KeyScope::Menu)
        } else {
            None
        }
    }

    fn hook_failed(&mut self, error: Error, now: Duration) -> Result<(), Error> {
        tracing::warn!(%error, "outside interaction hook unavailable");
        let scope = self.hook_scope();
        self.hook = None;
        if self.captured.is_some() {
            self.release_capture()?;
            self.stage.handle(Input::CaptureLost, now);
        }
        self.stage.handle(Input::CancelInteraction, now);
        self.sync_transient(now);
        self.sync_editor(now);
        self.keyboard_focus = None;
        self.return_focus_after_press = false;
        // 只在失败时留存取消后的阅读对象。可退回普通钩子；若仍有其他更多，不能逐帧重试。
        self.failed_hook = Some((scope, self.user_readings().cloned().collect()));
        Ok(())
    }

    fn sync_hook(&mut self, now: Duration) -> Result<(), Error> {
        // 抢占也能在起拖前取消按下，不能等松手才恢复当前帧的命中区。
        if self.captured.is_some() && !self.stage.pointer_captured() {
            self.release_capture()?;
            self.update_region()?;
            self.sync_cursor(now)?;
        }
        // 试绘和交接期间绝不借焦点，首帧显示后才允许挂载系统编辑框。
        if self.stage.is_transient() && !self.windows_visible {
            return Ok(());
        }
        self.sync_transient(now);
        let was_editing = self.editor.is_some();
        self.sync_editor(now);
        let menu = self.stage.menu_open();
        let navigating = self.stage.navigating();
        if self.captured.is_none() || navigating {
            self.return_focus_after_press = false;
        } else if was_editing && self.keyboard_focus.is_some() {
            // 编辑框外的按钮按下结束后再归还焦点。在按下期间切换前台会收到
            // WM_CANCELMODE，宿主的 CANCEL_PRESS 会把它当成取消并丢掉本次点击。
            self.return_focus_after_press = true;
        }
        if !self.return_focus_after_press
            && let Some(focus) = &mut self.keyboard_focus
        {
            focus.describe_control(self.stage.focused_control());
        }
        if !navigating
            && !self.return_focus_after_press
            && let Some(focus) = self.keyboard_focus.take()
        {
            if self.captured.is_some() {
                self.release_capture()?;
                self.stage.handle(Input::CaptureLost, now);
            }
            if self.stage.preferences_pending() {
                focus.allow_preferences();
            }
        }
        // 同一 UI 线程上的两个输入窗共用一代 Esc 与岛外按下监听。
        if self.stage.is_transient() {
            return Ok(());
        }
        let scope = self.hook_scope();
        let interacting = menu || navigating || self.escape_only();
        // 编辑时以系统失焦为准，岛外的输入法候选窗和系统编辑菜单都不应被当成外点；
        // 结束编辑的按压期间仍占前台，等松手归还焦点后再启动岛外监听。
        // 单独显示 Alert 时，输入窗的移动和离开消息足以维护悬停。
        if self.stage.editing()
            || self
                .transient
                .as_ref()
                .is_some_and(|t| t.window.keyboard_focus.is_some())
            || self.return_focus_after_press
            || !interacting && !self.user_expanded()
        {
            self.hook = None;
            self.failed_hook = None;
        } else if self.hook.as_ref().is_none_or(|h| h.key_scope() != scope)
            && self
                .failed_hook
                .as_ref()
                .is_none_or(|(failed, owners)| *failed != scope || self.user_readings().ne(owners))
        {
            self.failed_hook = None;
            match hook::OutsideHook::start(scope, &mut self.menu_keys) {
                Ok(hook) => self.hook = Some(hook),
                Err(error) => self.hook_failed(error, now)?,
            }
        }
        if self.windows_visible
            && self.captured.is_none()
            && self.stage.menu_open() != self.region.has_menu()
        {
            self.update_region()?;
            self.sync_cursor(now)?;
        }
        self.sync_reading_cursor(now)
    }

    fn user_readings(&self) -> impl Iterator<Item = &Owner> {
        // 任一胶囊的更多、Activity 展开体或侧边读数都需要同一个岛外监听。
        self.stage
            .reading_owners()
            .filter(|owner| !matches!(owner, Owner::Alert(_)))
    }

    fn user_expanded(&self) -> bool {
        self.user_readings().next().is_some()
    }

    fn needs_reading_cursor(&self) -> bool {
        // 键盘或菜单只保护本岛；其他岛仍要在透明阅读边距内接收全局指针位置。
        let held = self
            .stage
            .focus_anchor()
            .and_then(|a| self.stage.arbiter().decision().expanded(a));
        !self.testing()
            && !self.tracking_leave
            && self.captured.is_none()
            && !self.stage.capturing()
            && self.user_readings().any(|owner| Some(owner) != held)
    }

    fn sync_reading_cursor(&mut self, now: Duration) -> Result<(), Error> {
        let needed = self.needs_reading_cursor();
        let Some(hook) = &self.hook else {
            return Ok(());
        };
        if needed == hook.reading_cursor() {
            return Ok(());
        }
        hook.set_reading_cursor(needed);
        if needed {
            // Publish interest before sampling. Installation supplies one more sample
            // if the cursor moved before the worker's subscription was live.
            self.sync_cursor(now)?;
            if !self.needs_reading_cursor()
                && let Some(hook) = &self.hook
            {
                hook.set_reading_cursor(false);
            }
        }
        Ok(())
    }

    fn input_deadline(&self) -> Option<Duration> {
        self.surfaces()
            .filter_map(|w| w.stage.next_deadline())
            .min()
    }

    fn check_cursor_deadline(&mut self, now: Duration) -> Result<(), Error> {
        if !self.testing()
            && self.captured.is_none()
            && self.user_expanded()
            && self.stage.collapse_deadline().is_some_and(|at| at <= now)
        {
            self.sync_cursor(now)?;
            self.stage.expire(now);
            self.sync_hook(now)?;
        }
        Ok(())
    }

    fn track_leave(&mut self, inside: bool) -> Result<(), Error> {
        if inside != self.tracking_leave {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: if inside {
                    TME_LEAVE
                } else {
                    TME_CANCEL | TME_LEAVE
                },
                hwndTrack: self.input_window.0,
                ..Default::default()
            };
            // SAFETY: Register or cancel one leave notification on this thread's live HWND.
            unsafe { TrackMouseEvent(&mut track)? };
        }
        self.tracking_leave = inside;
        Ok(())
    }

    fn sync_cursor(&mut self, now: Duration) -> Result<(), Error> {
        if self.testing() || self.captured.is_some() {
            return Ok(());
        }
        #[cfg(test)]
        {
            self.cursor_checked = now;
        }
        let screen = cursor_position();
        let inside = screen.is_some_and(|p| self.input_at(p));
        // 区域扫过静止指针或外窗捕获时，WindowFromPoint 命中不等于鼠标已进入。
        // 只在移动、按下或滚轮消息里订阅离开；在 WM_MOUSELEAVE 里重挂会立即再投，饿死帧循环。
        if !inside {
            self.track_leave(false)?;
        }
        let point = screen.map(|p| self.point(p)).filter(|&p| {
            // 无离开跟踪时只有阅读保护区还会收到后续移动。普通胶囊若凭位置恢复
            // 悬停，外窗接走下一次移动后按需单元会一直不归还；遮挡处也不能穿窗悬停。
            if inside {
                self.tracking_leave || self.user_expanded()
            } else {
                self.user_expanded() && !self.hits_island(p)
            }
        });
        self.stage.sample_pointer(point, now);
        Ok(())
    }

    fn input_at(&self, screen: POINT) -> bool {
        // SAFETY: WindowFromPoint only queries the topmost input window at this screen pixel.
        self.owns_input(unsafe { WindowFromPoint(screen) })
    }

    fn owns_input(&self, hwnd: HWND) -> bool {
        hwnd == self.input_window.0 || self.editor.as_ref().is_some_and(|e| e.hwnd() == hwnd)
    }

    fn hits_island(&self, p: Point) -> bool {
        self.stage.menu_contains(p) || self.stage.frame().hit(p).is_some()
    }

    fn pointer_motion(&mut self, screen: POINT, now: Duration, direct: bool) -> Result<(), Error> {
        let p = self.point(screen);
        if !self.testing() && self.captured.is_none() {
            let inside = self.input_at(screen);
            if !inside && self.hits_island(p) {
                // A covering HWND can receive the mouse while the global hook still reports moves.
                return self.sync_cursor(now);
            }
            if direct || !inside {
                self.track_leave(inside)?;
            }
        }
        // 全局钩子只带坐标，外窗拖动时也会收到。只有输入窗能确认这是一次自由移动。
        if direct || self.captured.is_some() || self.stage.menu_open() {
            self.stage.handle(Input::Move(p), now);
        } else {
            self.stage.sample_pointer(Some(p), now);
        }
        self.sync_hook(now)
    }

    fn outside_input(&self, msg: &MSG) -> Option<Input> {
        let hook = self.hook.as_ref()?;
        let screen = if msg.message == hook::DOWN {
            hook.take_down(msg)
        } else {
            hook.take_window_interaction(msg)
        }?;
        let inside = self
            .surfaces()
            .any(|w| w.input_at(screen) && w.hits_island(w.point(screen)));
        if msg.message != hook::DOWN
            && let Some(owner) = hook.foreground()
        {
            // 前台切换或 UIPI 未投递的岛外按下只取消本代交互。
            return (keyboard::foreground_window() != owner
                || !inside && msg.message == hook::POINTER_INTERACTION)
                .then_some(Input::Key(NavigationKey::Escape));
        }
        if inside {
            return None;
        }
        let dismiss = msg.message == hook::DOWN
            || self.user_expanded() && !self.stage.keeps_user_expansion(self.point(screen));
        dismiss.then_some(Input::OutsideDown)
    }

    fn pointer_message(&mut self, msg: &MSG, now: Duration) -> Result<(), Error> {
        let was_captured = self.captured.is_some();
        let hwnd = self.input_window.0;
        let lp = msg.lParam.0;
        let mut point = POINT {
            x: lp as i16 as i32,
            y: (lp >> 16) as i16 as i32,
        };
        let input = match msg.message {
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP => {
                // SAFETY: These messages carry signed client coordinates.
                unsafe {
                    ClientToScreen(hwnd, &mut point).ok()?;
                }
                let p = self.point(point);
                match msg.message {
                    // 从别的窗口按住移入时，岛没有收到按下消息。撤销停稳，保留岛内的捕获手势。
                    WM_MOUSEMOVE if !was_captured && msg.wParam.0 & MOUSE_BUTTONS != 0 => {
                        self.track_leave(false)?;
                        Input::Leave
                    }
                    WM_MOUSEMOVE => return self.pointer_motion(point, now, true),
                    WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
                        if self.captured.is_some() {
                            return Ok(());
                        }
                        // SAFETY: GetKeyState reads the Alt state for this queued mouse message.
                        let alt = unsafe { GetKeyState(i32::from(VK_MENU.0)) } < 0;
                        let gesture = if msg.message == WM_RBUTTONDOWN {
                            Gesture::Right
                        } else if alt {
                            Gesture::AltLeft
                        } else {
                            Gesture::Left
                        };
                        if self.hits_island(p) {
                            if !self.testing() {
                                // 点击可能是输入窗收到的第一条鼠标消息。
                                self.track_leave(true)?;
                                // SAFETY: Capture only an accepted press, on its own UI thread.
                                unsafe {
                                    SetCapture(hwnd);
                                }
                            }
                            self.captured = Some(gesture);
                        }
                        Input::Down(p, gesture)
                    }
                    _ => {
                        if !matches!(
                            (self.captured, msg.message),
                            (Some(Gesture::Left | Gesture::AltLeft), WM_LBUTTONUP)
                                | (Some(Gesture::Right), WM_RBUTTONUP)
                        ) {
                            return Ok(());
                        }
                        self.release_capture()?;
                        Input::Up(p)
                    }
                }
            }
            WM_MOUSELEAVE => {
                self.stage.cancel_dwell();
                self.tracking_leave = false;
                if !self.testing() {
                    return self.sync_cursor(now);
                }
                Input::Leave
            }
            WM_MBUTTONDOWN | WM_XBUTTONDOWN | WM_MOUSEHWHEEL => {
                self.stage.cancel_dwell();
                return Ok(());
            }
            WM_MOUSEWHEEL => {
                // 滚轮可直接送达焦点窗口，哪怕不足一格也会刷新悬停；先核实指针归属。
                if !self.testing() && !was_captured {
                    if !self.input_at(point) {
                        self.stage.cancel_dwell();
                        return self.sync_cursor(now);
                    }
                    self.track_leave(true)?;
                }
                Input::Wheel {
                    point: self.point(point),
                    delta: (msg.wParam.0 >> 16) as i16 as i32,
                }
            }
            CANCEL_PRESS => {
                // Ignore the acknowledgment of our own ReleaseCapture, or an old
                // loss already followed by a new capture on this HWND.
                if self.captured.is_none() {
                    if msg.wParam.0 == WM_CANCELMODE as usize && self.stage.navigating() {
                        self.stage.handle(Input::CaptureLost, now);
                        self.sync_hook(now)?;
                    }
                    return Ok(());
                }
                // SAFETY: GetCapture queries this UI thread's capture owner.
                if msg.wParam.0 == WM_CAPTURECHANGED as usize && unsafe { GetCapture() } == hwnd {
                    return Ok(());
                }
                self.release_capture()?;
                Input::CaptureLost
            }
            hook::MOVE if !self.testing() => {
                let Some(p) = self.hook.as_ref().and_then(|h| h.take_move(msg)) else {
                    return Ok(());
                };
                return self.pointer_motion(p, now, false);
            }
            hook::HOST_FOREGROUND | hook::INSTALLED
                if self
                    .hook
                    .as_ref()
                    .is_some_and(|hook| hook.foreground_changed(msg, self.input_window.0)) =>
            {
                Input::Key(NavigationKey::Escape)
            }
            hook::DOWN | hook::POINTER_INTERACTION | hook::WINDOW_INTERACTION
                if !self.testing() =>
            {
                let Some(input) = self.outside_input(msg) else {
                    return Ok(());
                };
                input
            }
            #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
            probe::OUTSIDE_DOWN if self.test => Input::OutsideDown,
            #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
            probe::WORK_WIDTH if self.test => {
                let mut v = self.display.viewport();
                if msg.wParam.0 > 0 {
                    let width = (msg.wParam.0 as f32).min(v.work.width);
                    v.work.x += (v.work.width - width) * 0.5;
                    v.work.width = width;
                }
                Input::Viewport(v)
            }
            #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
            probe::REDUCED_MOTION if self.test => Input::ReducedMotion(msg.wParam.0 != 0),
            _ => return Ok(()),
        };
        let outside_down = matches!(input, Input::OutsideDown);
        self.handle_gesture(input, now);
        if outside_down {
            // 一次操作可能同时投递按下和窗口事件，退役本代监听，避免影响下一次交互。
            self.hook = None;
            if self.captured.is_some() && !self.stage.capturing() {
                self.release_capture()?;
            }
        }
        if was_captured && self.captured.is_none() {
            self.update_region()?;
            self.sync_cursor(now)?;
        }
        self.follow_monitor(now)?;
        self.sync_hook(now)
    }

    fn advance(&mut self, dt: f32, now: Duration) -> Result<bool, Error> {
        self.check_cursor_deadline(now)?;
        let mut changed = self.stage.advance(dt, now);
        let previous = self.target;
        self.follow_monitor(now)?;
        self.sync_hook(now)?;
        if previous != self.target {
            // The last collapse frame can release a deferred move. Consume its new
            // geometry in this draw without advancing the springs a second time.
            changed |= self.stage.advance(0., now);
        }
        Ok(changed)
    }

    fn release_capture(&mut self) -> Result<(), Error> {
        self.captured = None;
        // SAFETY: Do not release another window's capture.
        unsafe {
            if GetCapture() == self.input_window.0 {
                ReleaseCapture()?;
            }
        }
        Ok(())
    }

    fn update_region(&mut self) -> Result<bool, Error> {
        Ok(self.region.update_with_menu(
            &self.input_window,
            self.display,
            self.desktop.as_ref(),
            self.stage.frame(),
            self.stage.menu().map(|m| m.hit_contour()),
            self.stage.top_bar_slot(),
        )?)
    }

    fn needs_windows(&self) -> bool {
        if self.stage.concealed() {
            self.windows_visible && !self.stage.is_settled()
        } else {
            !self.stage.frame().blobs.is_empty() || !self.stage.is_settled()
        }
    }

    fn needs_draw(&self, changed: bool) -> bool {
        // A reveal can be dismissed after SW_SHOWNA but before the first visible Blob.
        changed
            || self.redraw
            || self.editor.as_ref().is_some_and(editor::Editor::dirty)
            || self.needs_windows() != self.windows_visible
            || self.renderer.is_none() && !self.stage.frame().blobs.is_empty()
            || self
                .transient
                .as_ref()
                .is_some_and(|t| t.window.renderer.is_none())
    }

    fn needs_clock(&self) -> bool {
        !self.stage.is_settled()
            || self.stage.theme_animated()
                && self
                    .renderer
                    .as_ref()
                    .is_some_and(Renderer::has_theme_shader)
            || self.stage.has_pending_hover()
            || (self.renderer.is_none() || self.redraw) && !self.stage.frame().blobs.is_empty()
    }

    fn set_windows_visible(&mut self, visible: bool) -> Result<(), Error> {
        if self.windows_visible == visible {
            return Ok(());
        }
        if visible {
            // Before the first compositor tick the input HWND must not consume
            // the work area or reuse a contour from before an occluded sleep.
            self.region
                .update(&self.input_window, self.display, &Frame::default())?;
            self.render_window.visible(true);
            if !self.testing() {
                self.input_window.visible(true);
            }
            self.redraw = true;
        } else {
            self.release_capture()?;
            self.input_window.visible(false);
            self.render_window.visible(false);
            self.track_leave(false)?;
        }
        self.windows_visible = visible;
        if visible {
            self.raise_above_top_bars(None);
        }
        Ok(())
    }

    fn settle_occluded_hidden(&mut self) -> bool {
        if !self.stage.concealed() {
            return false;
        }
        self.stage.settle_occluded_hidden();
        self.redraw = true;
        true
    }

    fn create_renderer(&mut self) -> Result<(), Error> {
        debug_assert!(!self.stage.is_transient());
        self.renderer = Some(Renderer::new(
            self.render_window.0,
            self.display.scale,
            self.layouts.clone(),
            #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
            self.test,
        )?);
        // 旧设备上的着色器失败会撤销桌面取样，新设备首帧须按当前主题重新申请。
        self.sync_backdrop();
        Ok(())
    }

    fn create_sibling(&mut self, renderer: &Renderer) -> windows::core::Result<()> {
        self.renderer = Some(renderer.sibling(
            self.render_window.0,
            self.display.scale,
            self.layouts.clone(),
        )?);
        Ok(())
    }

    fn draw(&mut self, overlay: bool, now: Duration) -> Result<(), Error> {
        let _span = tracing::trace_span!("frame").entered();

        let has_blobs = !self.stage.frame().blobs.is_empty();
        let show = self.needs_windows();
        let visibility_changed = show != self.windows_visible;
        if self.renderer.is_none() && (has_blobs || self.transient.is_some()) {
            self.create_renderer()?;
        }
        let window = (self.backdrop && show && has_blobs && !self.stage.concealed())
            .then(|| self.window_bounds().0);
        let mut redraw = false;
        if let Some(renderer) = &mut self.renderer {
            renderer.begin_backdrop(window, now);
            renderer.draw_desktop(
                &self.stage,
                overlay.then_some(&self.stats),
                self.desktop.as_ref(),
                self.editor.as_ref().map(editor::Editor::source),
            )?;
            // 后处理目标也可能在绘制中途失败，须在安装本帧输入区前确认最终使用的合成路径。
            self.stage
                .set_theme_shader_active(renderer.has_theme_shader());
            if let Some(editor) = &mut self.editor {
                editor.presented(renderer.has_editor_pixels())?;
            }
            redraw = renderer.finish_backdrop();
            let disable_backdrop =
                self.backdrop && !self.stage.is_transient() && !renderer.has_theme_shader();
            // 同屏只能有一个桌面复制会话。主窗重建或临时岛单独丢失合成树后仍共用同一设备。
            if let Some(t) = &mut self.transient
                && t.window.renderer.is_none()
                && let Err(error) = t.window.create_sibling(renderer)
            {
                if device_loss(&error) {
                    return Err(error.into());
                }
                self.transient_failed(error.into(), now);
            }
            if disable_backdrop {
                self.set_backdrop(false);
            }
        }
        // 临时窗必须先用交接后的实际来源覆盖试绘帧，才能显示。
        self.set_windows_visible(show)?;
        if show && has_blobs {
            self.stage.record_presented_alerts();
        }
        self.sync_taskbar_order(false);
        let region_changed = self.captured.is_none() && self.update_region()?;
        // 输入窗随交互轮廓移动后，按新的客户区原点重新放置分层编辑子窗。
        if region_changed && self.editor.is_some() {
            self.sync_editor(now);
        }
        if region_changed || visibility_changed {
            self.sync_cursor(now)?;
            self.sync_reading_cursor(now)?;
        }
        self.redraw = redraw;
        if has_blobs {
            self.stats.frame += 1;
        }
        Ok(())
    }

    fn present(
        &mut self,
        changed: bool,
        overlay: bool,
        now: Duration,
        retry: &mut DeviceRetry,
    ) -> Result<(), Error> {
        if !self.needs_draw(changed) {
            return Ok(());
        }
        match self.draw(overlay, now) {
            Err(Error::Windows(e)) if device_loss(&e) => {
                retry.fail(
                    Instant::now(),
                    Duration::from_secs_f64(1. / f64::from(self.display.hz)),
                );
                Ok(())
            }
            result => result,
        }
    }

    fn sample_display(&mut self) {
        let Some(r) = &self.renderer else { return };
        let Some((chain, submitted)) = r.submitted().ok().flatten() else {
            self.burst = None;
            self.displayed = None;
            return;
        };
        if self.burst.is_none_or(|(i, _)| i != chain) {
            self.burst = Some((chain, submitted));
            self.displayed = None;
        }
        let (_, start) = self.burst.expect("current burst has a swap chain");
        match r.statistics() {
            Ok(Some((_, s))) if (1..1 << 31).contains(&s.PresentCount.wrapping_sub(start)) => {
                let current = (s.PresentCount, s.PresentRefreshCount);
                if let Some(previous) = self.displayed.replace(current) {
                    record_display(&mut self.stats.displayed, previous, current);
                }
            }
            Err(e) => {
                self.displayed = None;
                if e.code() != DXGI_ERROR_FRAME_STATISTICS_DISJOINT {
                    self.stats.displayed = None;
                }
            }
            _ => {}
        }
    }
}

fn record_display(
    total: &mut Option<DisplayCounts>,
    (last_id, last_refresh): (u32, u32),
    (id, refresh): (u32, u32),
) {
    let p = id.wrapping_sub(last_id);
    let r = refresh.wrapping_sub(last_refresh);
    if (p == 0 && r == 0) || p >= 1 << 31 || r >= 1 << 31 {
        return;
    }
    let total = total.get_or_insert_default();
    total.presents += u64::from(p);
    total.refreshes += u64::from(r);
    total.misses += u64::from(r.saturating_sub(p));
    total.skipped += u64::from(p.saturating_sub(r));
}

#[derive(Default)]
struct DeviceRetry {
    deadline: Option<Instant>,
    delay: Duration,
}

impl DeviceRetry {
    fn fail(&mut self, now: Instant, frame_interval: Duration) {
        self.delay = (self.delay * 2)
            .max(frame_interval)
            .min(Duration::from_secs(1));
        self.deadline = Some(now + self.delay);
    }
    fn reset(&mut self) {
        *self = Self::default();
    }
}

fn wait(wake: &OwnedHandle, timeout: Option<Duration>) -> Result<(), Error> {
    let ms = timeout.map_or(INFINITE, |d| {
        d.as_nanos()
            .div_ceil(1_000_000)
            .min(u128::from(INFINITE - 1)) as u32
    });
    // SAFETY: The shared event stays live across this wait. A producer sets it
    // after enqueueing input, so entering the idle wait cannot lose a snapshot.
    let status = unsafe {
        MsgWaitForMultipleObjectsEx(
            Some(&[HANDLE(wake.as_raw_handle())]),
            ms,
            QS_ALLINPUT,
            MWMO_INPUTAVAILABLE,
        )
    };
    #[cfg(test)]
    tests::record_wait(timeout, status);
    if status == WAIT_FAILED {
        return Err(windows::core::Error::from_thread().into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;

impl Options<'_> {
    fn probing(&self) -> bool {
        std::cfg_select! {
            any(test, debug_assertions, feature = "dev-tools") => self.probe.is_some(),
            _ => false,
        }
    }
}

fn watch_appearance(out: InputSender, changes: mpsc::Receiver<()>) {
    let mut previous = None;
    loop {
        let env = appearance::snapshot();
        if previous.replace(env) != Some(env) && out.send(Input::ThemeEnvironment(env)).is_err() {
            break;
        }
        if changes.recv().is_err() {
            break;
        }
    }
}

pub fn run<F: FnMut(StageEvent)>(
    options: Options<'_>,
    connect: impl FnOnce(InputSender) -> Result<F, Error>,
) -> Result<(), Error> {
    let _desktop = init_desktop()?;
    let mut app = App::new(options.probing())?;
    if !cfg!(test) && !options.probing() {
        let desktop = Desktop::load(app.target, app.display, app.scale)?;
        app.apply_layout(app.target, app.display, Some(desktop), Duration::ZERO)?;
        app.taskbar = taskbar::Watcher::start(app.render_window.0)
            .map_err(|error| {
                tracing::warn!(%error, "taskbar detection unavailable");
            })
            .ok();
        app.foreground = Some(foreground::Watcher::start()?);
        let bars = app.sync_top_bars(Duration::ZERO);
        app.sample_foreground_with(Duration::ZERO, None, Some(&bars));
        // 启动时先采样一次，以后只在广播时唤醒。退出时 run_app 先释放邮箱和信号，再回收线程。
        let (signal, changes) = mpsc::sync_channel(1);
        app.appearance_changed = Some(signal);
        return thread::scope(|scope| {
            run_app(app, options, |out| {
                let input = out.clone();
                if let Err(error) = thread::Builder::new()
                    .name("Island appearance".into())
                    .spawn_scoped(scope, move || watch_appearance(input, changes))
                {
                    tracing::warn!(%error, "system appearance unavailable");
                }
                connect(out)
            })
        });
    }
    run_app(app, options, connect)
}

fn run_app<F: FnMut(StageEvent)>(
    mut app: App,
    mut options: Options<'_>,
    connect: impl FnOnce(InputSender) -> Result<F, Error>,
) -> Result<(), Error> {
    let probing = options.probing();
    let (mut out, receiver) = mailbox::channel(&app.monitor_point)?;
    let register_hotkey = std::cfg_select! {
        test => false,
        any(debug_assertions, feature = "dev-tools") => !options.skip_global_hotkey && !probing,
        _ => true,
    };
    if register_hotkey {
        out.hotkey_input = app.input_window.0.0 as u64;
        app.hotkeys = Some(Hotkeys::default());
    }
    let mut events = connect(out)?;
    // On every exit unblock producers before the event sink joins its workers.
    let rx = receiver;
    let mut dispatch = |stage: &mut Stage<TextLayouts>| {
        stage.drain_events().for_each(&mut events);
        let changes = stage.drain_presentations();
        if let Some(notify) = &mut options.presentations {
            for (id, presentation) in changes {
                notify(id, presentation);
            }
        }
    };
    // 插件可以先于 UI 循环创建时钟；整场会话共用原点，排队时间也计入进度。
    let start = island_core::clock::epoch();
    let mut previous = None;
    #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
    let mut offscreen = false;
    let mut retry = DeviceRetry::default();
    loop {
        if !app.messages(&rx, start, &mut dispatch)? {
            break;
        }
        if app
            .surfaces()
            .all(|w| w.stage.frame().blobs.is_empty() && w.stage.is_settled())
        {
            retry.reset();
        } else if let Some(deadline) = retry.deadline
            && let Some(delay) = deadline.checked_duration_since(Instant::now())
        {
            let input = app
                .input_deadline()
                .map(|t| t.saturating_sub(start.elapsed()));
            wait(rx.event(), Some(input.map_or(delay, |d| d.min(delay))))?;
            continue;
        }
        if app.needs_windows() {
            app.set_windows_visible(true)?;
        }
        // 直切文字等单帧更新不需要动画时钟，熄屏时也要留到亮屏再提交。
        if (!probing && app.display_on == Some(false)) || app.surfaces().any(App::needs_clock) {
            let status = if app.display_on == Some(false) {
                0
            } else {
                wait_for_frame(app.display.hz)
            };
            // 部分亮屏会话能正常合成，但 Win11 时钟持续报告遮挡。只在明确亮屏时借用 Win10 节拍。
            let occluded = status == STATUS_GRAPHICS_PRESENT_OCCLUDED.0 as u32;
            if occluded && app.display_on == Some(true) && !probing {
                wait_for_flush(app.display.hz);
            }
            if !app.messages(&rx, start, &mut dispatch)? {
                break;
            }
            let display_off = app.display_on == Some(false);
            if display_off || occluded {
                #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
                if probing {
                    if !offscreen {
                        println!("capture clock: compositor occluded; paced GPU readback");
                        offscreen = true;
                    }
                    std::thread::sleep(Duration::from_secs_f64(1. / f64::from(app.display.hz)));
                }
                // 消费消息后再核对：熄屏暂停所有窗口，刚收到亮屏通知时不能按旧遮挡状态睡回去。
                if !probing
                    && (display_off || app.display_on.is_none() && !app.settle_occluded_hidden())
                {
                    previous = None;
                    app.stage.suspend_sampling();
                    if let Some(t) = &mut app.transient {
                        t.window.stage.suspend_sampling();
                        app.sync_transient(start.elapsed());
                    }
                    dispatch(&mut app.stage);
                    wait(
                        rx.event(),
                        app.input_deadline()
                            .map(|t| t.saturating_sub(start.elapsed())),
                    )?;
                    continue;
                }
            } else if status == WAIT_FAILED.0 {
                return Err(windows::core::Error::from_thread().into());
            } else if status != 0
                && !matches!(
                    NTSTATUS(status as i32),
                    STATUS_GRAPHICS_PRESENT_UNOCCLUDED | STATUS_GRAPHICS_PRESENT_MODE_CHANGED
                )
            {
                return Err(windows::core::Error::from_hresult(
                    NTSTATUS(status as i32).to_hresult(),
                )
                .into());
            }
        }
        let now = Instant::now();
        let elapsed = previous.map_or(Duration::ZERO, |last| now.duration_since(last));
        let moving = !app.stage.is_settled() || app.stage.theme_animated();
        if moving && (options.stats || probing) {
            app.sample_display();
        }
        if moving && !elapsed.is_zero() {
            let dt = elapsed.as_secs_f32();
            app.stats.interval_ms = dt * 1000.;
            app.stats.fps = 1. / dt;
            app.stats.dropped += (dt * app.display.hz as f32).round().max(1.) as u64 - 1;
        }
        let at = start.elapsed();
        let dt = elapsed.as_secs_f32();
        let changed = app.advance(dt, at)?;
        retry.deadline = None;
        app.present(changed, options.stats, at, &mut retry)?;
        if retry.deadline.is_none()
            && let Some(t) = &mut app.transient
        {
            let w = &mut t.window;
            if let Err(error) = w
                .advance(dt, at)
                .and_then(|changed| w.present(changed, false, at, &mut retry))
            {
                app.transient_failed(error, at);
            }
            app.sync_hook(at)?;
            if app.transient.is_none() {
                app.follow_monitor(at)?;
            }
        }
        dispatch(&mut app.stage);
        if retry.deadline.is_some() {
            app.discard_renderer();
            continue;
        }
        retry.reset();
        #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
        if let Some(p) = &mut options.probe
            && p.observe(Sample {
                stage: &app.stage,
                renderer: app.renderer.as_ref(),
                display: app.display,
                input: app.input_window.0,
                stats: &app.stats,
                now: start.elapsed(),
            })?
        {
            break;
        }
        previous = Some(now);
        if !app.surfaces().any(App::needs_clock) {
            previous = None;
            app.burst = None;
            app.displayed = None;
            let deadline = app.input_deadline();
            #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
            let deadline = deadline
                .into_iter()
                .chain(options.probe.as_ref().and_then(|p| p.deadline()))
                .min();
            wait(
                rx.event(),
                deadline.map(|t| t.saturating_sub(start.elapsed())),
            )?;
        }
    }
    drop(rx);
    drop(app);
    drop(events);
    Ok(())
}
