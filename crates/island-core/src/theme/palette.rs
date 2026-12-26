//! View 只带颜色引用。明暗环境和底面在使用颜色时确定，不保留 Lua 回调。
use super::{Color, Theme};

mod adapt;
pub use adapt::Rule;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Role {
    #[default]
    Raw,
    Adaptive,
    Fixed,
    Primary,
    Secondary,
    Tertiary,
    Disabled,
    Icon,
    Divider,
    Focus,
    Accent,
    Positive,
    Warning,
    Destructive,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Usage {
    #[default]
    Auto,
    Text,
    Icon,
    Series,
    Fill,
    Stroke,
    Decoration,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SurfaceId {
    #[default]
    Root,
    Neutral,
    Accent,
    Positive,
    Warning,
    Destructive,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, Default)]
pub struct Palette {
    pub light: Option<Scheme>,
    pub dark: Option<Scheme>,
}

#[derive(Clone, Copy, Debug)]
pub struct Pair {
    pub fill: Color,
    pub on_fill: Color,
}

impl Default for Pair {
    fn default() -> Self {
        Self {
            fill: Color::ISLAND_BG,
            on_fill: Color::TEXT_PRIMARY,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Scheme {
    pub surface: Pair,
    pub neutral: Option<Pair>,
    pub accent: Option<Pair>,
    pub positive: Option<Pair>,
    pub warning: Option<Pair>,
    pub destructive: Option<Pair>,
    pub secondary: Option<Color>,
    pub tertiary: Option<Color>,
    pub disabled: Option<Color>,
    pub icon: Option<Color>,
    pub divider: Option<Color>,
    pub focus: Option<Color>,
    // 用枚举直接索引，绘制时不构造键、不查哈希表。
    pub rules: [[Rule; Usage::Decoration as usize + 1]; SurfaceId::Destructive as usize + 1],
}

impl Theme {
    pub fn is_light(&self) -> bool {
        match self.appearance {
            Appearance::System => self.system_light,
            Appearance::Light => true,
            Appearance::Dark => false,
        }
    }

    fn scheme(&self) -> Option<&Scheme> {
        let palette = self.palette.as_ref()?;
        if self.is_light() {
            palette.light.as_ref()
        } else {
            palette.dark.as_ref()
        }
    }

    pub fn base(&self) -> Color {
        self.scheme().map_or(Color::ISLAND_BG, |s| s.surface.fill)
    }
}

impl Scheme {
    fn pair(&self, id: SurfaceId, theme: &Theme) -> Pair {
        let custom = match id {
            SurfaceId::Root => return self.surface,
            SurfaceId::Neutral => self.neutral,
            SurfaceId::Accent => self.accent,
            SurfaceId::Positive => self.positive,
            SurfaceId::Warning => self.warning,
            SurfaceId::Destructive => self.destructive,
        };
        if let Some(pair) = custom {
            return pair;
        }
        // 显式配对优先；系统强调色没有配套前景，按底色明度选择黑或白。
        if id == SurfaceId::Accent
            && let Some(fill) = theme.system_accent
        {
            return Pair {
                fill,
                on_fill: adapt::contrasting_ink(fill),
            };
        }
        if theme.is_light() {
            let fill = match id {
                SurfaceId::Neutral => 0xE5E5EA,
                SurfaceId::Accent => 0x007AFF,
                SurfaceId::Positive => 0x34C759,
                SurfaceId::Warning => 0xFF9500,
                SurfaceId::Destructive => 0xFF3B30,
                SurfaceId::Root => unreachable!(),
            };
            Pair {
                fill: Color::rgb(fill),
                on_fill: Color::ISLAND_BG,
            }
        } else {
            Pair {
                fill: Color::surface(id).raw(),
                on_fill: Color::on_surface(id).raw(),
            }
        }
    }

    // 局部底面有自己的前景配对，不能把浅色根底面的深色标题带到深色徽标上。
    fn ink(&self, role: Role, surface: SurfaceId, pair: Pair) -> Color {
        let root = surface == SurfaceId::Root;
        let ink = pair.on_fill;
        match role {
            Role::Secondary if root => self
                .secondary
                .unwrap_or_else(|| ink.with_alpha(0.76).over(pair.fill)),
            Role::Tertiary if root => self
                .tertiary
                .unwrap_or_else(|| ink.with_alpha(0.63).over(pair.fill)),
            Role::Icon if root => self.icon.unwrap_or(ink),
            Role::Disabled => self
                .disabled
                .filter(|_| root)
                .unwrap_or_else(|| ink.with_alpha(0.32)),
            Role::Divider => self
                .divider
                .filter(|_| root)
                .unwrap_or_else(|| ink.with_alpha(0.1)),
            Role::Focus if root => self.focus.unwrap_or(ink),
            _ => ink,
        }
    }
}

impl Color {
    pub const fn semantic(role: Role) -> Self {
        let seed = match role {
            Role::Secondary => Self::TEXT_SECONDARY,
            Role::Tertiary => Self::TEXT_TERTIARY,
            Role::Disabled => Self::TEXT_DISABLED,
            Role::Divider => Self::DIVIDER,
            Role::Accent => Self::ACCENT_DEFAULT,
            Role::Positive => Self::SEMANTIC_POSITIVE,
            Role::Warning => Self::SEMANTIC_WARNING,
            Role::Destructive => Self::SEMANTIC_DESTRUCTIVE,
            _ => Self::TEXT_PRIMARY,
        };
        Self { role, ..seed }
    }

    pub const fn surface(surface: SurfaceId) -> Self {
        let fill = match surface {
            SurfaceId::Root => Self::ISLAND_BG,
            SurfaceId::Neutral => Self::rgb(0x1C1C1E),
            SurfaceId::Accent => Self::ACCENT_DEFAULT,
            SurfaceId::Positive => Self::SEMANTIC_POSITIVE,
            SurfaceId::Warning => Self::SEMANTIC_WARNING,
            SurfaceId::Destructive => Self::SEMANTIC_DESTRUCTIVE,
        };
        // 只有底面引用显式标记 Primary + Fill；普通主色画刷仍取 on_fill。
        Self {
            role: Role::Primary,
            usage: Usage::Fill,
            surface,
            ..fill
        }
    }

    pub const fn on_surface(surface: SurfaceId) -> Self {
        let on_fill = match surface {
            SurfaceId::Root | SurfaceId::Neutral => Self::TEXT_PRIMARY,
            _ => Self::ISLAND_BG,
        };
        Self {
            role: Role::Primary,
            surface,
            ..on_fill
        }
    }

    pub fn themed(self, theme: Option<&Theme>) -> Self {
        self.resolve(theme, Usage::Auto)
    }

    // 绘制、可见性与遮挡比较使用实际像素，不能把角色或所在底面带进结果。
    fn raw(self) -> Self {
        Self {
            role: Role::Raw,
            usage: Usage::Auto,
            surface: SurfaceId::Root,
            ..self
        }
    }

    fn foreground_role(self, usage: Usage) -> Role {
        // 画布和渐变的原色不能靠 RGBA 猜含义。
        if matches!(usage, Usage::Fill | Usage::Stroke | Usage::Decoration) {
            return Role::Raw;
        }
        match self {
            Self::TEXT_PRIMARY if usage == Usage::Icon => Role::Icon,
            Self::TEXT_PRIMARY => Role::Primary,
            Self::TEXT_SECONDARY => Role::Secondary,
            Self::TEXT_TERTIARY => Role::Tertiary,
            Self::TEXT_DISABLED | Self::ICON_DISABLED => Role::Disabled,
            Self::ACCENT_DEFAULT => Role::Accent,
            Self::SEMANTIC_POSITIVE => Role::Positive,
            Self::SEMANTIC_WARNING => Role::Warning,
            Self::SEMANTIC_DESTRUCTIVE => Role::Destructive,
            _ if matches!(usage, Usage::Text | Usage::Icon) => Role::Adaptive,
            _ => Role::Raw,
        }
    }

    // 自动徽标等派生色已在内置色上叠乘透明度。换色后按同一比例衰减一次。
    fn apply_opacity(self, mut resolved: Self) -> Self {
        if self.a != 255 && self.role != Role::Raw {
            let base = u16::from(Self::semantic(self.role).a);
            if u16::from(self.a) < base {
                resolved.a = ((u16::from(resolved.a) * u16::from(self.a) + base / 2) / base) as u8;
            }
        }
        resolved
    }

    pub fn resolve(self, theme: Option<&Theme>, usage: Usage) -> Self {
        let seed = self.raw();
        if self.role == Role::Fixed {
            return seed;
        }
        let surface = self.surface;
        let background = self.role == Role::Primary && self.usage == Usage::Fill;
        let Some((theme, scheme)) = theme.and_then(|t| t.scheme().map(|s| (t, s))) else {
            // 内置外观保留种子与原有 RGBA；只在没有色板时沿用普通纯色画刷的单次查表。
            if self.role == Role::Adaptive || background {
                return seed;
            }
            if surface != SurfaceId::Root {
                let ink = Self::on_surface(surface).raw();
                match self.role {
                    Role::Primary | Role::Secondary | Role::Tertiary | Role::Icon | Role::Focus => {
                        return self.apply_opacity(ink);
                    }
                    Role::Disabled | Role::Divider => return Self { a: seed.a, ..ink },
                    _ => {}
                }
            }
            return theme
                .and_then(|t| t.colors.get(&seed))
                .copied()
                .unwrap_or(seed);
        };
        if seed.a == 0 {
            return seed;
        }
        let usage = if self.usage == Usage::Auto {
            usage
        } else {
            self.usage
        };
        let role = if self.role == Role::Raw {
            seed.foreground_role(usage)
        } else {
            self.role
        };
        if role == Role::Raw {
            return seed;
        }
        let mut pair = scheme.pair(surface, theme);
        if background {
            return pair.fill;
        }
        // 半透明局部底面以根底色为合成参照；实际画刷仍保留作者给出的 alpha。
        pair.fill = pair.fill.over(scheme.surface.fill);
        let usage = match usage {
            Usage::Auto => Usage::Text,
            other => other,
        };
        let adapt = |color| {
            let rule = scheme.rules[surface as usize][usage as usize];
            rule.apply(color, pair, usage, theme.high_contrast)
        };
        // 配套前景和作者指定的角色色是最终色；强调与状态色还要适应当前底面。
        let color = match role {
            Role::Adaptive => return adapt(seed),
            Role::Accent => adapt(scheme.pair(SurfaceId::Accent, theme).fill),
            Role::Positive => adapt(scheme.pair(SurfaceId::Positive, theme).fill),
            Role::Warning => adapt(scheme.pair(SurfaceId::Warning, theme).fill),
            Role::Destructive => adapt(scheme.pair(SurfaceId::Destructive, theme).fill),
            _ => {
                let ink = scheme.ink(role, surface, pair);
                if theme.high_contrast {
                    Rule::default().apply(ink, pair, usage, true)
                } else {
                    ink
                }
            }
        };
        self.apply_opacity(color)
    }
}
