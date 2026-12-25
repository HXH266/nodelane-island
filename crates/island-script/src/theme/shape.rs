use crate::ui;
use island_core::{
    geometry::{Point, Polygon},
    theme::Theme,
};
use mlua::{Error, Result, Table, Value};
use std::fmt::Write;

pub(super) fn parse(t: &Table, name: &str) -> Result<Option<Polygon>> {
    let Some(rows) = t.raw_get::<Option<Table>>(name)? else {
        return Ok(None);
    };
    let points = ui::read_array(rows, |p: Table| {
        let axis = |key, index| {
            let value = match p.raw_get::<Value>(key)? {
                Value::Nil => p.raw_get(index)?,
                v => v,
            };
            ui::normalized(value)
        };
        Ok(Point::new(axis("x", 1)?, axis("y", 2)?))
    })?;
    Polygon::new(points)
        .map(Some)
        .ok_or_else(|| Error::runtime(format!("{name} 至少需要三个不共线的顶点")))
}

pub(super) fn append_hlsl(source: &mut String, theme: &Theme) {
    if !theme.has_custom_shape() {
        return;
    }
    let [base, expanded] = [&theme.shape, &theme.expanded_shape]
        .map(|p| p.as_ref().map(Polygon::points).unwrap_or_default());
    // 两种轮廓共用静态数组。保留 f32 位模式，避免 FXC 再次解析十进制引入舍入差。
    writeln!(source, "#define ISLAND_SHAPE {}u", base.len()).expect("写入 String");
    writeln!(source, "#define ISLAND_EXPANDED_SHAPE {}u", expanded.len()).expect("写入 String");
    source.push_str("static const uint2 island_vertices[] = {\n");
    for p in base.iter().chain(expanded) {
        writeln!(source, "uint2({}u,{}u),", p.x.to_bits(), p.y.to_bits()).expect("写入 String");
    }
    source.push_str("};\n");
}

#[test]
fn shapes_compile_with_builtin_material_and_composite() -> Result<()> {
    let lua = mlua::Lua::new();
    let theme = super::parse(
        lua.load("{shape={{0,0},{1,0},{1,1},{x=.5,y=.4},{0,1},{0,0}}}")
            .eval()?,
    )?;
    assert_eq!(theme.shape.unwrap().points().len(), 5);
    assert!(theme.shader.is_some() && !theme.animated);
    let theme = super::parse(
        lua.load(
            r#"
            local points = {}
            for i = 0, 299 do
                local a = i * math.pi / 150
                points[i + 1] = {0.5 + 0.5*math.cos(a), 0.5 + 0.5*math.sin(a)}
            end
            return {
                expanded_shape = points,
                material = "float4 material(IslandSurface s) { return float4(s.normal,0,1)*s.mask; }",
                composite = "float4 composite(float4 p:SV_Position):SV_Target { return pixel(p); }",
            }"#,
        )
        .eval()?,
    )?;
    assert!(theme.shader.is_some() && theme.shape.is_none());
    assert_eq!(theme.expanded_shape.unwrap().points().len(), 300);
    Ok(())
}

#[test]
fn rejects_invalid_shape_before_shader_compilation() -> Result<()> {
    let lua = mlua::Lua::new();
    for spec in [
        "{shape={{0,0},{1,0}}}",
        "{expanded_shape={{0,0},{.5,.5},{1,1}}}",
        "{shape={{0,0},[3]={1,0},[4]={1,1}}}",
        "{shape={{0,0},{1,0},{1.000000001,1}}}",
        "{shape={{0,0},{1,0},{0/0,1}}}",
        "{shape={{0,0},{1,0},{'0',1}}}",
    ] {
        assert!(super::parse(lua.load(spec).eval()?).is_err(), "{spec}");
    }
    Ok(())
}
