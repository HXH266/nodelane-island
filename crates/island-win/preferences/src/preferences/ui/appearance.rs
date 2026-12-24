use super::*;
use crate::{native, preferences::Panel};
use gpui_component::{Theme, ThemeMode};
use island_core::{prefs::PrefsTone, view::Color};
use windows::{
    Foundation::TypedEventHandler,
    UI::ViewManagement::{UIColorType, UISettings},
    Win32::System::WinRT::RoActivateInstance,
    core::{HSTRING, Interface, RuntimeName},
};

#[derive(Clone, Copy)]
pub struct Colors {
    pub dark: bool,
    pub bg: Hsla,
    pub nav: Hsla,
    pub section: Hsla,
    pub elevated: Hsla,
    pub stage: Hsla,
    pub hover: Hsla,
    pub pressed: Hsla,
    pub line: Hsla,
    pub text: Hsla,
    pub secondary: Hsla,
    pub disabled: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub positive: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
}

pub fn color(value: Color) -> Hsla {
    rgba(u32::from_be_bytes([value.r, value.g, value.b, value.a])).into()
}

pub fn tint(ink: Hsla) -> Hsla {
    ink.opacity(0.10)
}

pub(super) fn disabled_track(t: &Theme) -> Hsla {
    t.foreground.opacity(0.32)
}

pub(super) fn drawer_shadow() -> BoxShadow {
    BoxShadow::new(px(-3.), px(0.), black().opacity(0.14)).blur_radius(px(18.))
}

impl Colors {
    pub fn new(dark: bool, accent: Option<Color>) -> Self {
        let shade = |light, deep| rgba(if dark { deep } else { light }).into();
        let accent = accent.unwrap_or(Color::rgb(if dark { 0x60cdff } else { 0x0067c0 }));
        Self {
            dark,
            bg: shade(0xf1f4f9ff, 0x191c22ff),
            nav: shade(0xe9eef6ff, 0x14171cff),
            section: shade(0xffffffff, 0x262b33ff),
            elevated: shade(0xffffffff, 0x2c2d31ff),
            stage: shade(0xe9edf3ff, 0x18191cff),
            hover: shade(0x10204a0b, 0xffffff11),
            pressed: shade(0x10204a13, 0xffffff1c),
            line: shade(0x273c5e30, 0xffffff2b),
            text: shade(0x18191bff, 0xf6f6f6ff),
            secondary: shade(0x515762ff, 0xc1c5cdff),
            disabled: shade(0x191c2266, 0xffffff63),
            accent: color(accent),
            // 自定义强调色也要保证按钮上的文字有足够对比度。
            on_accent: if accent.contrast_on_black() >= 4.58 {
                black()
            } else {
                white()
            },
            positive: shade(0x0f7434ff, 0x6ccb5fff),
            warning: shade(0x985300ff, 0xffce69ff),
            danger: shade(0xbc1d2cff, 0xff999fff),
        }
    }

    pub fn tone(self, tone: PrefsTone) -> Hsla {
        match tone {
            PrefsTone::Neutral => self.secondary,
            PrefsTone::Accent => self.accent,
            PrefsTone::Positive => self.positive,
            PrefsTone::Warning => self.warning,
            PrefsTone::Destructive => self.danger,
        }
    }

    pub fn floating(self, el: Div) -> Div {
        el.bg(self.elevated).shadow_sm()
    }

    pub(super) fn scrim(self) -> Hsla {
        black().opacity(if self.dark { 0.32 } else { 0.09 })
    }

    pub(super) fn tile_colors(self, id: &str) -> (Hsla, Hsla) {
        // 图标色相只跟随稳定 ID，重排、切源和打开详情时保持一致。
        const HUES: [f32; 7] = [211., 171., 269., 19., 334., 227., 151.];
        let hue = HUES[key(id) as usize % HUES.len()];
        let ink = hsla(hue / 360., 0.83, if self.dark { 0.73 } else { 0.42 }, 1.);
        (
            ink,
            if self.dark {
                ink.opacity(0.17)
            } else {
                tint(ink)
            },
        )
    }

    pub fn apply(self, cx: &mut App) {
        Theme::change(
            if self.dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            },
            None,
            cx,
        );
        // update 同步组件库的背景令牌和 gpui-base 的主题，直接改全局字段会留下上一套状态色。
        Theme::update(cx, |t| {
            t.font_family = typography::FONTS.ui.into();
            t.mono_font_family = typography::FONTS.mono.into();
            t.font_size = typography::BODY;
            t.mono_font_size = typography::CODE;
            t.radius = radius::CONTROL;
            t.radius_lg = radius::CARD;
            t.shadow = false;
            t.focus_ring = true;
            t.background = self.bg;
            t.foreground = self.text;
            t.muted = self.hover;
            t.muted_foreground = self.secondary;
            t.border = self.line;
            t.input = self.line;
            t.ring = self.accent;
            t.caret = self.text;
            t.selection = self.accent.opacity(0.28);
            t.popover = self.elevated;
            t.popover_foreground = self.text;
            t.colors.list = self.elevated;
            t.list_hover = self.hover;
            t.list_active = self.pressed;
            t.list_active_border = self.accent;
            t.list_highlight_foreground = self.accent;
            t.tab_bar_segmented = if self.dark {
                black().opacity(0.28)
            } else {
                self.pressed.opacity(0.75)
            };
            t.secondary_foreground = self.text;
            t.accent = self.hover;
            t.accent_foreground = self.text;
            t.primary = self.accent;
            t.primary_foreground = self.on_accent;
            let shade = if self.on_accent == white() {
                black()
            } else {
                white()
            };
            t.primary_hover = self.accent.blend(shade.opacity(0.06));
            t.primary_active = self.accent.blend(shade.opacity(0.14));
            t.button = self.elevated;
            t.button_foreground = self.text;
            t.button_hover = self.elevated.blend(self.hover);
            t.button_active = self.elevated.blend(self.pressed);
            t.button_primary = self.accent;
            t.button_primary_foreground = self.on_accent;
            t.button_primary_hover = t.primary_hover;
            t.button_primary_active = t.primary_active;
            t.switch = self.accent;
            t.switch_thumb = self.on_accent;
            t.slider_bar = self.accent;
            t.slider_thumb = self.accent;
            t.success = self.positive;
            t.warning = self.warning;
            t.danger = self.danger;
            t.danger_foreground = if self.dark { black() } else { white() };
            t.danger_hover = self.danger.opacity(0.9);
            t.danger_active = self.danger.opacity(0.8);
            t.button_danger = t.danger;
            t.button_danger_foreground = t.danger_foreground;
            t.button_danger_hover = t.danger_hover;
            t.button_danger_active = t.danger_active;
        });
    }
}

fn system(window: &Window, settings: Option<&UISettings>, cx: &mut App) -> Colors {
    let dark = matches!(
        window.appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    );
    let kind = if dark {
        UIColorType::AccentLight2
    } else {
        UIColorType::AccentDark1
    };
    let accent = settings
        .and_then(|s| s.GetColorValue(kind).ok())
        .map(|v| Color {
            r: v.R,
            g: v.G,
            b: v.B,
            a: 255,
        });
    let colors = Colors::new(dark, accent);
    colors.apply(cx);
    colors
}

pub(in crate::preferences) fn observe_system(
    window: &mut Window,
    cx: &mut Context<Panel>,
) -> Colors {
    // SAFETY: 每个窗口在自己的 WinRT 单元内激活实例；关窗取消订阅，不跨单元缓存工厂。
    let settings = unsafe { RoActivateInstance(&HSTRING::from(UISettings::NAME)) }
        .and_then(|s| s.cast::<UISettings>())
        .ok();
    let colors = system(window, settings.as_ref(), cx);
    // 同一外观下改色或切换动画也会发系统事件，合并后再回 GPUI 线程读取。
    let (tx, rx) = async_channel::bounded(1);
    if let Some(ui) = settings.clone() {
        let palette = tx.clone();
        let a = ui.ColorValuesChanged(&TypedEventHandler::new(move |_, _| {
            let _ = palette.try_send(());
            Ok(())
        }));
        let b = ui.AnimationsEnabledChanged(&TypedEventHandler::new(move |_, _| {
            let _ = tx.try_send(());
            Ok(())
        }));
        cx.on_release(move |_, _| {
            if let Ok(token) = a {
                let _ = ui.RemoveColorValuesChanged(token);
            }
            if let Ok(token) = b {
                let _ = ui.RemoveAnimationsEnabledChanged(token);
            }
        })
        .detach();
    }
    let update = move |p: &mut Panel, w: &mut Window, cx: &mut Context<Panel>| {
        p.colors = system(w, settings.as_ref(), cx);
        p.system_reduced = native::reduced_motion().unwrap_or(p.system_reduced);
        cx.notify();
    };
    cx.observe_window_appearance(window, update.clone())
        .detach();
    cx.spawn_in(window, async move |weak, cx| {
        while rx.recv().await.is_ok() {
            if weak.update_in(cx, &update).is_err() {
                break;
            }
        }
    })
    .detach();
    colors
}

#[cfg(test)]
mod tests {
    use super::{Color, Colors, PrefsTone, Theme, color, radius, typography};
    use gpui::{TestAppContext, black, white};

    #[gpui::test]
    fn theme_changes_reach_controls_and_base(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            // 同一模式只换强调色时，已解析的按钮背景、焦点环和开关也必须同步切换。
            for (dark, accent, foreground) in [
                (false, 0x003566, white()),
                (false, 0xffd166, black()),
                (true, 0x76daff, black()),
            ] {
                let accent = Color::rgb(accent);
                let palette = Colors::new(dark, Some(accent));
                palette.apply(cx);
                let theme = Theme::global(cx);
                let base = gpui_base::Theme::global(cx).tokens;
                assert_eq!(base.colors.ring, color(accent));
                assert_eq!(
                    base.colors.destructive,
                    palette.tone(PrefsTone::Destructive)
                );
                assert_eq!(theme.tokens.button_primary.color, base.colors.primary);
                assert_eq!(theme.tokens.switch.color, color(accent));
                assert_eq!(theme.tokens.switch_thumb.color, foreground);
                assert_ne!(
                    theme.tokens.button_primary_hover.color,
                    theme.tokens.button_primary_active.color
                );
                assert_eq!(base.radius.md, radius::CONTROL);
                assert_eq!(base.typography.md.size, typography::BODY);
            }
        });
    }
}
