use super::*;

fn light() -> Scheme {
    Scheme {
        surface: Pair {
            fill: Color::rgb(0xF6F8FC),
            on_fill: Color::rgb(0x10141C),
        },
        destructive: Some(Pair {
            fill: Color::rgb(0xAF1B20),
            on_fill: Color::TEXT_PRIMARY,
        }),
        icon: Some(Color::rgb(0x112233)),
        secondary: Some(Color::rgb(0x344455)),
        ..Default::default()
    }
}

fn themed(light: Scheme) -> Theme {
    Theme {
        system_light: true,
        palette: Some(
            Palette {
                light: Some(light),
                dark: Some(Scheme::default()),
            }
            .into(),
        ),
        ..Default::default()
    }
}

fn contrast(fg: Color, bg: Color) -> f32 {
    let fg = fg.over(bg).contrast_on_black();
    let bg = bg.contrast_on_black();
    fg.max(bg) / fg.min(bg)
}

#[test]
fn builtin_colors_are_unchanged_without_a_palette() {
    let theme = Theme {
        system_light: true,
        system_accent: Some(Color::rgb(0xAA2244)),
        ..Default::default()
    };
    assert_eq!(theme.base(), Color::ISLAND_BG);
    for (role, rgba) in [
        (Role::Primary, 0xFFFFFFFF),
        (Role::Secondary, 0xEBEBF5B8),
        (Role::Tertiary, 0xEBEBF58A),
        (Role::Disabled, 0xEBEBF547),
        (Role::Icon, 0xFFFFFFFF),
        (Role::Divider, 0xFFFFFF1A),
        (Role::Focus, 0xFFFFFFFF),
        (Role::Accent, 0x0A84FFFF),
        (Role::Positive, 0x30D158FF),
        (Role::Warning, 0xFF9F0AFF),
        (Role::Destructive, 0xFF453AFF),
    ] {
        let token = Color::semantic(role);
        assert_eq!(token.role, role);
        assert_eq!(token.themed(None), Color::rgba(rgba));
        assert_eq!(token.resolve(Some(&theme), Usage::Text), Color::rgba(rgba));
    }
    for id in [
        SurfaceId::Root,
        SurfaceId::Neutral,
        SurfaceId::Accent,
        SurfaceId::Positive,
        SurfaceId::Warning,
        SurfaceId::Destructive,
    ] {
        let fill = Color::surface(id).themed(None);
        let ink = Color::on_surface(id).themed(None);
        assert!(contrast(ink, fill) >= 4.5, "{id:?}");
    }
    let seed = Color::rgba(0x12345680);
    assert_eq!(
        Color {
            role: Role::Adaptive,
            ..seed
        }
        .resolve(Some(&theme), Usage::Text),
        seed
    );
}

#[test]
fn appearance_and_local_pairs_resolve_from_the_same_snapshot() {
    let mut theme = themed(light());
    let primary = Color::semantic(Role::Primary);
    let badge = SurfaceId::Destructive;
    assert_eq!(theme.base(), Color::rgb(0xF6F8FC));
    assert_eq!(primary.themed(Some(&theme)), Color::rgb(0x10141C));
    assert_eq!(
        Color::TEXT_PRIMARY.resolve(Some(&theme), Usage::Icon),
        Color::rgb(0x112233)
    );
    assert_eq!(
        Color::TEXT_SECONDARY.resolve(Some(&theme), Usage::Text),
        Color::rgb(0x344455)
    );
    assert_eq!(
        Color::surface(badge).themed(Some(&theme)),
        Color::rgb(0xAF1B20)
    );
    assert_eq!(
        Color::on_surface(badge).themed(Some(&theme)),
        Color::TEXT_PRIMARY
    );
    for role in [Role::Primary, Role::Icon, Role::Tertiary, Role::Secondary] {
        let local = Color {
            surface: badge,
            ..Color::semantic(role)
        };
        assert_eq!(local.themed(Some(&theme)), Color::TEXT_PRIMARY);
    }
    theme.system_accent = Some(Color::rgb(0x002255));
    assert_eq!(
        Color::surface(SurfaceId::Accent).themed(Some(&theme)),
        Color::rgb(0x002255)
    );
    assert_eq!(
        Color::on_surface(SurfaceId::Accent).themed(Some(&theme)),
        Color::TEXT_PRIMARY
    );
    theme.system_light = false;
    assert_eq!(primary.themed(Some(&theme)), Color::TEXT_PRIMARY);
    assert_eq!(theme.base(), Color::ISLAND_BG);
    theme.appearance = Appearance::Light;
    assert_eq!(primary.themed(Some(&theme)), Color::rgb(0x10141C));
    theme.appearance = Appearance::Dark;
    theme.system_light = true;
    assert!(!theme.is_light());
}

#[test]
fn dynamic_colors_keep_hue_and_use_the_nearest_surface_and_explicit_usage() {
    let theme = themed(light());
    let seed = Color::rgb(0x88CCFF);
    let adaptive = Color {
        role: Role::Adaptive,
        ..seed
    };
    let text = adaptive.resolve(Some(&theme), Usage::Text);
    assert!(text.r < text.g && text.g < text.b);
    assert!(contrast(text, theme.base()) >= 4.5);
    assert_eq!(seed.resolve(Some(&theme), Usage::Text), text);
    let series = Color {
        usage: Usage::Series,
        ..adaptive
    }
    .resolve(Some(&theme), Usage::Text);
    assert!(contrast(series, theme.base()) >= 3. && series.b > text.b);
    let badge = Color {
        surface: SurfaceId::Destructive,
        ..adaptive
    };
    let on_red = badge.resolve(Some(&theme), Usage::Text);
    assert!(contrast(on_red, Color::rgb(0xAF1B20)) >= 4.5 && on_red.r > text.r);
    assert_eq!(seed.resolve(Some(&theme), Usage::Series), seed);
    assert_eq!(
        Color::SEMANTIC_DESTRUCTIVE.resolve(Some(&theme), Usage::Series),
        Color::rgb(0xAF1B20)
    );
    for usage in [Usage::Fill, Usage::Stroke, Usage::Decoration] {
        for raw in [seed, Color::TEXT_PRIMARY, Color::SEMANTIC_DESTRUCTIVE] {
            assert_eq!(raw.resolve(Some(&theme), usage), raw);
        }
    }
    let fixed = Color {
        role: Role::Fixed,
        ..seed
    };
    assert_eq!(fixed.resolve(Some(&theme), Usage::Text), seed);
    assert_eq!(
        adaptive.with_alpha(0.).resolve(Some(&theme), Usage::Text),
        seed.with_alpha(0.)
    );
    assert_eq!(
        adaptive.with_alpha(0.01).resolve(Some(&theme), Usage::Text),
        Color::rgb(0x10141C)
    );
}

#[test]
fn derived_badges_apply_opacity_after_resolving_the_role() {
    let mut scheme = light();
    scheme.icon = Some(Color::rgba(0x0088FF80));
    let theme = themed(scheme);
    let badge = |role| {
        Color::semantic(role)
            .accent_button_tints()
            .0
            .resolve(Some(&theme), Usage::Fill)
    };
    assert_eq!(badge(Role::Icon), Color::rgba(0x0088FF1A));
    assert_eq!(badge(Role::Secondary), Color::rgba(0x34445533));
    assert_eq!(badge(Role::Destructive), Color::rgba(0xAF1B2033));
}

#[test]
fn rules_respect_alpha_and_system_high_contrast() {
    let mut scheme = light();
    scheme.rules[SurfaceId::Root as usize][Usage::Text as usize] = Rule {
        opaque: true,
        min_contrast: Some(1.),
        ..Default::default()
    };
    let mut theme = themed(scheme);
    let seed = Color::rgba(0xFFFFCC80);
    let input = Color {
        role: Role::Adaptive,
        ..seed
    };
    assert_eq!(input.themed(Some(&theme)), seed.with_alpha(1.));
    theme.high_contrast = true;
    assert!(contrast(input.themed(Some(&theme)), theme.base()) >= 7.);
    assert_eq!(
        input.with_alpha(0.).themed(Some(&theme)),
        seed.with_alpha(0.)
    );
    assert_eq!(
        Color {
            role: Role::Fixed,
            ..input
        }
        .themed(Some(&theme)),
        seed
    );
}

#[test]
fn translucent_surfaces_and_maximum_contrast_use_the_composited_pixels() {
    let mut scheme = light();
    let translucent = Color::rgba(0x00000020);
    scheme.neutral = Some(Pair {
        fill: translucent,
        on_fill: Color::ISLAND_BG,
    });
    scheme.surface.fill = Color::TEXT_PRIMARY;
    scheme.rules[SurfaceId::Root as usize][Usage::Text as usize].min_contrast = Some(21.);
    let theme = themed(scheme);
    let seed = Color {
        role: Role::Adaptive,
        ..Color::TEXT_PRIMARY
    };
    assert_eq!(seed.themed(Some(&theme)), Color::ISLAND_BG);
    let local = Color {
        surface: SurfaceId::Neutral,
        ..seed
    };
    assert_eq!(
        Color::surface(local.surface).themed(Some(&theme)),
        translucent
    );
    assert!(contrast(local.themed(Some(&theme)), translucent.over(theme.base())) >= 4.5);
}

#[test]
fn only_uniform_changes_can_reuse_the_program() {
    let theme = Theme {
        shader: Some([0].into()),
        uniforms: [[0.; 4]].into(),
        ..Default::default()
    };
    let update = Theme {
        uniforms: [[1.; 4]].into(),
        ..theme.clone()
    };
    assert!(theme.same_program(&update));
    for changed in [
        Theme {
            system_light: true,
            ..theme.clone()
        },
        Theme {
            high_contrast: true,
            ..theme.clone()
        },
        Theme {
            reduce_transparency: true,
            ..theme.clone()
        },
        Theme {
            system_accent: Some(Color::ACCENT_DEFAULT),
            ..theme.clone()
        },
    ] {
        assert!(!theme.same_program(&changed));
    }
}
