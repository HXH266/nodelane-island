use super::super::parse;
use island_core::{
    theme::palette::{Role, SurfaceId, Usage},
    view::Color,
};
use mlua::{Lua, Result};

#[test]
fn adapt_runs_once_per_effective_context_and_never_needs_the_vm_again() -> Result<()> {
    let lua = Lua::new();
    let spec = lua.load(r#"
        local seen = {}
        calls = 0
        return {
            palette = {
                light = {
                    surface = {fill='#FFFFFF', on_fill='#020304'},
                    destructive = {fill='#AA3344', on_fill='#FFEEEE'},
                    text = {secondary='#334455', tertiary='#556677', disabled='#778899'},
                    icon='#102030', divider='#20304080', focus='#0000FF'
                },
                dark = {surface = {fill='#111111', on_fill='#EEEEEE'}}
            },
            adapt = function(ctx)
                local key = ctx.mode .. ctx.usage .. ctx.surface
                assert(not seen[key] and not ctx.visited and ctx.seed == nil)
                ctx.visited, seen[key], calls = true, true, calls + 1
                if ctx.mode == 'light' and ctx.surface == 'destructive' and ctx.usage == 'series' then
                    return {opaque=true, min_contrast=1, saturation=0, brightness=0.5}
                end
            end
        }
    "#).eval()?;
    let mut theme = parse(spec)?;
    assert!(theme.shader.is_none());
    let series = Color {
        role: Role::Adaptive,
        surface: SurfaceId::Destructive,
        usage: Usage::Series,
        ..Color::rgba(0xFF000080)
    };
    assert_eq!(theme.base(), Color::rgb(0x111111));
    assert_ne!(series.themed(Some(&theme)), Color::rgb(0x1B1B1B));
    theme.system_light = true;
    assert_eq!(theme.base(), Color::rgb(0xFFFFFF));
    for (role, value) in [
        (Role::Primary, 0x020304FF),
        (Role::Secondary, 0x334455FF),
        (Role::Tertiary, 0x556677FF),
        (Role::Disabled, 0x778899FF),
        (Role::Icon, 0x102030FF),
        (Role::Divider, 0x20304080),
        (Role::Focus, 0x0000FFFF),
    ] {
        assert_eq!(
            Color::semantic(role).themed(Some(&theme)),
            Color::rgba(value)
        );
    }
    assert_eq!(lua.globals().get::<i32>("calls")?, 72);
    drop(lua);
    assert_eq!(
        series.resolve(Some(&theme), Usage::Fill),
        Color::rgb(0x1B1B1B)
    );
    assert_eq!(
        Color::on_surface(series.surface).themed(Some(&theme)),
        Color::rgb(0xFFEEEE)
    );
    Ok(())
}

#[test]
fn fixed_appearance_accepts_custom_composite_and_passes() -> Result<()> {
    let lua = Lua::new();
    let spec = lua.load(r#"
        calls = 0
        return {
            appearance = 'light',
            palette = {light = {surface={fill='#ABCDEF',on_fill='#000000'}}},
            adapt = function(ctx) assert(ctx.mode == 'light'); calls = calls + 1 end,
            composite = 'float4 composite(float4 p : SV_Position) : SV_Target { return pixel(p); }',
            passes = {'float4 post(float4 p : SV_Position) : SV_Target { return float4(1, 0, 0, 1); }'}
        }
    "#).eval()?;
    let theme = parse(spec)?;
    assert!(theme.is_light() && theme.shader.is_some());
    assert_eq!(theme.passes.len(), 1);
    assert_eq!(lua.globals().get::<i32>("calls")?, 36);
    Ok(())
}

#[test]
fn malformed_palettes_and_failed_rules_reject_the_whole_snapshot() -> Result<()> {
    let lua = Lua::new();
    let invalid = |body: &str| -> Result<()> {
        let spec = lua.load(format!(
            "local p={{fill='#FFFFFF',on_fill='#000000'}}; local s={{surface=p}}; return {{{body}}}"
        )).eval()?;
        assert!(parse(spec).is_err(), "{body}");
        Ok(())
    };
    for body in [
        "appearance='auto'",
        "adapt=function() end",
        "palette={light=s}",
        "palette={dark=s}",
        "appearance='light',palette={dark=s}",
        "appearance='dark',palette={dark={}}",
        "palette={light=s,dark=s,other=s}",
        "palette={light={surface=p,primary='#FFFFFF'},dark=s}",
        "palette={light={surface=p,text={primary='#FFFFFF'}},dark=s}",
        "palette={light={surface={fill='#FFFFFF80',on_fill='#000000'}},dark=s}",
        "palette={light={surface=p,neutral={fill='#FFFFFF'}},dark=s}",
        "palette={light={surface=p,accent={fill='#FFFFFF',on_fill='#123'}},dark=s}",
        "palette={light={surface=p,warning={fill='#112233',on_fill='#000000',typo=1}},dark=s}",
        "palette={light=s,dark=s},adapt=false",
    ] {
        invalid(body)?;
    }
    for bad_rule in [
        "error('failed')",
        "false",
        "1",
        "{typo=true}",
        "{opaque=1}",
        "{saturation=0/0}",
        "{saturation=-1e-50}",
        "{brightness=1/0}",
        "{brightness=1e200}",
        "{min_contrast=0.9999999999}",
        "{min_contrast=21.000000001}",
        "{min_contrast='4.5'}",
    ] {
        invalid(&format!(
            "palette={{light=s,dark=s}}, adapt=function(ctx) if ctx.mode=='dark' then return {bad_rule} end end"
        ))?;
    }
    Ok(())
}
