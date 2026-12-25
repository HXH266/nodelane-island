use super::*;
use island_core::{
    activity::{TransientAnchor, TransientSnapshot},
    view::Rect,
};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint, MonitorFromRect};

pub(super) struct Transient {
    retiring: bool,
    origin: RECT,
    pub(super) window: App,
}

impl Transient {
    fn local_origin(&self) -> Rect {
        // 命中取像素中心，定位取整像素。半像素锚点会使弹簧的浮点误差变成整窗 1 px 跳动。
        let d = self.window.display;
        let r = self.origin;
        Rect::new(
            (r.left as f32 - d.rect.left as f32) / d.scale,
            (r.top as f32 - d.rect.top as f32) / d.scale,
            (r.right - r.left) as f32 / d.scale,
            (r.bottom - r.top) as f32 / d.scale,
        )
    }
}

fn monitor(origin: RECT) -> HMONITOR {
    // SAFETY: 传入本线程保存的物理像素边界。跨屏矩形取相交面积最大的显示器。
    unsafe {
        if origin.left == origin.right && origin.top == origin.bottom {
            MonitorFromPoint(
                POINT {
                    x: origin.left,
                    y: origin.top,
                },
                MONITOR_DEFAULTTONULL,
            )
        } else {
            MonitorFromRect(&origin, MONITOR_DEFAULTTONULL)
        }
    }
}

impl App {
    pub(super) fn surfaces(&self) -> impl Iterator<Item = &Self> {
        std::iter::once(self).chain(self.transient.as_ref().map(|t| &t.window))
    }

    pub(super) fn project_source(&self, r: Rect) -> RECT {
        // 多屏 Stage 的横坐标是拼接后的 DIP，必须按来源簇投影，不能套用 Dock 的 DPI。
        let (base, p) = self.desktop.as_ref().map_or_else(
            || (self.display.rect, Projection::local(self.display.scale)),
            |d| (d.rect, d.project(r.midpoint().x, false)),
        );
        let x = |v: f32| base.left + p.x + (v * p.scale).round() as i32;
        let y = |v: f32| base.top + p.y + (v * p.scale).round() as i32;
        RECT {
            left: x(r.x),
            top: y(r.y),
            right: x(r.right()),
            bottom: y(r.bottom()),
        }
    }

    fn transient_origin(&self, snapshot: &TransientSnapshot) -> Result<RECT, Error> {
        let missing = Error::Check("transient anchor unavailable");
        match &snapshot.anchor {
            TransientAnchor::Dock | TransientAnchor::Activity(_) => self
                .stage
                .transient_source(&snapshot.anchor)
                .map(|r| self.project_source(r))
                .ok_or(missing),
            TransientAnchor::ScreenRect {
                left,
                top,
                right,
                bottom,
            } => Ok(RECT {
                left: *left,
                top: *top,
                right: *right,
                bottom: *bottom,
            }),
            TransientAnchor::Pointer | TransientAnchor::WorkArea { .. } => {
                let p = if matches!(snapshot.initial, TransientStart::Command { .. }) {
                    self.command_pointer
                } else {
                    cursor_position()
                }
                .ok_or(missing)?;
                Ok(RECT {
                    left: p.x,
                    top: p.y,
                    right: p.x,
                    bottom: p.y,
                })
            }
        }
    }

    pub(super) fn publish_transient(&mut self, snapshot: Box<TransientSnapshot>, now: Duration) {
        let granted = match snapshot.initial {
            TransientStart::Command { generation, serial } => {
                self.allow_command(&snapshot.id, generation, serial)
            }
            TransientStart::Expanded(serial) => self.stage.take_expansion(serial),
            TransientStart::Compact => true,
        };
        // 先准备好目标屏上的非激活窗口。过期请求、显示器离线或建窗失败都保留原界面。
        let id = snapshot.id.clone();
        if granted
            && !self
                .transient
                .as_ref()
                .is_some_and(|t| t.window.stage.pointer_captured())
            && self.stage.allows_transient(&snapshot, now)
        {
            match self.open_transient(snapshot, now) {
                Ok(Some(t)) => {
                    // 交接不打断同一段 Esc 监听；复核后到达的按键仍能关闭新窗口。
                    self.transient = Some(t);
                    if self.backdrop {
                        // 试绘不取样；临时岛显示前，所有窗口须共同通过自排除。
                        self.set_backdrop(true);
                    }
                    return;
                }
                Ok(None) => return,
                Err(error) => {
                    if matches!(&error, Error::Windows(e) if device_loss(e)) {
                        self.discard_renderer();
                    }
                    tracing::warn!(%error, "transient window unavailable");
                }
            }
        }
        self.stage.queue_command(StageEvent::TransientEnded(id));
    }

    fn open_transient(
        &mut self,
        snapshot: Box<TransientSnapshot>,
        now: Duration,
    ) -> Result<Option<Box<Transient>>, Error> {
        let origin = self.transient_origin(&snapshot)?;
        let target = monitor(origin);
        if target.is_invalid() {
            return Err(Error::Check("transient monitor unavailable"));
        }
        let mut window = Self::on_monitor(self.testing(), target, self.scale)?;
        if self.transient_hidden(window.display.rect) {
            return Err(Error::Check("transient monitor hidden"));
        }
        // 临时岛可能先于主窗首帧发布，仍由主窗创建设备并管理桌面取样。
        if self.renderer.is_none() {
            self.create_renderer()?;
        }
        if !self.backdrop {
            window.apply_screenshot_hide(self.stage.hide_policy().screenshot);
        }
        window.create_sibling(self.renderer.as_ref().expect("主窗设备已就绪"))?;
        // 在隐藏窗口完成试绘和空命中区校验。准备失败时原窗口和输入钩子仍然有效。
        window
            .region
            .update(&window.input_window, window.display, &Frame::default())?;
        let mut t = Box::new(Transient {
            retiring: false,
            origin,
            window,
        });
        let origin = t.local_origin();
        let anchor = snapshot.anchor.clone();
        let renderer = t.window.renderer.as_mut().expect("临时窗已备好渲染器");
        if !self.stage.try_publish_transient(
            &mut t.window.stage,
            snapshot,
            origin,
            now,
            |stage| {
                renderer.draw_desktop(stage, None, None, None)?;
                #[cfg(test)]
                if let Some(after) = tests::AFTER_TRANSIENT_DRAW.take() {
                    after();
                }
                Ok::<_, Error>(
                    !pending_gesture(self.hook.as_ref())
                        && !self
                            .foreground
                            .as_ref()
                            .is_some_and(foreground::Watcher::take_switch),
                )
            },
        )? {
            return Ok(None);
        }
        if let Some(rect) = self.stage.transient_source(&anchor) {
            t.origin = self.project_source(rect);
        }
        Ok(Some(t))
    }

    fn discard_transient(&mut self, now: Duration) {
        if self.stage.transient().is_some() {
            self.stage.dismiss_transient(now);
            if !self.stage.needs_escape() {
                self.hook = None;
            }
        }
        self.transient = None;
    }

    pub(super) fn transient_failed(&mut self, error: Error, now: Duration) {
        tracing::warn!(%error, "transient window unavailable");
        self.discard_transient(now);
    }

    fn transient_hidden(&self, rect: RECT) -> bool {
        let policy = self.stage.hide_policy();
        self.foreground.is_some()
            && policy.fullscreen
            && policy
                .hides_island(foreground::observe(keyboard::foreground_window(), rect, policy).0)
    }

    pub(super) fn check_transient_visibility(&mut self, now: Duration) {
        if self
            .transient
            .as_ref()
            .is_some_and(|t| self.transient_hidden(t.window.display.rect))
        {
            self.discard_transient(now);
        }
    }

    pub(super) fn sync_transient(&mut self, now: Duration) {
        let Some(t) = &mut self.transient else { return };
        let origin = t.local_origin();
        let w = &mut t.window;
        if t.retiring {
            self.stage.sync_transient_theme(&mut w.stage, now);
        } else if self.stage.sync_transient(&mut w.stage, origin, now) {
            // 主窗快捷键可以展开另一岛，但不能在临时岛仍持有键盘时再挂载 EDIT。
            self.stage.cancel_autofocus();
        } else {
            t.retiring = true;
            // 其他岛的更多仍使用同一代 Esc 监听；普通外按监听由主窗复核范围。
            if !self.stage.needs_escape() {
                self.hook = None;
            }
            // HWND 隐藏后系统可能另选前台，先按原编辑会话归还焦点。
            w.editor = None;
            w.keyboard_focus = None;
            w.input_window.visible(false);
        }
        if t.retiring
            && (!w.windows_visible || w.stage.frame().blobs.iter().all(|b| b.opacity == 0.))
        {
            self.transient = None;
            return;
        }
        if (w.captured.is_some() || w.stage.editing() || w.keyboard_focus.is_some())
            && let Err(error) = w.sync_hook(now)
        {
            self.transient_failed(error, now);
        } else if w.keyboard_focus.is_some() {
            // 单击借焦点后，下一条消息就可能是本次前台切换；立即撤销主窗旧的 Esc 监听。
            self.hook = None;
        }
    }

    pub(super) fn transient_message(&mut self, msg: &MSG, now: Duration) {
        let Some(t) = &mut self.transient else { return };
        let w = &mut t.window;
        let result = if msg.message == ENVIRONMENT
            && (msg.hwnd == w.render_window.0 || msg.hwnd == self.render_window.0)
        {
            let reason = msg.wParam.0 as u32;
            let target = monitor(t.origin);
            if reason == WM_WTSSESSION_CHANGE || target != w.target {
                return self.discard_transient(now);
            }
            Display::on(target)
                .map_err(Error::from)
                .and_then(|display| w.apply_display(target, display, now))
                .and_then(|()| w.restore_positions(reason))
        } else if msg.hwnd == w.input_window.0 && !t.retiring {
            w.pointer_message(msg, now)
        } else {
            return;
        };
        if let Err(error) = result {
            self.transient_failed(error, now);
        } else {
            self.sync_transient(now);
        }
    }
}
