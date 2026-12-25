use super::*;
use crate::{scene::MenuSnapshot, spring::Spring, view::TextStyle};

const PADDING: f32 = 4.;
const ROW_HEIGHT: f32 = 30.;

/// Host-owned actions. Channel edits carry the effective Channel and the intended
/// value so that applying the same request twice is harmless.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Preferences(PreferencesTarget),
    SetResidency(ChannelId, Residency),
    DisableAlerts(ChannelId),
    ReloadPlugin(Arc<str>),
    ReloadAll,
    AutoHideDock(bool),
    DockPosition(DockPosition),
    HideIsland,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Command {
    Host(MenuAction),
    Return(GroupId),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Secondary {
    Return(GroupId),
    OnDemand,
    Always,
    DisableAlerts,
}

impl Secondary {
    fn row(self, channel: &ChannelId) -> (&'static str, Command) {
        match self {
            Self::Return(id) => ("归位到 Dock", Command::Return(id)),
            Self::OnDemand => (
                "设为按需显示",
                Command::Host(MenuAction::SetResidency(
                    channel.clone(),
                    Residency::OnDemand,
                )),
            ),
            Self::Always => (
                "设为常驻",
                Command::Host(MenuAction::SetResidency(channel.clone(), Residency::Always)),
            ),
            Self::DisableAlerts => (
                "关闭此提醒渠道",
                Command::Host(MenuAction::DisableAlerts(channel.clone())),
            ),
        }
    }
}

#[derive(PartialEq, Eq)]
enum Context {
    Plugin {
        name: Arc<str>,
        channel: ChannelId,
        secondary: Option<Secondary>,
    },
    Idle {
        auto_hide: bool,
    },
    Background(Anchor),
}

impl Context {
    fn rows(&self) -> (Vec<Arc<str>>, Vec<Command>) {
        use Command::Host;
        use MenuAction::*;
        use PreferencesTarget::{Home, Settings};
        let mut rows: Vec<(Arc<str>, Command)> = Vec::with_capacity(5);
        let home = ("打开插件与偏好".into(), Host(Preferences(Home)));
        match self {
            Self::Plugin {
                name,
                channel,
                secondary,
            } => {
                rows.push((
                    format!("配置「{name}」…").into(),
                    Host(Preferences(Settings(channel.plugin.clone()))),
                ));
                if let Some(secondary) = secondary {
                    let (label, command) = secondary.row(channel);
                    rows.push((label.into(), command));
                }
                rows.push((
                    "重载此插件".into(),
                    Host(ReloadPlugin(channel.plugin.clone())),
                ));
                rows.push(home);
            }
            Self::Idle { .. } | Self::Background(_) => {
                rows.push(home);
                if let Self::Background(Anchor::Detached(id)) = self {
                    rows.push(("归位到 Dock".into(), Command::Return(*id)));
                }
                rows.push(("重载全部插件".into(), Host(ReloadAll)));
                if let Self::Idle { auto_hide } = self {
                    let label = if *auto_hide {
                        "关闭自动隐藏"
                    } else {
                        "自动隐藏停靠区"
                    };
                    rows.push((label.into(), Host(AutoHideDock(!auto_hide))));
                }
            }
        }
        rows.push(("暂停显示".into(), Host(HideIsland)));
        rows.into_iter().unzip()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RowPress {
    Pointer(usize),
    Key(NavigationKey, usize),
}

pub(super) struct Menu {
    pub(super) target: Hit,
    context: Context,
    pub(super) origin: Point,
    bounds: Rect,
    radius: f32,
    padding: f32,
    labels: Vec<Arc<str>>,
    commands: Vec<Command>,
    selected: Option<usize>,
    pub(super) keyboard_selection: bool,
    press: Option<RowPress>,
    scale: Spring,
    opacity: Spring,
}

impl Menu {
    pub(super) fn pointer_pressed(&self) -> bool {
        matches!(self.press, Some(RowPress::Pointer(_)))
    }

    pub(super) fn place(&mut self, work: Rect, cursor: Option<Point>, text: &impl TextMeasurer) {
        // 打开期间切换主题也要重测，让行高、绘制和命中同步变化。
        let theme = text.theme();
        let style = crate::theme::controls::Controls::get(theme.as_deref()).menu;
        let limit = style.width.unwrap_or(220.).min(work.width.max(0.));
        let mut label_width = 0_f32;
        let mut line = 0_f32;
        for label in &self.labels {
            let size = text.measure(label, TextStyle::Subtitle, limit, 1);
            label_width = label_width.max(size.width);
            line = line.max(size.height);
        }
        let rows = self.labels.len() as f32;
        // 行内与面板各有两侧留白。空间不足时先给每行保留一行文字和一个省略号。
        let mut padding = style.padding.unwrap_or(PADDING);
        if 4. * padding + label_width > limit {
            let ellipsis = text.measure("…", TextStyle::Subtitle, limit, 1);
            padding = padding.min((limit - ellipsis.width).max(0.) / 4.);
        }
        self.padding = padding.min((work.height - rows * line).max(0.) / (2. * (rows + 1.)));
        let padding = self.padding;
        let width = style
            .width
            .unwrap_or(168.)
            .max(label_width + 4. * padding)
            .min(limit);
        let row = style
            .row_height
            .unwrap_or(ROW_HEIGHT)
            .max(line + 2. * padding);
        let height = (rows * row + 2. * padding).min(work.height.max(0.));
        // 首尾行高亮与面板同心，圆角超过半行时会把高亮画出命中轮廓。
        self.radius = style
            .radius
            .unwrap_or(12.)
            .min(width * 0.5)
            .min(self.padding + (height - 2. * self.padding) / (2. * rows));
        self.bounds = Rect::new(
            self.origin
                .x
                .clamp(work.x, (work.right() - width).max(work.x)),
            (self.origin.y + 6.).clamp(work.y, (work.bottom() - height).max(work.y)),
            width,
            height,
        );
        if !self.keyboard_selection {
            self.point_to(cursor);
        }
    }

    fn snapshot(&self) -> MenuSnapshot<'_> {
        let padding = self.padding;
        MenuSnapshot {
            bounds: self.bounds,
            radius: self.radius,
            padding,
            row_height: (self.bounds.height - 2. * padding) / self.labels.len() as f32,
            opacity: self.opacity.value.clamp(0., 1.),
            scale: self.scale.value,
            labels: &self.labels,
            selected: self.selected,
            pressed: self.press.map(|p| match p {
                RowPress::Pointer(i) | RowPress::Key(_, i) => i,
            }),
        }
    }

    pub(super) fn reduce(&mut self, cursor: Option<Point>) {
        self.scale.snap(1.);
        if !self.keyboard_selection {
            self.point_to(cursor);
        }
    }

    pub(super) fn advance(&mut self, dt: f32, style: &Motion<'_>, cursor: Option<Point>) {
        let scale = self.scale.value;
        self.scale
            .advance_scaled(dt, style.springs.menu, style.normalized);
        if self.scale.value != scale && !self.keyboard_selection {
            self.point_to(cursor);
        }
        self.opacity.advance_scaled(
            dt,
            if style.reduced {
                style.springs.reduced_content
            } else {
                style.springs.menu
            },
            style.normalized,
        );
    }

    pub(super) fn settled(&self) -> bool {
        self.scale.is_settled() && self.opacity.is_settled()
    }

    fn point_to(&mut self, point: Option<Point>) {
        let row = point.and_then(|p| self.snapshot().row_at(p));
        if self.selected != row {
            self.press = None;
        }
        self.selected = row;
        self.keyboard_selection = false;
    }
}

impl<M: TextMeasurer> Stage<M> {
    pub fn menu(&self) -> Option<MenuSnapshot<'_>> {
        self.menu.as_ref().map(Menu::snapshot)
    }

    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    pub fn menu_contains(&self, point: Point) -> bool {
        self.menu()
            .is_some_and(|m| m.hit_contour().sdf(point) <= 0.)
    }

    fn menu_context(&self, hit: &Hit) -> Option<Context> {
        let target = self.last_targets.iter().find(|t| t.id == hit.blob)?;
        if !self.allows_input(hit.blob) || self.body(&hit.blob)?.hidden.target == 0. {
            return None;
        }
        let anchor = hit.blob.anchor().parent();
        if let Some(owner) = &hit.owner {
            if !target.segments.iter().any(|s| &s.owner == owner) {
                return None;
            }
            if let Some((channel, policy)) = self.arbiter.channel(owner) {
                let secondary = match (anchor, policy) {
                    // 更多行沿用所属胶囊的归位操作；附着的提醒不属于停放成员。
                    (Anchor::Detached(id), ChannelPolicy::Activity { .. }) => {
                        Some(Secondary::Return(id))
                    }
                    (_, ChannelPolicy::Activity { resident }) => Some(match resident {
                        Residency::Always => Secondary::OnDemand,
                        Residency::OnDemand => Secondary::Always,
                        Residency::Off => return None,
                    }),
                    (
                        _,
                        ChannelPolicy::Alert {
                            level: InterruptionLevel::Peek,
                            ..
                        },
                    ) => Some(Secondary::DisableAlerts),
                    _ => None,
                };
                let name = self.arbiter.plugin_name(&channel.plugin).clone();
                return Some(Context::Plugin {
                    name,
                    channel,
                    secondary,
                });
            }
        }
        Some(
            if hit.blob.dock() && target.segments.is_empty() && !target.anchor {
                Context::Idle {
                    auto_hide: self.auto_hide_dock,
                }
            } else {
                Context::Background(anchor)
            },
        )
    }

    pub(super) fn open_menu(&mut self, mut target: Hit, origin: Point, keyboard: bool) {
        // A blank part of the current anchor still belongs to its attachment.
        if target.owner.is_none()
            && let BlobId::Anchor(a) = target.blob
            && let Some(body) = self
                .body(&BlobId::Expanded(a))
                .filter(|b| b.presence == Presence::Live)
        {
            target.blob = body.id;
            target.owner.clone_from(&body.owner);
        }
        let Some(context) = self.menu_context(&target) else {
            return;
        };
        let (labels, commands) = context.rows();
        let mut menu = Menu {
            target,
            context,
            origin,
            bounds: Rect::default(),
            radius: 0.,
            padding: 0.,
            labels,
            commands,
            selected: keyboard.then_some(0),
            keyboard_selection: keyboard,
            press: None,
            scale: Spring::with_velocity(if self.reduced { 1. } else { 0.94 }, 1., 0.),
            opacity: Spring::with_velocity(0., 1., 0.),
        };
        menu.place(self.monitor_at(origin).1.work, Some(origin), &self.measurer);
        self.menu = Some(menu);
        self.hover = None;
        self.hover_at = None;
        self.hold_reading();
        self.feedback();
        self.dirty = true;
    }

    pub(super) fn reflow_menu(&mut self) {
        if let Some(mut menu) = self.menu.take() {
            menu.place(
                self.monitor_at(menu.origin).1.work,
                self.cursor,
                &self.measurer,
            );
            self.menu = Some(menu);
            self.dirty = true;
        }
    }

    fn dismiss_menu(&mut self) {
        self.menu = None;
        self.dirty = true;
        self.resume_pointer();
    }

    pub(super) fn reconcile_menu(&mut self) {
        if let Some(menu) = &self.menu
            && self.menu_context(&menu.target).as_ref() != Some(&menu.context)
        {
            self.dismiss_menu();
        }
    }

    fn activate_row(&mut self, row: usize) {
        let menu = self
            .menu
            .as_ref()
            .expect("activated row belongs to open menu");
        let anchor = menu.target.blob.anchor().parent();
        let command = menu.commands[row].clone();
        self.dismiss_menu();
        match command {
            Command::Return(group) => self.return_to_dock(group),
            Command::Host(action) => self.host_action(action, anchor),
        }
    }

    pub(super) fn host_action(&mut self, action: MenuAction, anchor: Anchor) {
        if self.navigating() && matches!(action, MenuAction::Preferences(_)) {
            self.exit_interaction();
            self.close_at(anchor);
        }
        self.events.push(StageEvent::Menu(action));
    }

    /// Consume input above every Blob. No release can fall through to the
    /// underlying Segment or Button after dismissing the menu.
    pub(super) fn menu_input(&mut self, input: &Input) -> bool {
        let menu = self
            .menu
            .as_mut()
            .expect("menu input requires an open menu");
        let before = (menu.selected, menu.press);
        match *input {
            Input::Move(p) | Input::Wheel { point: p, .. } => {
                if self.cursor != Some(p)
                    && (!menu.keyboard_selection || matches!(input, Input::Move(_)))
                {
                    menu.point_to(Some(p));
                }
                self.cursor = Some(p);
            }
            Input::Leave => {
                self.cursor = None;
                if !menu.keyboard_selection {
                    menu.point_to(None);
                }
            }
            Input::Down(p, gesture) => {
                self.cursor = Some(p);
                if menu.snapshot().hit_contour().sdf(p) > 0. {
                    self.dismiss_menu();
                    return true;
                }
                menu.point_to(Some(p));
                menu.press = menu
                    .selected
                    .filter(|_| gesture != Gesture::Right)
                    .map(RowPress::Pointer);
            }
            Input::Up(p) => {
                self.cursor = Some(p);
                let press = menu.press.take();
                menu.point_to(Some(p));
                if let Some(RowPress::Pointer(row)) = press
                    && menu.selected == Some(row)
                {
                    self.activate_row(row);
                    return true;
                }
            }
            Input::CaptureLost => menu.press = None,
            Input::Key(NavigationKey::Escape) if self.navigation.is_none() => {
                self.dismiss_menu();
                return true;
            }
            // 导航期间由导航会话统一收起展开体、菜单和焦点环。
            Input::Key(NavigationKey::Escape | NavigationKey::Preferences) => return false,
            Input::Key(key) => match key {
                NavigationKey::Down
                | NavigationKey::Tab
                | NavigationKey::Up
                | NavigationKey::BackTab => {
                    let reverse = matches!(key, NavigationKey::Up | NavigationKey::BackTab);
                    menu.selected =
                        Some(navigation::cycle(menu.selected, menu.labels.len(), reverse));
                    menu.keyboard_selection = true;
                    menu.press = None;
                }
                NavigationKey::Enter | NavigationKey::Space => {
                    menu.keyboard_selection = true;
                    menu.press = menu.selected.map(|row| RowPress::Key(key, row));
                }
                _ => {}
            },
            Input::KeyUp(key) => {
                if let Some(RowPress::Key(held, row)) = menu.press
                    && held == key
                {
                    self.activate_row(row);
                    return true;
                }
            }
            _ => return false,
        }
        self.dirty |= before != (menu.selected, menu.press);
        true
    }
}
