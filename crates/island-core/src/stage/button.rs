use super::*;
use crate::view::Button;
use std::sync::Weak;

const HOLD_DELAY: Duration = Duration::from_millis(500);

/// 首次长按是已提交的动作；后续连发只在原手势存活时有效，慢插件不能在松手后补发。
#[derive(Clone, Debug)]
pub struct ButtonRepeat(Weak<()>);

impl ButtonRepeat {
    pub fn active(&self) -> bool {
        self.0.strong_count() != 0
    }
}

impl PartialEq for ButtonRepeat {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

pub(super) struct ButtonPress {
    pub hit: Hit,
    pub key: Option<NavigationKey>,
    pub next: Option<Duration>,
    hold: ButtonHold,
    fired: bool,
    lifetime: Option<Arc<()>>,
}

impl<M: TextMeasurer> Stage<M> {
    fn control_paint(&self, hit: &Hit) -> Option<&Paint> {
        let (id, path) = hit.control()?;
        let target = self.last_targets.iter().find(|t| t.id == hit.blob)?;
        let segment = target
            .segments
            .iter()
            .find(|s| Some(&s.owner) == hit.owner.as_ref())?;
        segment.layout.primitives.iter().find_map(|p| {
            (&p.id == id
                && p.path.same_scope(path)
                && p.opacity > 0.
                && p.paint.interactive()
                && self.content.current_page(&segment.owner, p))
            .then_some(&p.paint)
        })
    }

    fn button_options(&self, hit: &Hit) -> Option<&Button> {
        hit.button.as_ref()?;
        match self.control_paint(hit)? {
            Paint::Button(b) => Some(b),
            _ => None,
        }
    }

    /// 保留目标布局中的按钮信息，键盘焦点可以先于入场墨迹到位。
    pub fn focused_button(&self) -> Option<&Button> {
        let nav = self.navigation.as_ref()?;
        if self.menu_open() || self.page_drag_blob() == Some(nav.focus.blob) {
            return None;
        }
        self.button_options(&nav.focus)
            .or(nav.anchor_button.as_ref())
    }

    /// 读屏只取当前能接收键盘操作的焦点。命中身份用于区分同名、同值的相邻项。
    pub fn focused_control(&mut self) -> Option<(&Hit, Paint)> {
        let nav = self.navigation.as_ref()?;
        let hit = &nav.focus;
        // 指针按下到释放期间导航键暂停，包含翻页和滑块拖动的临时预览。
        if self.menu_open()
            || self.pointer_captured()
            || hit.control().is_none() && nav.anchor_button.is_none()
        {
            return None;
        }
        // 与激活共用当前帧的可见性、代次和最上层命中检查，不能用焦点环的预定位。
        let (contour, ..) = self.focus_contour(hit, false)?;
        if hit.blob.more() && !self.more_ready(hit.blob) {
            return None;
        }
        if hit.control().is_none() && matches!(hit.owner, Some(Owner::Alert(_))) {
            // 提醒本体没有独立图元；与键盘激活一样，允许同一提醒的可用子项证明本体可见。
            hit.alert_action(&self.arbiter)?;
            let visible = |p| {
                let front = self.hit_test(p)?;
                (!front.blocked && front.blob == hit.blob && front.owner == hit.owner)
                    .then_some(true)
            };
            if contour.rect().capsule_radius() <= 0.
                || !self.alert_ready(hit)
                || !navigation::contour_hit(contour, visible, || None)
            {
                return None;
            }
        }
        let paint = match self.control_paint(hit) {
            Some(p @ (Paint::Button(_) | Paint::Choice(_) | Paint::Toggle(_))) => p.clone(),
            Some(Paint::Slider(progress)) => {
                // 方向键按目标值累进，回传或拒绝也会重设目标；不读弹簧途中的每帧位置。
                let mut progress = *progress;
                let body = self.bodies.iter().find(|b| b.id == hit.blob)?;
                let (_, _, spring) = self.content.slider(
                    body,
                    self.reduced,
                    hit.owner.as_ref()?,
                    &mut hit.slider.clone()?,
                )?;
                progress.value = spring.target;
                Paint::Slider(progress)
            }
            _ => Paint::Button(nav.anchor_button.clone()?),
        };
        Some((hit, paint))
    }

    pub(super) fn holding_pointer(&self) -> bool {
        self.button_press.as_ref().is_some_and(|p| p.key.is_none())
    }

    pub(super) fn begin_button_press(
        &mut self,
        hit: &Hit,
        key: Option<NavigationKey>,
        at: Duration,
    ) -> bool {
        let Some(hold) = self.button_options(hit).and_then(|b| b.hold) else {
            return false;
        };
        self.events.reserve(1);
        self.button_press = Some(ButtonPress {
            hit: hit.clone(),
            key,
            next: Some(at.saturating_add(HOLD_DELAY)),
            hold,
            fired: false,
            lifetime: hold.repeat_ms.map(|_| Arc::new(())),
        });
        true
    }

    pub(super) fn cancel_button(&mut self) {
        if self.holding_pointer() {
            self.pressed = None;
        }
        if self.button_press.take().is_some() {
            self.feedback();
        }
    }

    pub(super) fn reconcile_button(&mut self) {
        if let Some(press) = &self.button_press
            && (self.button_options(&press.hit).and_then(|b| b.hold) != Some(press.hold)
                || press.key.is_some()
                    && self.navigation.as_ref().map(|n| &n.focus) != Some(&press.hit))
        {
            self.cancel_button();
        }
    }

    fn held_hit(&self, press: &ButtonPress) -> Option<Hit> {
        // 稳定 Key 可以重排。到期和松手都复核真实可见性，按当前路径投递。
        let hit = if press.key.is_some() {
            self.navigation
                .as_ref()
                .map(|n| &n.focus)
                .filter(|h| self.focus_contour(h, false).is_some())
                .cloned()
        } else {
            self.cursor.and_then(|p| self.hit_test(p))
        };
        hit.filter(|h| *h == press.hit)
    }

    pub(super) fn expire_button(&mut self, released_at: Option<Duration>) {
        let Some(press) = &self.button_press else {
            return;
        };
        // 抬起只补实际松手前到期的首次长按；场景时钟可能已被同批其他消息推进。
        let through = match released_at {
            Some(_) if press.fired => return,
            Some(at) => at,
            None => self.now.min(self.input_through),
        };
        if press.next.is_none_or(|at| at > through) {
            return;
        }
        let Some(hit) = self.held_hit(press) else {
            self.cancel_button();
            return;
        };
        let (Some(owner), Some((node, path))) = (hit.owner, hit.button) else {
            return;
        };
        let press = self.button_press.as_mut().expect("已复核的按钮按压");
        let repeat = if press.fired {
            press
                .lifetime
                .as_ref()
                .map(|life| ButtonRepeat(Arc::downgrade(life)))
        } else {
            None
        };
        press.fired = true;
        press.next = press
            .hold
            .repeat_ms
            .and_then(|ms| self.now.checked_add(Duration::from_millis(ms.get().into())));
        self.events.push(StageEvent::ButtonHold {
            serial: self.interaction,
            owner: owner.clone(),
            node,
            path,
            hold: press.hold,
            repeat,
        });
        if let Owner::Alert(id) = owner {
            self.cancel_button();
            self.arbiter.finish(&id, AlertEndReason::User, self.now);
            self.sync(None);
        }
    }

    pub(super) fn release_button(&mut self, at: Duration) {
        self.expire_button(Some(at));
        let Some(press) = self.button_press.take() else {
            return;
        };
        if press.key.is_none() {
            self.pressed = None;
        }
        if !press.fired
            && let Some(hit) = self.held_hit(&press)
        {
            self.activate_hit(hit, None, true);
        } else {
            self.feedback();
        }
    }

    pub(super) fn button_input(&mut self, input: &Input, at: Duration) -> bool {
        let Some(press) = &self.button_press else {
            return false;
        };
        match input {
            Input::KeyUp(key) if press.key == Some(*key) => {
                self.release_button(at);
                return true;
            }
            Input::Key(key) if press.key == Some(*key) => return true,
            Input::Key(NavigationKey::Escape) if press.key.is_none() => {
                self.cancel_button();
                return true;
            }
            Input::Key(_) if press.key.is_some() => {}
            Input::Wheel { point, .. }
                if self.has_pages(press.hit.blob)
                    && self
                        .frame
                        .hit(*point)
                        .is_some_and(|b| b.id == press.hit.blob) => {}
            Input::Reload(plugin) | Input::Unload(plugin) if matches!(&press.hit.owner, Some(Owner::Activity(id) | Owner::Alert(id)) if &id.plugin == plugin) =>
                {}
            Input::CancelInteraction
            | Input::OutsideDown
            | Input::CaptureLost
            | Input::EndNavigation
            | Input::Down(..)
            | Input::Hidden(true) => {}
            _ => return false,
        }
        self.cancel_button();
        false
    }
}
