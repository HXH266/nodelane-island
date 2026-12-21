use super::*;
use crate::spring::Spring;

fn position(rect: Rect, p: Point) -> f32 {
    ((p.x - rect.x) / rect.width).clamp(0., 1.)
}

impl<M: TextMeasurer> Stage<M> {
    fn slider_track(&mut self, hit: &mut Hit) -> Option<(Rect, f32, &mut Spring)> {
        let body = self
            .bodies
            .iter()
            .find(|b| b.id == hit.blob && b.presence == Presence::Live)?;
        self.content.slider(
            body,
            self.reduced,
            hit.owner.as_ref()?,
            hit.slider.as_mut()?,
        )
    }

    pub(super) fn scrub_slider(&mut self, p: Point) {
        self.cursor = Some(p);
        let Some(mut capture) = self.slider.take() else {
            return;
        };
        if let Some((rect, _, spring)) = self.slider_track(&mut capture.hit) {
            spring.target = position(rect, p);
            self.slider = Some(capture);
        } else {
            // 换曲、换代、抢占或隐藏使原动作失效，不能将松手转交给新的 View。
            self.resume_pointer();
            self.feedback();
        }
    }

    fn commit_slider(&mut self, hit: Hit, value: f32) {
        if let (Some(owner), Some((node, path))) = (hit.owner, hit.slider) {
            self.events.push(StageEvent::SliderCommit {
                serial: self.interaction,
                owner,
                node,
                path,
                value,
            });
        }
    }

    pub(super) fn step_slider(&mut self, mut hit: Hit, step: f32) {
        if let Some((_, _, spring)) = self.slider_track(&mut hit) {
            // 连按按目标值累进，不受当前帧距目标还有多远影响。
            let value = (spring.target + step).clamp(0., 1.);
            // 百次 1% 累加的 f32 舍入误差会让末秒读成倒数第二秒。
            let value = if (value - value.round()).abs() < 1e-6 {
                value.round()
            } else {
                value
            };
            if spring.target != value {
                spring.target = value;
                self.commit_slider(hit, value);
            }
        }
    }

    pub(super) fn slider_input(&mut self, input: &Input) -> bool {
        let Some(capture) = &mut self.slider else {
            return false;
        };
        match *input {
            Input::Move(p) => {
                // 按下即定位，但点按、长按和轨道重排都不算拖动。
                if !capture.dragging && self.cursor.is_some_and(|last| last.x != p.x) {
                    capture.dragging = true;
                    self.feedback();
                }
                self.scrub_slider(p);
                return true;
            }
            Input::Wheel { .. } | Input::Down(..) | Input::Leave => return true,
            Input::Up(p) => self.cursor = Some(p),
            Input::CaptureLost
            | Input::CancelInteraction
            | Input::OutsideDown
            | Input::Key(NavigationKey::Escape)
            | Input::EndNavigation => {}
            Input::Reload(ref plugin) => {
                // 重载宽限期内旧画面仍可见，不能等替代快照到达后才释放捕获。
                let owner = capture.hit.owner.as_ref();
                if !matches!(owner, Some(Owner::Activity(id) | Owner::Alert(id)) if &id.plugin == plugin)
                {
                    return false;
                }
            }
            _ => return false,
        }
        if let Some(SliderCapture { mut hit, .. }) = self.slider.take() {
            if let Some((rect, original, spring)) = self.slider_track(&mut hit) {
                if let Input::Up(p) = input {
                    let value = position(rect, *p);
                    spring.target = value;
                    self.commit_slider(hit, value);
                } else {
                    spring.target = original;
                }
            }
            self.resume_pointer();
            self.feedback();
        }
        matches!(
            input,
            Input::Up(_) | Input::CaptureLost | Input::Key(NavigationKey::Escape)
        )
    }
}
