use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowMode {
    Fullscreen,
    Maximized,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HidePolicy {
    pub fullscreen: bool,
    pub maximized: bool,
    /// 允许活动请求暂停所在胶囊的自动隐藏。
    pub keep_visible_during_activity: bool,
    /// 开启后将岛的窗口排除在截图与屏幕捕获之外。
    pub screenshot: bool,
    pub fullscreen_allowlist: Arc<[String]>,
    pub maximized_allowlist: Arc<[String]>,
}

impl Default for HidePolicy {
    fn default() -> Self {
        Self {
            fullscreen: true,
            maximized: false,
            keep_visible_during_activity: true,
            screenshot: false,
            fullscreen_allowlist: Arc::default(),
            maximized_allowlist: Arc::default(),
        }
    }
}

/// 平台按当前窗口模式匹配白名单，命中时和普通窗口一样处理。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Foreground {
    #[default]
    Normal,
    Fullscreen,
    Maximized,
}

impl HidePolicy {
    /// 只匹配完整的可执行文件名。配置和选择器共用同一规则，不存路径或通配符。
    pub fn app_name(name: &str) -> Option<String> {
        let (stem, ext) = name.rsplit_once('.')?;
        if stem.trim().is_empty()
            || !ext.eq_ignore_ascii_case("exe")
            || name.encode_utf16().count() > 255
            || name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
            || name.chars().any(char::is_control)
        {
            return None;
        }
        // 少数字符转小写会变长，写出的名字也必须能通过同一校验。
        let name = name.to_lowercase();
        (name.encode_utf16().count() <= 255).then_some(name)
    }

    pub fn hides_island(&self, foreground: Foreground) -> bool {
        self.fullscreen && foreground == Foreground::Fullscreen
    }
}

impl<M: TextMeasurer> Stage<M> {
    pub fn hide_policy(&self) -> &HidePolicy {
        &self.hide_policy
    }

    fn dock_on_work_edge(&self) -> bool {
        self.edge(Anchor::Dock).is_some() && self.taskbar_slot().is_none()
    }

    pub(super) fn foreground_effect(&self, foreground: Foreground) -> Foreground {
        let policy = &self.hide_policy;
        match foreground {
            Foreground::Fullscreen if !policy.fullscreen => Foreground::Normal,
            Foreground::Maximized if !policy.maximized || !self.dock_on_work_edge() => {
                Foreground::Normal
            }
            _ => foreground,
        }
    }

    pub(super) fn can_hide_dock(&self) -> bool {
        self.auto_hide_dock && self.edge(Anchor::Dock).is_some()
            || self.foreground_effect(self.foreground) == Foreground::Maximized
    }

    pub(super) fn observe_foreground(&mut self, next: Foreground) {
        // 自由停放和任务栏内只对全屏隐藏防抖，避免到期后误收起刚贴边的 Dock。
        if next == self.foreground
            || !self.dock_on_work_edge()
                && !self.hide_policy.hides_island(next)
                && !self.hide_policy.hides_island(self.foreground)
        {
            self.foreground = next;
            self.foreground_edge = None;
        } else if self
            .foreground_edge
            .is_none_or(|(pending, _)| pending != next)
        {
            // 位置通知可能连续到达，相同目标不延期。
            self.foreground_edge =
                Some((next, self.now.saturating_add(Duration::from_millis(150))));
        }
    }

    pub(super) fn update_visibility(&mut self) {
        // 最大化只收起 Dock，不进入 Hidden，也不打断提醒或临时岛。
        let visibility = if self.manual_hidden {
            Visibility::Paused
        } else if self.hide_policy.hides_island(self.foreground) {
            Visibility::Fullscreen
        } else {
            Visibility::Visible
        };
        let changed = visibility != self.arbiter.visibility();
        if changed {
            self.last_targets.clear();
            if visibility != Visibility::Visible {
                self.next_interaction();
                self.button_press = None;
                self.exit_interaction();
                self.release(false);
                self.stationary_click = None;
                self.hover = None;
                self.hover_at = None;
                self.dwell = None;
                self.awaiting_pointer.clear();
                self.collapse_at.clear();
                self.wheel_delta = 0;
                self.wheel_deadlines.clear();
                self.pressed = None;
            }
            self.arbiter.set_visibility(visibility, self.now);
            // 完全隐藏时只留保底吸附区；穿透或恢复时按各锚点的实际单元重排。
            if !self.concealed() && !self.placements.is_empty() {
                self.update_parking();
            }
        }
        // 前台应用切入最大化时直接收成黑条，唤出后沿用移出计时。
        let bar = self.dock_hide.is_bar() && self.can_hide_dock()
            || self.foreground_effect(self.foreground) == Foreground::Maximized
                && !self.holds_capsule(Anchor::Dock);
        if bar != self.dock_hide.is_bar() {
            self.dock_hide = if bar {
                AutoHide::Bar(None)
            } else {
                AutoHide::Visible
            };
        } else if !changed && !self.any_bar() {
            // 只有黑条需要试排，配置热更新可能同时开放贴边分组的保持显示请求。
            self.update_auto_hide();
            return;
        }
        self.sync(None);
    }
}
