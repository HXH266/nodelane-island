use super::number;
use island_core::theme::{ExpandedMetrics, LayoutMetrics};
use mlua::{Error, Result, Table};

fn tier(t: &Table, name: &str) -> Result<ExpandedMetrics> {
    let Some(t) = t.raw_get::<Option<Table>>(name)? else {
        return Ok(ExpandedMetrics::default());
    };
    let metrics = ExpandedMetrics {
        width: number(&t, "width", f32::MIN_POSITIVE)?,
        height: number(&t, "height", f32::MIN_POSITIVE)?,
        padding_x: number(&t, "padding_x", 0.)?,
        padding_y: number(&t, "padding_y", 0.)?,
        header_height: number(&t, "header_height", 0.)?,
        column_gap: number(&t, "column_gap", 0.)?,
        row_gap: number(&t, "row_gap", 0.)?,
        leading_width: number(&t, "leading_width", 0.)?,
        trailing_min_width: number(&t, "trailing_min_width", 0.)?,
        trailing_max_width: number(&t, "trailing_max_width", 0.)?,
    };
    if let (Some(min), Some(max)) = (metrics.trailing_min_width, metrics.trailing_max_width)
        && min > max
    {
        return Err(Error::runtime(format!(
            "{name} 的 trailing_min_width 超过上限"
        )));
    }
    Ok(metrics)
}

pub(super) fn parse(theme: &Table) -> Result<LayoutMetrics> {
    let mut layout = LayoutMetrics::default();
    let Some(t) = theme.raw_get::<Option<Table>>("layout")? else {
        return Ok(layout);
    };
    let c = &mut layout.capsule;
    // 字段名与快照一致，省略时只由内核提供默认值。
    macro_rules! fields {
        ($min:expr, $($field:ident),+ $(,)?) => {
            $(if let Some(n) = number(&t, stringify!($field), $min)? {
                c.$field = n;
            })+
        };
    }
    fields!(
        f32::MIN_POSITIVE,
        idle_width,
        idle_height,
        compact_height,
        compact_empty_width,
        slot_max_width,
        segment_min_width,
        minimal_width,
        minimal_height,
        vertical_min_height,
    );
    fields!(
        0.,
        compact_padding_y,
        compact_gap,
        segment_inset,
        segment_gap,
        segment_padding_y,
        segment_slot_gap,
        minimal_padding_x,
        minimal_padding_y,
        vertical_padding_x,
        vertical_padding_y,
        attachment_gap,
        transient_gap,
    );
    c.dock_reserve = number(&t, "dock_reserve", 0.)?;
    c.detached_reserve = number(&t, "detached_reserve", 0.)?;
    c.compact_padding_x = number(&t, "compact_padding_x", 0.)?;
    c.segment_padding_x = number(&t, "segment_padding_x", 0.)?;
    // 单独设置一端时允许越过内置范围；只有显式上下限互相矛盾才报错。
    for (lo, hi, min, max) in [
        (
            "compact_min_width",
            "compact_max_width",
            &mut c.compact_min_width,
            &mut c.compact_max_width,
        ),
        (
            "vertical_segment_min_height",
            "vertical_segment_max_height",
            &mut c.vertical_segment_min_height,
            &mut c.vertical_segment_max_height,
        ),
    ] {
        let low = number(&t, lo, f32::MIN_POSITIVE)?;
        let high = number(&t, hi, f32::MIN_POSITIVE)?;
        *min = low.unwrap_or((*min).min(high.unwrap_or(*max)));
        *max = high.unwrap_or((*max).max(*min));
        if *min > *max {
            return Err(Error::runtime(format!("{lo} 超过 {hi}")));
        }
    }
    layout.s = tier(&t, "s")?;
    layout.m = tier(&t, "m")?;
    layout.l = tier(&t, "l")?;
    layout.xl = tier(&t, "xl")?;
    Ok(layout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_accepts_zero_spacing_and_rejects_invalid_dimensions() -> Result<()> {
        let lua = mlua::Lua::new();
        let read = |body: &str| {
            let spec = lua
                .load(format!("return {{ layout = {{ {body} }} }}"))
                .eval()?;
            parse(&spec)
        };
        let layout = read("compact_min_width=512, segment_gap=0, xl={width=12, row_gap=0}")?;
        assert_eq!(layout.capsule.compact_max_width, 512.);
        assert_eq!(layout.capsule.segment_gap, 0.);
        assert_eq!(layout.xl.width, Some(12.));
        assert_eq!(layout.xl.row_gap, Some(0.));
        assert_eq!(layout.m.row_gap, None);
        assert_eq!(layout.capsule.dock_reserve, None);
        let layout = read(
            "compact_max_width=15, vertical_segment_max_height=8, dock_reserve=0, detached_reserve=12.5",
        )?;
        assert_eq!(layout.capsule.dock_reserve, Some(0.));
        assert_eq!(layout.capsule.detached_reserve, Some(12.5));
        assert_eq!(layout.capsule.compact_min_width, 15.);
        assert_eq!(layout.capsule.vertical_segment_min_height, 8.);
        for body in [
            "idle_width=0",
            "dock_reserve=-1",
            "detached_reserve=1/0",
            "attachment_gap=-1",
            "compact_min_width=9, compact_max_width=8",
            "l={width=1/0}",
            "m={trailing_min_width=8, trailing_max_width=7}",
        ] {
            assert!(read(body).is_err(), "{body}");
        }
        Ok(())
    }
}
