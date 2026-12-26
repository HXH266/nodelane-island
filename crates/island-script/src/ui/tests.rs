use super::{Action, install, views};
use island_core::{
    activity::{ActivityViews, ExpandedSize},
    layout::{self, CompactKind, Identity, Monospace, NodeId, Slot},
    theme::palette::{Role, SurfaceId, Usage},
    view::*,
};
use mlua::{Function, Lua, Result, Table};
use std::path::Path;

fn vm() -> Result<Lua> {
    // SAFETY: These test chunks construct Views and call only the local test callbacks.
    let lua = unsafe { crate::trusted_vm() };
    lua.globals().set("ui", install(&lua, Path::new("."), 0)?)?;
    Ok(lua)
}

#[test]
fn all_slots_and_view_options_survive_snapshotting() -> Result<()> {
    let lua = vm()?;
    let (v, _) = views(
        lua.load(
            r##"
        local symbol = ui.symbol("", {size=17.5, color="#01020304"})
        local text = ui.text("123", {style="kpi", transition="numeric", lines=3, color="#ffe100"})
        local opts = {
            spacing=2.5, align="end", key="row", opacity=.75, frame={w=60,h=40},
            padding={x=1,y=2,left=3,bottom=4}, [7]=ui.spacer(3.5, {padding=2}), [2]=text,
        }
        local row = ui.hstack(opts)
        opts[2], opts.frame.w, opts.padding.x = symbol, 0, 0
        return {
            compact = {leading=symbol, trailing=ui.progress(.25, {color="#a0B1C2"}),
                       vertical=ui.vstack{spacing=3, symbol, ui.ring(.75)}},
            minimal = ui.ring(.75),
            expanded = {
                size="l", leading=ui.vstack{align="start", symbol},
                trailing=ui.zstack{spacing=1, text},
                center=row,
                bottom=ui.button(symbol, function() end, {accent="#112233",padding={5,7,right=9}}),
            },
        }
    "##,
        )
        .eval()?,
    )?;
    let symbol = View::symbol_with("\u{e768}", Some(17.5), Some(Color::rgba(0x01020304)));
    assert_eq!(v.compact_leading, Some(symbol.clone()));
    assert_eq!(
        v.compact_vertical,
        Some(View::vstack(
            3.,
            vec![symbol.clone(), View::ring(0.75, None)]
        ))
    );
    assert_eq!(
        v.compact_trailing,
        Some(View::progress(0.25, Some(Color::rgb(0xa0b1c2))))
    );
    assert_eq!(v.minimal, Some(View::ring(0.75, None)));
    assert_eq!(v.expanded.size, ExpandedSize::L);
    assert_eq!(
        v.expanded.leading,
        Some(View::new(ViewKind::VStack(Stack {
            spacing: 0.,
            align: Align::Start,
            children: vec![symbol.clone()],
        })))
    );
    let text = View::new(ViewKind::Text(Text {
        content: "123".into(),
        spans: Default::default(),
        truncate: Truncate::Tail,
        scroll: None,
        style: TextStyle::Kpi,
        color: Some(Color::rgb(0xffe100)),
        fill_color: None,
        reveal: TextReveal::Sweep,
        lines: 3,
        transition: Some(ContentTransition::Numeric),
    }));
    assert_eq!(
        v.expanded.trailing,
        Some(View::new(ViewKind::ZStack(Stack {
            spacing: 1.,
            align: Align::Center,
            children: vec![text.clone()],
        })))
    );
    assert_eq!(
        v.expanded.center,
        Some(
            View::new(ViewKind::HStack(Stack {
                spacing: 2.5,
                align: Align::End,
                children: vec![text, View::spacer(3.5).padding(Insets::all(2.))],
            }))
            .key("row")
            .frame(Some(60.), Some(40.))
            .opacity(0.75)
            .padding(Insets {
                left: 3.,
                top: 2.,
                right: 1.,
                bottom: 4.,
            })
        )
    );
    assert_eq!(
        v.expanded.bottom,
        Some(
            View::accent_button(symbol, Color::rgb(0x112233)).padding(Insets {
                left: 5.,
                top: 7.,
                right: 9.,
                bottom: 7.,
            })
        )
    );
    assert_eq!(views(lua.create_table()?)?.0, ActivityViews::default());
    Ok(())
}

#[test]
fn color_references_survive_snapshotting_without_leaking_between_nodes() -> Result<()> {
    let lua = vm()?;
    let (v, _) = views(lua.load(r##"
        local C = ui.color
        local opts = {usage="series"}
        local series = C.adaptive("#1A2b3C80", opts)
        opts.usage = "fill"
        local fixed = C.fixed("#FFFFFF00")
        local label = ui.text({{text="abc", color=C.text.secondary, progress=.5}},
                              {color=C.text.primary, fill_color=C.focus})
        local chart = ui.canvas(8, 8, function(g)
            local stops = {{0, series}, {.5, fixed}, {1, "#FFFFFF"}}
            local gradient = g:linear_gradient(0,0,8,0,stops)
            assert(not pcall(ui.text, "bad", {color=gradient}))
            assert(not pcall(g.radial_gradient, g, 4,4,3, {{0, C.icon}, {1, gradient}}))
            g:line(0,0,8,8,{color=series})
            g:rect(0,0,8,8,{color=gradient})
            g:rect(0,0,8,8,{color=g:radial_gradient(4,4,3,{{0, C.icon}, {1, C.text.disabled}})})
        end)
        return {
            compact={leading=ui.hstack{surface="destructive", tint=C.positive, label},
                trailing=ui.vstack{surface="accent", tint="#123456", label},
                vertical=ui.zstack{surface="warning", tint=C.adaptive("#ABCDEF"), label}},
            minimal=ui.progress(.5, {color=C.warning, track=C.divider}),
            expanded={center=ui.button(label, function() end, {style="plain", accent=C.destructive}),
                bottom=chart},
        }
    "##).eval()?)?;
    let row = v.compact_leading.unwrap();
    assert_eq!(row.common.surface, SurfaceId::Destructive);
    assert_eq!(row.common.tint, Some(Color::semantic(Role::Positive)));
    let column = v.compact_trailing.unwrap();
    assert_eq!(column.common.surface, SurfaceId::Accent);
    assert_eq!(column.common.tint, Some(Color::rgb(0x123456)));
    let overlay = v.compact_vertical.unwrap();
    assert_eq!(overlay.common.surface, SurfaceId::Warning);
    assert_eq!(
        overlay.common.tint,
        Some(Color {
            role: Role::Adaptive,
            ..Color::rgb(0xabcdef)
        })
    );
    let ViewKind::ProgressBar(bar) = v.minimal.unwrap().kind else {
        panic!()
    };
    assert_eq!(bar.progress.color, Some(Color::semantic(Role::Warning)));
    assert_eq!(bar.track, Color::semantic(Role::Divider));
    let ViewKind::Button { child, options, .. } = v.expanded.center.unwrap().kind else {
        panic!()
    };
    assert!(options.plain && options.enabled());
    assert_eq!(options.accent, Some(Color::semantic(Role::Destructive)));
    assert_eq!(child.common, Common::default());
    let ViewKind::Text(label) = child.kind else {
        panic!()
    };
    assert_eq!(label.color, Some(Color::semantic(Role::Primary)));
    assert_eq!(label.fill_color, Some(Color::semantic(Role::Focus)));
    assert_eq!(label.spans[0].color, Some(Color::semantic(Role::Secondary)));
    let ViewKind::Canvas(canvas) = v.expanded.bottom.unwrap().kind else {
        panic!()
    };
    let [
        CanvasOp::Line {
            color: CanvasBrush::Solid(line),
            ..
        },
        CanvasOp::Rect {
            color: CanvasBrush::Gradient(linear),
            ..
        },
        CanvasOp::Rect {
            color: CanvasBrush::Gradient(radial),
            ..
        },
    ] = &*canvas.ops
    else {
        panic!()
    };
    assert_eq!(
        *line,
        Color {
            role: Role::Adaptive,
            usage: Usage::Series,
            ..Color::rgba(0x1a2b3c80)
        }
    );
    assert_eq!(linear.stops[0].1, *line);
    assert_eq!(
        linear.stops[1].1,
        Color {
            role: Role::Fixed,
            ..Color::rgba(0xffffff00)
        }
    );
    assert_eq!(linear.stops[2].1, Color::TEXT_PRIMARY);
    assert_eq!(radial.stops[0].1, Color::semantic(Role::Icon));
    assert_eq!(radial.stops[1].1, Color::semantic(Role::Disabled));
    Ok(())
}

#[test]
fn colors_reject_non_seeds_foreign_userdata_and_misplaced_options() -> Result<()> {
    vm()?
        .load(
            r##"
        local C = ui.color
        assert(type(C.text.tertiary) == "userdata")
        assert(not pcall(function() C.text.tertiary.a = 1 end))
        assert(not pcall(function() return C.accent .. "80" end))
        for _, bad in ipairs {"#FFF", "#1234567Z", false, 42, {}, C.accent} do
            assert(not pcall(C.adaptive, bad))
            assert(not pcall(C.fixed, bad))
        end
        for _, usage in ipairs {"text", "icon", "series", "fill", "stroke", "decoration"} do
            assert(ui.spinner {color=C.adaptive("#FFFFFF", {usage=usage})})
        end
        for _, usage in ipairs {"auto", "chart", true, 2} do
            assert(not pcall(C.adaptive, "#FFFFFF", {usage=usage}))
        end
        local label = ui.text("abc")
        assert(not pcall(ui.text, "bad", {color=label}))
        assert(not pcall(ui.text, "bad", {color={role="primary"}}))
        assert(not pcall(ui.text, "bad", {surface="accent"}))
        assert(not pcall(ui.ring, .5, {tint=C.positive}))
        assert(not pcall(ui.symbol, "Check", {rendering="template"}))
        assert(not pcall(ui.symbol, "Check", {badge=true}))
        assert(not pcall(ui.symbol, "Check", {color=C.icon, badge=false}))
        assert(not pcall(ui.zstack, {surface="surface", label}))
        assert(not pcall(ui.hstack, {tint=label, label}))
        assert(not pcall(ui.button, label, function() end, {style="bad"}))
    "##,
        )
        .exec()
}

#[test]
fn automatic_badge_keeps_opacity_when_inheriting_a_stack_tint() -> Result<()> {
    let lua = vm()?;
    let (v, _) = views(
        lua.load(
            r##"
        local C = ui.color
        return {expanded={center=ui.hstack{tint=C.fixed("#12345680"),
            ui.symbol("Info", {color=C.accent, badge=true})}}}
    "##,
        )
        .eval()?,
    )?;
    let layout = layout::expanded(&v, ExpandedSize::M, 500., &Monospace);
    let layout::Paint::Symbol(icon) = &layout.primitives[0].paint else {
        panic!()
    };
    let tint = Color {
        role: Role::Fixed,
        ..Color::rgba(0x12345680)
    };
    assert_eq!(icon.color, Some(tint));
    assert_eq!(icon.badge, Some(Color { a: 26, ..tint }));
    Ok(())
}

#[test]
fn automatic_badge_keeps_its_alpha_under_opaque_icon_rules() -> Result<()> {
    use island_core::theme::{Theme, palette::Palette};

    let lua = vm()?;
    let (v, _) = views(
        lua.load(
            r##"
        local C = ui.color
        local icon = C.adaptive("#62D9FF", {usage="icon"})
        local tint = C.adaptive("#62D9FF80", {usage="icon"})
        return {expanded={center=ui.hstack{tint=tint,
            ui.symbol("Info", {color=icon, badge=true}),
            ui.symbol("Info", {color=C.accent, badge=true}),
            ui.symbol("Info", {color=icon, badge=C.adaptive("#62D9FF33", {usage="icon"})})}}}
    "##,
        )
        .eval()?,
    )?;
    let mut palette = Palette::default();
    let scheme = palette.light.get_or_insert_default();
    scheme.surface.fill = Color::rgb(0xF6F9FF);
    let rules = &mut scheme.rules[SurfaceId::Root as usize];
    rules[Usage::Icon as usize].opaque = true;
    rules[Usage::Icon as usize].min_contrast = Some(7.);
    // 即使填充也要求不透明，自动底色仍保留 20% 衰减；手动底色继续服从主题。
    rules[Usage::Fill as usize].opaque = true;
    let theme = Theme {
        palette: Some(palette.into()),
        system_light: true,
        ..Default::default()
    };
    let layout = layout::expanded(&v, ExpandedSize::M, 500., &Monospace);
    for (index, alpha) in [51, 26, 255].into_iter().enumerate() {
        let layout::Paint::Symbol(icon) = &layout.primitives[index].paint else {
            panic!()
        };
        let fg = icon.color.unwrap();
        assert_eq!(fg.usage, Usage::Icon);
        assert_eq!(fg.resolve(Some(&theme), Usage::Icon).a, 255);
        let bg = icon.badge.unwrap().resolve(Some(&theme), Usage::Fill);
        assert_eq!(bg.a, alpha);
    }
    Ok(())
}

#[test]
fn color_references_reach_controls_and_document_views() -> Result<()> {
    vm()?.load(r#"
        local C = ui.color
        local function change() end
        local opts = {color=C.text.tertiary}
        assert(ui.slider(.5, change, opts))
        assert(ui.toggle(false, change, opts))
        assert(ui.ring(.5, opts) and ui.gauge(.5, opts))
        assert(ui.stepper(1, change, {key="step", min=0, max=2, step=1, color=C.positive}))
        assert(ui.segmented("a", change, {key="g", color=C.accent, {key="a",label="A"}, {key="b",label="B"}}))
        for _, series in ipairs {ui.sparkline, ui.waveform, ui.equalizer} do
            assert(series({0, 1}, opts))
        end
        assert(ui.scroll_text("正文", {key="body", color=C.text.primary}))
        assert(ui.text_editor("正文", {key="edit", color=C.text.secondary, readonly=true}))
    "#).exec()
}

#[test]
fn spinner_snapshots_use_ring_sizing_and_validate_options() -> Result<()> {
    let lua = vm()?;
    let (v, _) = views(
        lua.load(
            r##"
            for _, size in ipairs({0, -1, 0/0, 1/0, "22"}) do
                assert(not pcall(ui.spinner, {key="busy", size=size}))
            end
            assert(not pcall(ui.spinner, {key="busy", color="#123"}))
            local opts = {key="busy", size=48, color="#11aabbcc", opacity=0.8}
            local large = ui.spinner(opts)
            opts.size = 0
            return {compact={leading=ui.spinner{key="busy"}}, expanded={leading=large}}
        "##,
        )
        .eval()?,
    )?;
    let compact = layout::compact(&v, 500., CompactKind::Single, None, &Monospace);
    assert_eq!(compact.primitives[0].rect, Rect::new(6., 6., 22., 22.));
    let expanded = layout::expanded(&v, ExpandedSize::M, 500., &Monospace);
    assert_eq!(compact.primitives[0].id, expanded.primitives[0].id);
    assert_eq!(
        v.expanded.leading,
        Some(
            View::spinner(Some(48.), Some(Color::rgba(0x11aabbcc)))
                .key("busy")
                .opacity(0.8)
        )
    );
    Ok(())
}

#[test]
fn series_copy_dense_normalized_samples_and_reject_invalid_inputs() -> Result<()> {
    let lua = vm()?;
    let (v, _) = views(
        lua.load(
            r#"
        for _, chart in ipairs {ui.sparkline, ui.equalizer, ui.waveform} do
            for _, invalid in ipairs {
                {}, {1}, {0, nil, 1}, {[0]=0, 1, 1}, {0, 1, extra=1},
                {0, 0/0}, {0, math.huge}, {0, "1"}, {0, -1}, {2, 1},
                {0, 1+2^-27}, {0, -1e-60},
            } do assert(not pcall(chart, invalid)) end
            local full = {}
            for i = 1, 128 do full[i] = i / 128 end
            chart(full)
            assert(not pcall(chart, full, {transition="numeric"}))
            assert(not pcall(chart, full, {transition=false}))
            full[129] = 1
            assert(not pcall(chart, full))
        end
        local t = {0, .25, 1}
        assert(not pcall(ui.waveform, t, {progress=2}))
        assert(not pcall(ui.waveform, t, {progress=1+2^-27}))
        assert(not pcall(ui.waveform, t, {progress=-1e-60}))
        assert(not pcall(ui.equalizer, t, {progress=.25}))
        local wave = ui.waveform(t, {progress=.5, transition="none"})
        t[2] = 0
        return {expanded={bottom=wave}}
    "#,
        )
        .eval()?,
    )?;
    let ViewKind::Series(s) = v.expanded.bottom.unwrap().kind else {
        panic!("expected a waveform")
    };
    assert_eq!(s.kind, SeriesKind::Waveform);
    assert_eq!(&*s.samples, &[0., 0.25, 1.]);
    assert_eq!(s.progress, 0.5);
    assert!(s.instant);
    Ok(())
}

#[test]
fn ring_center_keeps_the_outer_key_inset_and_callback_path() -> Result<()> {
    let lua = vm()?;
    let (v, actions) = views(
        lua.load(
            r##"
        local opts = {key="dial", width=3, start_angle=-450, direction="counterclockwise",
            segments=8, color="#aabbccdd", opacity=.8, center=ui.symbol("Timer", {size=20})}
        local compact = ui.ring(1.2, opts)
        opts.frame, opts.center = {w=60,h=56}, ui.button(ui.text("go"), function() return 42 end)
        return {compact={leading=compact}, expanded={leading=ui.ring(.5, opts)}}
    "##,
        )
        .eval()?,
    )?;
    let compact = layout::compact(&v, 500., CompactKind::Single, None, &Monospace);
    let dial = &compact.primitives[0];
    let center = &compact.primitives[1];
    assert_eq!(dial.rect, Rect::new(6., 6., 22., 22.));
    assert_eq!(center.rect, Rect::new(9., 9., 16., 16.));
    assert_eq!((dial.opacity, center.opacity), (0.8, 0.8));
    let layout::Paint::Ring(r) = dial.paint else {
        panic!()
    };
    assert_eq!(
        r,
        Ring {
            value: 1.,
            binding: None,
            width: Some(3.),
            color: Some(Color::rgba(0xaabbccdd)),
            start_angle: 270.,
            clockwise: false,
            round: false,
            segments: 8,
            gauge: false,
        }
    );
    let expanded = layout::expanded(&v, ExpandedSize::M, 500., &Monospace);
    let button = expanded.buttons().next().unwrap();
    assert_eq!(expanded.primitives[0].id, dial.id);
    assert_eq!(button.id, center.id);
    assert_eq!(button.rect.center(), expanded.primitives[0].rect.center());
    assert_eq!(
        actions
            .get(&button.id, &button.path, Action::Button, false)
            .unwrap()
            .call::<u8>(())?,
        42
    );
    assert!(
        !layout::compact(&v, 500., CompactKind::Single, Some(&expanded), &Monospace).has_elements()
    );
    Ok(())
}

#[test]
fn dial_angle_wraps_before_rounding_to_dip_precision() -> Result<()> {
    let lua = vm()?;
    let (v, _) = views(
        lua.load(
            r#"
        local opts = {start_angle=360000000090, cap="round"}
        return {compact={leading=ui.ring(1,opts),trailing=ui.gauge(1,opts)}}
    "#,
        )
        .eval()?,
    )?;
    for dial in [v.compact_leading, v.compact_trailing] {
        let ViewKind::Ring(r) = dial.unwrap().kind else {
            panic!()
        };
        assert_eq!(r.ring.start_angle, 90.);
        assert!(r.ring.round);
    }
    Ok(())
}

#[test]
fn gauge_reverses_around_the_bottom_opening_and_clamps_to_the_frame() -> Result<()> {
    let lua = vm()?;
    let (v, _) = views(
        lua.load(
            r#"
        return {compact={leading=ui.gauge(-1), trailing=ui.gauge(1, {
            direction="counterclockwise", segments=60, width=1000, center=ui.symbol("Clock")
        })}}
    "#,
        )
        .eval()?,
    )?;
    let layout = layout::compact(&v, 500., CompactKind::Single, None, &Monospace);
    assert_eq!(layout.primitives.len(), 2);
    let [layout::Paint::Ring(a), layout::Paint::Ring(b)] =
        [&layout.primitives[0].paint, &layout.primitives[1].paint]
    else {
        panic!()
    };
    assert!(a.gauge && b.gauge && a.clockwise && !b.clockwise);
    assert_eq!(
        (a.start_angle, a.value, a.stroke(22.), a.segments),
        (225., 0., 2., 1)
    );
    assert_eq!(
        (b.start_angle, b.value, b.stroke(22.), b.segments),
        (135., 1., 11., 60)
    );
    Ok(())
}

#[test]
fn progress_validates_options_and_keeps_defaults_on_the_plain_path() -> Result<()> {
    let lua = vm()?;
    let (v, _) = views(
        lua.load(
            r##"
        for _, opts in ipairs {
            {buffer=0/0}, {buffer="0.2"}, {segments=0}, {segments=65}, {segments=2.5},
            {segments=64.0000001}, {segments="2"}, {segments=0/0},
            {indeterminate=1}, {indeterminate="false"}, {track="#GG0000"}
        } do
            assert(not pcall(ui.progress, 0.5, opts))
        end
        assert(not pcall(ui.progress, 1/0, {indeterminate=true}))
        return {
            compact = {leading=ui.progress(2, {segments=1, indeterminate=false, track="#FFFFFF1A"})},
            minimal = ui.ring(0.5, {buffer=1, segments=2, indeterminate=true}),
            expanded = {
                center=ui.progress(-1, {indeterminate=true}),
                bottom=ui.progress(.6, {key="sync", buffer=.3, segments=64, track="#12345678", color="#abcdef"}),
            },
        }
    "##,
        )
        .eval()?,
    )?;
    assert_eq!(v.compact_leading, Some(View::progress(1., None)));
    // 圆环只接受自己的分段参数，线性进度的缓冲和不确定态不会串到圆环。
    let mut ring = View::ring(0.5, None);
    let ViewKind::Ring(r) = &mut ring.kind else {
        unreachable!()
    };
    r.ring.segments = 2;
    assert_eq!(v.minimal, Some(ring));
    assert!(matches!(v.expanded.center.unwrap().kind, ViewKind::ProgressBar(b) if b.indeterminate));
    let bar = v.expanded.bottom.unwrap();
    assert_eq!(bar.common.key, Some("sync".into()));
    let ViewKind::ProgressBar(b) = bar.kind else {
        panic!("expected an extended progress bar");
    };
    assert_eq!(
        (b.progress.value, b.buffer, b.segments),
        (0.6, Some(0.6), 64)
    );
    assert_eq!(b.progress.color, Some(Color::rgb(0xabcdef)));
    assert_eq!(b.track, Color::rgba(0x12345678));
    Ok(())
}

#[test]
fn text_progress_snapshots_plain_and_clock_parts_and_validates_their_options() -> Result<()> {
    let lua = vm()?;
    crate::clock::install(&lua, &lua.globals(), Default::default())?;
    let (views, _) = views(
        lua.load(
            r##"
        local c = clock{position_ms=1500, rate=0}
        for _, bad in ipairs{false, "0.5", c, {}, 0/0, math.huge, -1e-60, 1+2^-27} do
            assert(not pcall(ui.text, {{text="x", progress=bad}}))
        end
        for _, bad in ipairs{{reveal="fade"}, {reveal=false}, {fill_color="#123"}} do
            assert(not pcall(ui.text, {{text="x", progress=0}}, bad))
        end
        local span = {text="甲", progress=.5}
        local label = ui.text({"🎵", span, {text="", progress=1},
            {text="乙", progress=c:progress(1000, 3000), color="#abcdef", highlight=true}},
            {fill_color="#FFAD8980", reveal="step"})
        span.progress = 1
        return {compact={leading=label, trailing=ui.text{{text="0", progress=0}}}}
    "##,
        )
        .eval()?,
    )?;
    let ViewKind::Text(t) = views.compact_leading.unwrap().kind else {
        panic!()
    };
    assert_eq!(t.fill_color, Some(Color::rgba(0xffad8980)));
    assert_eq!(t.reveal, TextReveal::Step);
    assert_eq!(t.spans.len(), 2);
    assert_eq!(t.spans[0].range, 2..3);
    assert_eq!(t.spans[1].range, 3..4);
    assert_eq!(t.spans[1].color, Some(Color::rgb(0xabcdef)));
    assert!(t.spans[1].highlight);
    let sample = |s: &TextSpan| s.progress.unwrap().sample(std::time::Duration::ZERO);
    assert_eq!(sample(&t.spans[0]), 0.5);
    assert_eq!(sample(&t.spans[1]), 0.25);
    let ViewKind::Text(t) = views.compact_trailing.unwrap().kind else {
        panic!()
    };
    assert_eq!(t.fill_color, None);
    assert_eq!(t.reveal, TextReveal::Sweep);
    assert_eq!(sample(&t.spans[0]), 0.);
    Ok(())
}

#[test]
fn text_parts_snapshot_unicode_ranges_and_reject_malformed_input() -> Result<()> {
    let lua = vm()?;
    let (views, _) = views(
        lua.load(
            r##"
        local span = {text = "é", color = "#30D15880", highlight = true}
        local label = ui.text({"👩‍💻", span, " • ", {text = "文件", highlight = true}},
            {key = "file", truncate = "middle", color = "#FFFFFF"})
        span.text, span.color, span.highlight = "changed", "#000000", false
        for _, bad in ipairs({
            {}, {[1] = "a", [3] = "b"}, {text = "not an array"}, {{}}, {false},
            {{text = 1}}, {{text = "\255"}}, {{text = "a", color = "red"}},
            {{text = "b", highlight = 1}},
        }) do assert(not pcall(ui.text, bad)) end
        assert(not pcall(ui.text, "abc", {truncate = "start"}))
        assert(not pcall(ui.text, "abc", {transition = "blur"}))
        local parts = {}
        for i = 1, 64 do parts[i] = "" end
        assert(pcall(ui.text, parts))
        parts[65] = ""
        assert(not pcall(ui.text, parts))
        return {compact = {leading = label, trailing = ui.text(123)},
                minimal = ui.text({"1", {text = "2"}, {text = "", highlight = true}}),
                expanded = {center = ui.text("文件", {truncate = "head", transition = "none"})}}
    "##,
        )
        .eval()?,
    )?;
    assert_eq!(
        views.compact_trailing,
        Some(View::text("123", TextStyle::Label))
    );
    assert_eq!(views.minimal, Some(View::text("12", TextStyle::Label)));
    let ViewKind::Text(label) = views.compact_leading.unwrap().kind else {
        panic!("expected one text node");
    };
    assert_eq!(label.content.as_ref(), "👩‍💻e\u{301} • 文件");
    assert_eq!(label.color, Some(Color::TEXT_PRIMARY));
    assert_eq!(label.truncate, Truncate::Middle);
    assert_eq!(
        label.spans.as_ref(),
        [
            TextSpan {
                range: 5..7,
                color: Some(Color::rgba(0x30d15880)),
                highlight: true,
                progress: None,
            },
            TextSpan {
                range: 10..12,
                color: None,
                highlight: true,
                progress: None,
            },
        ]
    );
    assert!(
        matches!(views.expanded.center.unwrap().kind, ViewKind::Text(t)
        if t.truncate == Truncate::Head && t.transition == Some(ContentTransition::Instant))
    );
    Ok(())
}

#[test]
fn text_scroll_validates_one_line_and_snapshots_one_driver() -> Result<()> {
    let lua = vm()?;
    crate::clock::install(&lua, &lua.globals(), Default::default())?;
    let (v, _) = views(
        lua.load(
            r#"
        for _, bad in ipairs {
            false, 1, {mode="wrap"}, {unknown=1}, {speed=32,duration_ms=1000},
            {speed="32"}, {speed=0}, {speed=-1}, {speed=0/0}, {speed=math.huge},
            {duration_ms=0}, {duration_ms=1+2^-27}, {duration_ms=4294967296},
            {delay_ms=-1}, {delay_ms="1"}, {mode="bounce",end_delay_ms=0.5},
            {end_delay_ms=100}, {gap=0}, {mode="loop",gap=-1e-60}, {mode="loop",gap=1/0},
            {progress=false}, {progress=1+2^-27}, {progress=0,mode="once"}, {progress=1,delay_ms=0},
            {progress=.5,speed=32}, {progress=.5,duration_ms=1},
        } do assert(not pcall(ui.text, "x", {scroll=bad})) end
        for _, lines in ipairs {2, 1+2^-27} do
            assert(not pcall(ui.text, "x", {scroll={}, lines=lines}))
        end
        for _, br in ipairs {"\r", "\n", "\r\n", "\v", "\f", "\194\133", "\226\128\168", "\226\128\169"} do
            assert(not pcall(ui.text, {"a", {text=br}, "b"}, {scroll={}}))
        end
        assert(not pcall(ui.text, "123", {scroll={}, transition="numeric"}))
        local opts = {mode="loop", speed=12.5, gap=0}
        local label = ui.text({"星河", {text="工作室", highlight=true}}, {scroll=opts, truncate="head"})
        opts.gap = 80
        return {
            compact={leading=ui.text("x", {scroll={}}), trailing=label},
            minimal=ui.text("a", {scroll={progress=clock{position_ms=50, rate=0}:progress(0,100)}}),
            expanded={
                center=ui.text("y", {scroll={mode="bounce", duration_ms=500, delay_ms=120, end_delay_ms=80}}),
                bottom=ui.text("z", {scroll={progress=.25}}),
            },
        }
    "#,
        )
        .eval()?,
    )?;
    let text = |view: Option<View>| match view.unwrap().kind {
        ViewKind::Text(t) => t,
        _ => unreachable!(),
    };
    assert_eq!(
        text(v.compact_leading).scroll,
        Some(TextScroll::Auto {
            mode: ScrollMode::Once,
            speed: 32.,
            duration_ms: None,
            delay_ms: 0,
            end_delay_ms: 0,
            gap: 24.,
        })
    );
    let label = text(v.compact_trailing);
    assert_eq!(label.truncate, Truncate::Head);
    assert_eq!(label.spans[0].range, 2..5);
    let Some(TextScroll::Progress(binding)) = text(v.minimal).scroll else {
        unreachable!()
    };
    assert_eq!(binding.sample(std::time::Duration::MAX), 0.5);
    assert!(matches!(
        label.scroll,
        Some(TextScroll::Auto {
            mode: ScrollMode::Loop,
            speed: 12.5,
            gap: 0.,
            ..
        })
    ));
    assert!(matches!(
        text(v.expanded.center).scroll,
        Some(TextScroll::Auto {
            mode: ScrollMode::Bounce,
            duration_ms: Some(500),
            delay_ms: 120,
            end_delay_ms: 80,
            ..
        })
    ));
    assert_eq!(
        text(v.expanded.bottom).scroll,
        Some(TextScroll::Progress(
            island_core::clock::ProgressBinding::fixed(0.25)
        ))
    );
    Ok(())
}

#[test]
fn canvas_records_local_geometry_immediately_and_releases_the_recorder() -> Result<()> {
    let lua = vm()?;
    let (v, _) = views(
        lua.load(
            r##"
        local points = {{x=-1, y=2}, {3, 4}, {5, 6, x=7}, n=3}
        local recorded = false
        ui.canvas(0, 0, function(g)
            g:line(0, 0, 1, 1, {width=0})
            g:path(points, {width=0})
            g:fill(points, {width=0})
            recorded = true
        end)
        assert(recorded)
        local canvas = ui.canvas(20, 10, function(g)
            g:line(-1, 1, 2, 3, {color="#fF008080", width=1.5})
            g:rect(1, 2, 3, 4, {corner=2})
            g:path(points, {closed=true, width=.5})
            g:fill(points, {color="#abcdef"})
            saved = g
        end, {key="glyph", frame={h=6}, opacity=.5})
        points[1].x = 200
        assert(not pcall(function() saved:line(1, 2, 3, 4) end))
        return {minimal=canvas}
    "##,
        )
        .eval()?,
    )?;
    let points = [(-1., 2.), (3., 4.), (7., 6.)];
    assert_eq!(
        v.minimal,
        Some(
            View::canvas(
                20.,
                10.,
                [
                    CanvasOp::Line {
                        from: (-1., 1.),
                        to: (2., 3.),
                        width: 1.5,
                        color: Color::rgba(0xff008080).into()
                    },
                    CanvasOp::Rect {
                        rect: Rect::new(1., 2., 3., 4.),
                        corner: 2.,
                        color: Color::TEXT_PRIMARY.into()
                    },
                    CanvasOp::Path {
                        points: points.into(),
                        width: 0.5,
                        closed: true,
                        fill: false,
                        color: Color::TEXT_PRIMARY.into()
                    },
                    CanvasOp::Path {
                        points: points.into(),
                        width: 1.,
                        closed: true,
                        fill: true,
                        color: Color::rgb(0xabcdef).into()
                    },
                ]
            )
            .key("glyph")
            .frame(None, Some(6.))
            .opacity(0.5)
        )
    );
    Ok(())
}

#[test]
fn canvas_scroll_validates_before_recording_and_snapshots_once() -> Result<()> {
    let (views, _) = views(
        vm()?
            .load(
                r#"
            local calls = 0
            local function draw(g)
                calls = calls + 1
                g:rect(1, 1, 2, 2)
            end
            for _, bad in ipairs({false, "x", {}, {axis="z",period_ms=500}, {period_ms=500}}) do
                assert(not pcall(ui.canvas, 8, 8, draw, {scroll=bad}))
            end
            for _, ms in ipairs({499, 60001, 600.5, "1000", 1/0, 0/0, false}) do
                assert(not pcall(ui.canvas, 8, 8, draw, {scroll={axis="y",period_ms=ms}}))
            end
            assert(not pcall(ui.canvas, 8, 8, draw, {transition="fade"}))
            local scroll = {axis="x",period_ms=500}
            local x = ui.canvas(8, 8, draw, {scroll=scroll, transition="none"})
            scroll.axis, scroll.period_ms = "y", 60000
            local y = ui.canvas(8, 8, draw, {scroll=scroll})
            assert(calls == 2)
            return {minimal=x, compact={leading=y}}
        "#,
            )
            .eval()?,
    )?;
    for (view, vertical, ms, instant) in [
        (views.minimal, false, 500, true),
        (views.compact_leading, true, 60000, false),
    ] {
        let ViewKind::Canvas(c) = view.unwrap().kind else {
            panic!()
        };
        let scroll = c.scroll.unwrap();
        assert_eq!(c.instant, instant);
        assert_eq!((scroll.vertical, scroll.period_ms.get()), (vertical, ms));
    }
    Ok(())
}

#[test]
fn canvas_snapshots_gradients_and_rolls_back_only_the_failed_clip() -> Result<()> {
    let lua = vm()?;
    let (views, _) = views(
        lua.load(
            r##"
        local chart = ui.canvas(40, 20, function(g)
            local stops = {{0, "#123456"}, {1, "#ABCDEF80"}}
            local tint = g:linear_gradient(0, 0, 40, 0, stops)
            stops[1][2] = "#FFFFFF"
            g:arc(10, 10, 8, 0, 0)
            g:arc(10, 10, 8, -360000000090, -270, {color=tint, width=2})
            g:clip(1, 2, 30, 10, function(inner)
                assert(not pcall(function()
                    inner:clip(0, 0, 2, 2, function()
                        g:rect(0, 0, 2, 2)
                        error("discard")
                    end)
                end))
                g:clip(5, 0, 24, 20, function(g)
                    g:bezier({{1,2}, {x=3,y=4}, {5,6}}, {color=tint})
                end)
                inner:bezier({{1,2}, {3,4}, {5,6}, {7,8}})
            end)
            g:clip(0, 0, 0, 8, function(g) g:line(1,2,3,4) end)
            g:rect(32, 0, 8, 8, {color=g:radial_gradient(36, 4, 4, stops)})
        end)
        return {minimal=chart}
    "##,
        )
        .eval()?,
    )?;
    let ViewKind::Canvas(canvas) = views.minimal.unwrap().kind else {
        panic!()
    };
    let [
        CanvasOp::Arc {
            center,
            radius,
            start,
            sweep,
            width,
            color: CanvasBrush::Gradient(linear),
        },
        CanvasOp::Clip {
            rect: inner,
            ops: clipped,
        },
        CanvasOp::Clip { rect, ops },
        CanvasOp::Rect {
            color: CanvasBrush::Gradient(radial),
            ..
        },
    ] = &*canvas.ops
    else {
        panic!("{canvas:?}")
    };
    assert_eq!(
        (*center, *radius, *start, *sweep, *width),
        ((10., 10.), 8., -90., -270., 2.)
    );
    assert_eq!(*rect, Rect::new(1., 2., 30., 10.));
    assert_eq!(*inner, Rect::new(5., 2., 24., 10.));
    assert_eq!(
        linear.kind,
        GradientKind::Linear {
            from: (0., 0.),
            to: (40., 0.)
        }
    );
    assert_eq!(
        &*linear.stops,
        &[(0., Color::rgb(0x123456)), (1., Color::rgba(0xabcdef80))]
    );
    assert_eq!(
        radial.kind,
        GradientKind::Radial {
            center: (36., 4.),
            radius: 4.
        }
    );
    assert_eq!(radial.stops[0].1, Color::TEXT_PRIMARY);
    let [
        CanvasOp::Bezier {
            control2: Some((5., 6.)),
            to: (7., 8.),
            ..
        },
    ] = &**ops
    else {
        panic!("{ops:?}")
    };
    assert!(matches!(&**clipped, [CanvasOp::Bezier {
        from: (1., 2.), control1: (3., 4.), control2: None, to: (5., 6.),
        color: CanvasBrush::Gradient(tint), ..
    }] if std::sync::Arc::ptr_eq(tint, linear)));
    Ok(())
}

#[test]
fn canvas_flattens_deep_clips_in_order_and_discards_failed_subtrees() -> Result<()> {
    let (views, _) = views(
        vm()?
            .load(
                r##"
        return {minimal=ui.canvas(40, 20, function(g)
            local stops = {}
            for i = 0, 256 do stops[i+1] = {i/256, "#FFFFFF"} end
            local tint = g:linear_gradient(0, 0, 40, 0, stops)
            local function nested(n)
                if n == 0 then return g:rect(0, 0, 40, 20, {color=tint}) end
                g:clip(n/256, 0, 20, 12, function() nested(n-1) end)
            end
            g:clip(0, 3, 40, 20, function()
                g:line(0, 0, 1, 1)
                assert(not pcall(g.clip, g, 0, 0, 40, 20, function()
                    nested(256)
                    error("discard even completed inner clips")
                end))
                nested(256)
                g:clip(0, 0, 2, 2, function() g:line(0,0,1,1) end)
                g:rect(0, 0, 1, 1)
            end)
        end)}
    "##,
            )
            .eval()?,
    )?;
    let ViewKind::Canvas(canvas) = views.minimal.unwrap().kind else {
        panic!()
    };
    let [
        CanvasOp::Clip {
            rect: first,
            ops: before,
        },
        CanvasOp::Clip { rect, ops },
        CanvasOp::Clip {
            rect: last,
            ops: after,
        },
    ] = &*canvas.ops
    else {
        panic!("{canvas:?}")
    };
    assert_eq!(first, last);
    assert!(matches!(&**before, [CanvasOp::Line { .. }]));
    assert!(matches!(&**after, [CanvasOp::Rect { .. }]));
    assert_eq!(*rect, Rect::new(1., 3., 19. + 1. / 256., 9.));
    assert!(
        matches!(&**ops, [CanvasOp::Rect { color: CanvasBrush::Gradient(g), .. }] if g.stops.len() == 257)
    );
    Ok(())
}

#[test]
fn canvas_suspended_clip_cannot_roll_back_another_coroutines_writes() -> Result<()> {
    let (views, _) = views(
        vm()?
            .load(
                r#"
        return {minimal=ui.canvas(16, 16, function(g)
            local co = coroutine.create(function()
                g:clip(0, 0, 1, 1, function()
                    g:line(0, 0, 1, 1)
                    coroutine.yield()
                    error("rollback")
                end)
            end)
            assert(coroutine.resume(co))
            assert(not pcall(g.rect, g, 4, 4, 2, 2))
            assert(not pcall(g.clip, g, 0, 0, 1, 1, function() end))
            assert(not coroutine.resume(co))
            g:rect(4, 4, 2, 2)
        end)}
    "#,
            )
            .eval()?,
    )?;
    let ViewKind::Canvas(canvas) = views.minimal.unwrap().kind else {
        panic!()
    };
    assert!(matches!(&*canvas.ops, [CanvasOp::Rect { .. }]));
    Ok(())
}

#[test]
fn canvas_rejects_invalid_geometry_and_stops_before_publication() -> Result<()> {
    vm()?
        .load(
            r##"
        assert(not pcall(ui.canvas, -1, 4, function() end))
        ui.canvas(8, 8, function(g)
            local stops = {{0, "#000000"}, {1, "#FFFFFF"}}
            assert(not pcall(g.line, g, 0,0,8,8, {color=g}))
            assert(not pcall(g.rect, g, 0,0,8,8, {corner=-1}))
            assert(not pcall(g.linear_gradient, g, 1, 2, 1, 2, stops))
            assert(not pcall(g.linear_gradient, g, -2e38, 0, 2e38, 0, stops))
            assert(not pcall(g.radial_gradient, g, 0, 0, 0, stops))
            assert(not pcall(g.radial_gradient, g, 2e38, 0, 2e38, stops))
            for _, bad in ipairs({
                {}, {stops[1]}, {stops[1], [3]=stops[2]},
                {stops[2], stops[1]}, {stops[1], stops[1]},
                {{-1,"#000000"}, stops[2]}, {stops[1], {1.1,"#FFFFFF"}},
                {{-1e-50,"#000000"}, stops[2]}, {stops[1], {1.00000001,"#FFFFFF"}},
                {{0.99999999,"#000000"}, stops[2]},
                {stops[1], {0/0,"#FFFFFF"}}, {stops[1], {1,"#fff"}}
            }) do
                assert(not pcall(g.linear_gradient, g, 0, 0, 8, 0, bad))
            end
            assert(not pcall(g.arc, g, 4,4,0,0,90))
            assert(not pcall(g.arc, g, 4,4,1,0,-361))
            assert(not pcall(g.arc, g, 4,4,1,0,360.000001))
            assert(not pcall(g.arc, g, 4,4,1,0,-360.000001))
            assert(not pcall(g.arc, g, 4,4,1,1/0,90))
            assert(not pcall(g.arc, g, 4,4,1,0,90,{width=0}))
            assert(not pcall(g.bezier, g, {{0,0},{1,2}}))
            assert(not pcall(g.bezier, g, {{0,0},{1,0/0},{2,2}}))
            assert(not pcall(g.bezier, g, {{0,0},{1,1},{2,2},{3,3},{4,4}}))
            assert(not pcall(g.clip, g, 0,0,-1,1, function() end))
            assert(not pcall(g.clip, g, 2e38,0,2e38,1, function() end))
            assert(not pcall(g.clip, g, 0,0,1,1, false))
        end)
    "##,
        )
        .exec()
}

#[test]
fn button_paths_and_explicit_keys_resolve_against_only_the_new_tree() -> Result<()> {
    let lua = vm()?;
    let page: Function = lua
        .load(
            r#"
        return function(updated)
            local function button(value, key)
                return ui.button(ui.text("x"), function() return value end, {key=key})
            end
            local label = updated and "new" or "old"
            local shared = button(label.." expanded", "shared")
            local outer = ui.button(button(label.." nested"), function() end, {key="container"})
            local a, b = shared, button("old action", "removed")
            if updated then a, b = button("other action", "other"), shared end
            local row = {a, b, outer}
            if updated then table.insert(row, 3, ui.hstack{button("wrong nested")}) end
            return {
                compact={leading=button(label.." compact", "shared"),
                         vertical=button(label.." side", "shared")},
                expanded={leading=button(label.." unkeyed"),bottom=ui.hstack(row)},
            }
        end
    "#,
        )
        .eval()?;
    let (old, _) = views(page.call(false)?)?;
    let (_, buttons) = views(page.call(true)?)?;
    let compact = layout::compact(&old, 500., CompactKind::Single, None, &Monospace);
    let expanded = layout::expanded(&old, ExpandedSize::M, 500., &Monospace);
    let labels = |p: &layout::Primitive| -> Result<Option<String>> {
        buttons
            .get(&p.id, &p.path, Action::Button, false)
            .map(|f| f.call(()))
            .transpose()
    };
    assert_eq!(
        labels(compact.buttons().next().unwrap())?.as_deref(),
        Some("new compact")
    );
    let mut side = compact.buttons().next().unwrap().clone();
    side.path.slot = Slot::CompactVertical;
    assert_eq!(labels(&side)?.as_deref(), Some("new side"));
    let at = |slot, path: &[usize]| {
        expanded
            .buttons()
            .find(|p| p.path.slot == slot && &*p.path.children == path)
            .unwrap()
    };
    assert_eq!(
        labels(at(Slot::Leading, &[]))?.as_deref(),
        Some("new unkeyed")
    );
    assert_eq!(
        labels(at(Slot::Bottom, &[0]))?.as_deref(),
        Some("new expanded")
    );
    assert_eq!(labels(at(Slot::Bottom, &[1]))?, None);
    let nested = at(Slot::Bottom, &[2, 0]);
    assert!(matches!(nested.id, NodeId::Stable(Identity::Child(..))));
    assert_eq!(labels(nested)?.as_deref(), Some("new nested"));
    Ok(())
}

#[test]
fn late_path_clicks_respect_layouts_duplicate_keys_and_keyed_replacements() -> Result<()> {
    let lua = vm()?;
    let page: Function = lua
        .load(
            r#"
        return function(updated)
            local function button(key, label)
                return ui.button(ui.text("x"), function() return label end, {key=key})
            end
            return {
                compact={leading=ui.hstack{key="group",button("duplicate","hidden")},
                         trailing=button("duplicate","visible")},
                minimal=button("duplicate", "minimal"),
                expanded={
                    leading=ui.text("first", {key="duplicate"}),
                    center=button("duplicate", "duplicate in center"),
                    trailing=button(updated and "replacement" or nil, "trailing"),
                    bottom=ui.hstack{key="group",ui.text("moved")}
                },
            }
        end
    "#,
        )
        .eval()?;
    let (old, _) = views(page.call(false)?)?;
    let (_, callbacks) = views(page.call(true)?)?;
    let minimal = layout::minimal(&old, None, &Monospace);
    let expanded = layout::expanded(&old, ExpandedSize::M, 500., &Monospace);
    let button = minimal.buttons().next().unwrap();
    assert!(matches!(button.id, NodeId::Stable(Identity::Key(_))));
    let call = |p: &layout::Primitive| -> Result<Option<String>> {
        callbacks
            .get(&p.id, &p.path, Action::Button, false)
            .map(|f| f.call(()))
            .transpose()
    };
    assert_eq!(call(button)?.as_deref(), Some("minimal"));
    let anchor = layout::compact(&old, 500., CompactKind::Single, Some(&expanded), &Monospace);
    let visible = anchor.buttons().next().unwrap();
    assert_eq!(call(visible)?.as_deref(), Some("visible"));
    let (_, without_minimal) = views(
        lua.load(
            r#"{
        compact={leading=ui.button(ui.text("other"),function() end,{key="duplicate"})}
    }"#,
        )
        .eval()?,
    )?;
    assert!(
        without_minimal
            .get(&button.id, &button.path, Action::Button, false)
            .is_none()
    );
    let duplicate = expanded
        .buttons()
        .find(|p| p.path.slot == Slot::Center)
        .unwrap();
    assert!(matches!(duplicate.id, NodeId::Path(_)));
    assert_eq!(call(duplicate)?.as_deref(), Some("duplicate in center"));
    let replaced = expanded
        .buttons()
        .find(|p| p.path.slot == Slot::Trailing)
        .unwrap();
    assert!(matches!(replaced.id, NodeId::Path(_)));
    assert_eq!(call(replaced)?, None);
    Ok(())
}

#[test]
fn button_options_are_strict_and_an_inert_parent_revokes_nested_actions() -> Result<()> {
    let lua = vm()?;
    let make: Function = lua
        .load(
            r#"
        local child, click = ui.text("调节"), function() return "click" end
        for _, opts in ipairs {
            {loading=1}, {selected="no"}, {disabled=0}, {on_long_press=true},
            {coverage=true}, {coverage="plain"}, {coverage="card"}, {style="bounds"},
            {accessible_name=42}, {accessible_name="　 "}, {accessible_name="a\0b"},
            {repeat_ms=49}, {repeat_ms=60001}, {repeat_ms=100.5}, {repeat_ms="100"},
            {repeat_ms=0/0}, {repeat_ms=math.huge},
        } do assert(not pcall(ui.button, child, click, opts)) end
        assert(not pcall(ui.button, child, nil, {selected=true}))
        assert(ui.button(child, nil, {disabled=true}))
        assert(ui.button(child, nil, {loading=true}))
        return function(opts)
            local inner = ui.button(child, click, {key="in", repeat_ms=50})
            return {expanded={bottom=ui.button(inner, click, opts)}}
        end
    "#,
        )
        .eval()?;
    let (v, actions) = views(make.call(())?)?;
    let l = layout::expanded(&v, ExpandedSize::M, 500., &Monospace);
    let inner = l.buttons().nth(1).unwrap();
    let layout::Paint::Button(b) = &inner.paint else {
        unreachable!()
    };
    let hold = Action::Hold(b.hold.unwrap());
    let repeat = actions.get(&inner.id, &inner.path, hold, false).unwrap();
    assert_eq!(repeat.call::<String>(())?, "click");
    for (opts, plain, bounds) in [
        ("{}", false, false),
        ("{style='plain'}", true, false),
        ("{coverage='bounds'}", false, true),
        ("{coverage='bounds', style='plain'}", true, true),
    ] {
        let (v, actions) = views(make.call(lua.load(opts).eval::<Table>()?)?)?;
        let l = layout::expanded(&v, ExpandedSize::M, 500., &Monospace);
        let outer = l.buttons().next().unwrap();
        let layout::Paint::Button(button) = &outer.paint else {
            unreachable!()
        };
        assert_eq!((button.plain, button.bounds), (plain, bounds));
        assert_eq!(outer.radius == 0., bounds);
        let click = actions
            .get(&outer.id, &outer.path, Action::Button, false)
            .unwrap();
        assert_eq!(click.call::<String>(())?, "click");
    }
    for opts in [
        "{disabled=true}",
        "{loading=true}",
        "{opacity=0}",
        "{frame={w=0}}",
    ] {
        let (_, actions) = views(make.call(lua.load(opts).eval::<Table>()?)?)?;
        assert!(actions.get(&inner.id, &inner.path, hold, false).is_none());
        assert!(
            actions
                .get(&inner.id, &inner.path, Action::Button, false)
                .is_none()
        );
    }
    Ok(())
}

#[test]
fn list_rejects_invalid_rows_and_slots_before_publication() -> Result<()> {
    let lua = vm()?;
    lua.load(
        r#"
        local a, b = {key="a", title="会议"}, {key="b", title="提醒"}
        for _, bad in ipairs {
            {}, {a}, {key="", a}, {key="q"}, {key="q", a, a}, {key="q", a, b, a},
            {key="q", [2]=b}, {key="q", a, [3]=b}, {key="q", a, [0]=b},
            {key="q", a, frame={h=5}}, {key="q", ui.text("not a row")},
        } do assert(not pcall(ui.list, bad)) end
        for _, bad in ipairs {
            {title="a"}, {key=" ",title="a"}, {key=1,title="a"}, {key="a"},
            {key="x\0y",title="a"}, {key="a",title="a",trailing=5},
            {key="a",title="  "}, {key="a",title="x\ny"}, {key="a",title=false},
            {key="a",title="a",icon="Timre"}, {key="a",title="a",trailing={}},
            {key="a",title="a",subtitle=false}, {key="a",title="a",on_click=true},
            {key="a",title="a",on_clik=function() end},
        } do assert(not pcall(ui.list, {key="q", bad})) end
        one = ui.list {key="q", a}
        two = ui.list {key="q", a, b}
        a.title = "改写原表"
    "#,
    )
    .exec()?;
    for bad in [
        "{compact={leading=one}}",
        "{minimal=one}",
        "{expanded={center=one}}",
        "{expanded={size='s',bottom=one}}",
        "{expanded={bottom=two}}",
        "{expanded={size='l',bottom=ui.vstack{two}}}",
        "{expanded={center=ui.pager{one}}}",
        "{expanded={center=ui.pager{ui.text('x')},bottom=ui.hstack{one}}}",
        "{expanded={bottom=ui.button(one,function() end)}}",
    ] {
        assert!(views(lua.load(bad).eval()?).is_err(), "{bad}");
    }
    // 整页列表允许翻页，但其他 Slot 的分页器不能为嵌套列表开例外。
    views(
        lua.load("{expanded={size='l',bottom=ui.pager{one,two}}}")
            .eval()?,
    )?;
    let (v, _) = views(lua.load("{expanded={bottom=one}}").eval()?)?;
    let m = layout::expanded(&v, ExpandedSize::M, 500., &Monospace);
    assert_eq!(m.primitives.len(), 1);
    let title = &m.primitives[0];
    assert!(matches!(&title.paint, layout::Paint::Text(t) if &*t.text.content == "会议"));
    assert_eq!(title.rect.center().1, 106.);
    Ok(())
}

#[test]
fn list_keys_cannot_be_claimed_by_other_views_or_reused_by_replacement_rows() -> Result<()> {
    let lua = vm()?;
    let page: Function = lua
        .load(
            r#"
        local forged = "\0list\0q\0a"
        assert(not pcall(ui.text, "抢占", {key=forged}))
        assert(not pcall(ui.button, ui.text("冒用"), function() end, {key=forged}))
        return function(id)
            return {expanded={
                center=ui.text("普通 Key", {key="prefix" .. forged}),
                bottom=ui.list {key="q", {key=id, title=id, on_click=function() end}},
            }}
        end
    "#,
        )
        .eval()?;
    let (a, _) = views(page.call("a")?)?;
    let (_, b) = views(page.call("b")?)?;
    let old = layout::expanded(&a, ExpandedSize::M, 500., &Monospace);
    let row = old.buttons().next().unwrap();
    assert!(matches!(row.id, NodeId::Stable(_)));
    assert!(b.get(&row.id, &row.path, Action::Button, false).is_none());
    Ok(())
}

#[test]
fn narrow_list_shrinks_the_reading_without_losing_the_title() -> Result<()> {
    let lua = vm()?;
    let (v, _) = views(
        lua.load(
            r#"
        return {expanded={bottom=ui.list {key="q", {
            key="a", icon="Bell", title=("Title"):rep(60), subtitle=("Caption"):rep(60),
            trailing=("0123456789"):rep(5), on_click=function() end,
        }}}}
    "#,
        )
        .eval()?,
    )?;
    for width in [200., 180., 500.] {
        let m = layout::expanded(&v, ExpandedSize::M, width, &Monospace);
        let text = |style| {
            m.primitives
                .iter()
                .find(|p| matches!(&p.paint, layout::Paint::Text(t) if t.text.style == style))
                .unwrap_or_else(|| panic!("missing {style:?} at {width} DIP"))
                .rect
        };
        let title = text(TextStyle::Label);
        let subtitle = text(TextStyle::Caption);
        let reading = text(TextStyle::Metric);
        assert_eq!(title.x, subtitle.x);
        assert!(title.width >= 25. && subtitle.width >= 22.);
        assert!(title.right().max(subtitle.right()) + 9.99 <= reading.x);
        if width == 500. {
            assert_eq!((title.width, reading.right()), (188., 346.));
        } else {
            assert!(title.width > reading.width);
        }
    }
    Ok(())
}

#[test]
fn list_aligns_mixed_rows_and_preserves_text_identity_when_controls_change() -> Result<()> {
    let lua = vm()?;
    let page: Function = lua
        .load(
            r#"
        return function(updated)
            local a = {key="a", title=string.rep("标题", 30), subtitle="副标题", trailing="19%"}
            local b = {key="b", title="提醒", trailing=string.rep("很长", 20)}
            if updated then
                b.icon = "Bell"
                a.on_click = function() end
                a, b = b, a
            end
            return {expanded={size="l", bottom=ui.list {key="q", a, b}}}
        end
    "#,
        )
        .eval()?;
    let layout = |updated| -> Result<_> {
        let (v, _) = views(page.call(updated)?)?;
        Ok(layout::expanded(&v, ExpandedSize::L, 500., &Monospace))
    };
    let old = layout(false)?;
    let new = layout(true)?;
    assert_eq!(old.buttons().count(), 0);
    assert_eq!(new.buttons().count(), 1);
    let button = new.buttons().next().unwrap();
    assert_eq!(button.rect, Rect::new(20., 142., 340., 38.));
    assert_eq!(button.radius, 19.);
    for p in &new.primitives {
        let r = p.rect;
        assert!(r.x >= 20. && r.right() <= 360. && r.y >= 88. && r.bottom() <= 186.);
        if let layout::Paint::Text(t) = &p.paint {
            let prior = old.primitives.iter().find(|q| q.id == p.id).unwrap();
            assert_eq!(prior.paint, p.paint);
            assert_eq!((prior.rect.y - r.y).abs(), 48.);
            if t.text.style == TextStyle::Metric {
                assert_eq!(r.right(), 346.);
                assert!(r.width <= 88.);
                assert_eq!(!t.cells.is_empty(), &*t.text.content == "19%");
            } else {
                assert_eq!(r.x, 60.);
                assert!(r.right() <= 248.);
                assert_eq!(t.text.transition, Some(ContentTransition::Fade));
            }
        }
    }
    Ok(())
}

#[test]
fn slider_and_toggle_actions_expire_when_the_same_key_becomes_read_only() -> Result<()> {
    let lua = vm()?;
    let page: Function = lua
        .load(
            r#"
        return function(mode, toggle)
            local opts = {key="level"}
            if mode == "width" then opts.frame = {w=0} end
            if mode == "height" then opts.frame = {h=0} end
            if mode == "padding" then opts.padding = {x=4} end
            local bar = toggle and ui.toggle(false, function() end, opts)
                or ui.slider(0.5, function() end, opts)
            if mode == "nested" then bar = ui.button(ui.hstack{bar}, function() end) end
            if mode == "hidden" then bar = ui.vstack{opacity=0, bar} end
            if mode == "parent" then bar = ui.vstack{frame={h=0}, ui.hstack{bar}} end
            if mode == "padding" then bar = ui.hstack{frame={w=8}, bar} end
            if mode == "hgap" then bar = ui.hstack{frame={w=8}, spacing=8, ui.symbol("Bell"), bar} end
            if mode == "vgap" then bar = ui.vstack{frame={h=8}, spacing=4, ui.spacer(), bar, ui.text("x")} end
            if mode == "empty" then bar = ui.hstack{frame={w=8}, spacing=8, ui.vstack{ui.spacer()}, bar} end
            if mode == "overlay" then bar = ui.zstack{frame={w=8}, spacing=8, ui.symbol("Bell"), bar} end
            if mode == "room" then bar = ui.hstack{frame={w=25}, spacing=8, ui.symbol("Bell"), bar} end
            if mode == "moved" then return {expanded={size="s", trailing=bar}} end
            return {compact={leading=bar}, minimal=bar,
                expanded={size=mode == "small" and "s" or "m", bottom=bar}}
        end
    "#,
        )
        .eval()?;
    for (toggle, action) in [(false, Action::Slider), (true, Action::Toggle(true))] {
        let (views_before, actions) = views(page.call(("visible", toggle))?)?;
        let layout = layout::expanded(&views_before, ExpandedSize::M, 500., &Monospace);
        let bar = &layout.primitives[0];
        assert!(actions.get(&bar.id, &bar.path, action, false).is_some());
        for slot in [Slot::CompactLeading, Slot::Minimal] {
            let mut path = bar.path.clone();
            path.slot = slot;
            assert!(actions.get(&bar.id, &path, action, false).is_none());
        }
        for mode in [
            "nested", "hidden", "small", "width", "height", "parent", "padding", "hgap", "vgap",
            "empty", "overlay", "room", "moved",
        ] {
            let (current, actions) = views(page.call((mode, toggle))?)?;
            let visible = matches!(mode, "empty" | "overlay" | "room" | "moved");
            let layout = layout::expanded(&current, current.expanded.size, 500., &Monospace);
            assert_eq!(
                layout
                    .primitives
                    .iter()
                    .any(|p| p.id == bar.id && p.opacity > 0. && p.parent_button.is_none()),
                visible,
                "{mode}, toggle={toggle}"
            );
            assert_eq!(
                actions.get(&bar.id, &bar.path, action, false).is_some(),
                visible,
                "{mode}, toggle={toggle}"
            );
        }
    }
    Ok(())
}

#[test]
fn pager_and_scroll_text_limits_are_checked_before_publication() -> Result<()> {
    let lua = vm()?;
    lua.load(
        r#"
        local pages = {}
        for i = 1, 8 do pages[i] = ui.text(tostring(i)) end
        full = ui.pager(pages)
        pages[9] = pages[1]
        assert(not pcall(ui.pager, pages))
        assert(not pcall(ui.pager, {}))
        assert(not pcall(ui.pager, {true}))
        assert(not pcall(ui.pager, {pages[1], on_change=false}))
        for _, bad in ipairs({false, "1", {}, -1, 0, 1.00000001, 3, math.huge, 0/0}) do
            assert(not pcall(ui.pager, {initial_page=bad, pages[1], pages[2]}))
        end
        assert(not pcall(ui.page_indicator, 0, 3))
        assert(not pcall(ui.page_indicator, 2, 1))
        assert(not pcall(ui.page_indicator, 1.5, 2))
        assert(not pcall(ui.page_indicator, 1.00000001, 2))
        assert(not pcall(ui.page_indicator, 2, 3.5))
        assert(not pcall(ui.page_indicator, 1, 9))
        for _, bad in ipairs({false, 1, {}, "\255"}) do
            assert(not pcall(ui.scroll_text, bad, {key="body"}))
        end
        assert(not pcall(ui.scroll_text, "x"))
        for _, opts in ipairs({
            {}, {key="x", lines=1}, {key="x", truncate="head"}, {key="x", transition="none"},
            {key="x", style="unknown"}, {key="x", color="red"}, {key="x", opacity=0/0},
        }) do assert(not pcall(ui.scroll_text, "x", opts)) end
        body = ui.scroll_text("正文", {key="body"})
    "#,
    )
    .exec()?;
    for bad in [
        "{minimal=full}",
        "{compact={leading=full}}",
        "{expanded={size='s',bottom=full}}",
        "{expanded={center=ui.hstack{full}}}",
        "{expanded={center=full,bottom=full}}",
        "{expanded={center=ui.pager{full}}}",
        "{expanded={bottom=ui.pager{ui.text(''),ui.text('next')}}}",
        "{minimal=body}",
        "{compact={trailing=body}}",
        "{expanded={center=body}}",
        "{expanded={size='s',bottom=body}}",
        "{expanded={bottom=ui.hstack{body}}}",
        "{expanded={bottom=ui.pager{body}}}",
        "{expanded={leading=full,bottom=body}}",
        "{expanded={trailing=ui.text('x',{key='body'}),bottom=body}}",
    ] {
        assert!(views(lua.load(bad).eval()?).is_err(), "{bad}");
    }
    let (v, _) = views(lua.load(
        "{compact={leading=ui.text('top')},expanded={bottom=full,trailing=ui.page_indicator(1,1)}}"
    ).eval()?)?;
    assert!(super::validate_alert(&v).is_err());
    let layout = layout::expanded(&v, ExpandedSize::M, 500., &Monospace);
    assert_eq!(layout.primitives.len(), 9);
    assert_eq!(layout.primitives[7].page, Some(7));
    assert!(matches!(
        v.expanded.bottom.unwrap().kind,
        ViewKind::Pager { grid: None, initial_page: 0, open_from, notify: false, .. } if open_from.is_empty()
    ));
    let (v, _) = views(
        lua.load("{expanded={trailing=ui.page_indicator(2,3)}}")
            .eval()?,
    )?;
    assert_eq!(v.expanded.trailing, Some(View::page_indicator(1, 3)));
    Ok(())
}

#[test]
fn pager_grid_requires_dense_items_and_explicit_dip_metrics() -> Result<()> {
    let lua = vm()?;
    let (v, actions) = views(
        lua.load(
            r#"
            local item = ui.text("x")
            for _, bad in ipairs {
                false, "grid", 1, {}, {min_w=1}, {min_h=1},
                {min_w=1,min_h=1,gap=2}, {min_w=1,min_h=1,2},
                setmetatable({}, {__index={min_w=1,min_h=1}}),
            } do assert(not pcall(ui.pager, {grid=bad, item})) end
            for _, bad in ipairs {false, "1", {}, -1, -1e-60, 1e60, math.huge, -math.huge, 0/0} do
                for _, field in ipairs {"min_w", "min_h", "spacing"} do
                    local g = {min_w=1, min_h=1}
                    g[field] = bad
                    assert(not pcall(ui.pager, {grid=g, item}), field)
                end
            end
            for _, bad in ipairs {0, 1e-60} do
                assert(not pcall(ui.pager, {grid={min_w=bad,min_h=1}, item}))
                assert(not pcall(ui.pager, {grid={min_w=1,min_h=bad}, item}))
            end
            local grid = {min_w=1000.5, min_h=1000}
            for _, bad in ipairs {
                {}, {true}, {item, [0]=item}, {item, [-1]=item}, {item, [1.5]=item},
                {[2]=item}, {item,nil,item,item}, {item, [1000]=item}, {item, [false]=item},
                {item, key=1}, {item, key=" "}, {item, key="a\0b"}, {item, frame={w="fill"}},
                {item, spacing=8}, {item, shrink=false}, {item, initial_page=1},
                {item, open_from={}}, {item, on_change=function() end},
            } do
                bad.grid = grid
                assert(not pcall(ui.pager, bad))
            end
            local args = {grid=grid, key="queue", padding={x=4,y=2}, opacity=.75}
            for i = 32, 1, -1 do
                args[i] = ui.button(item, function() return i end, {frame={w="fill",h=1000}})
            end
            setmetatable(args, {__index={frame={w=0},open_from={a="b"}}})
            local pager = ui.pager(args)
            args[33] = item
            assert(not pcall(ui.pager, args))
            grid.min_w, args[1], args.padding.x = 1, item, 0
            return {expanded={size="xl",header_height=0,bottom=pager}}
            "#,
        )
        .eval()?,
    )?;
    let pager = v.expanded.bottom.as_ref().unwrap();
    assert_eq!(pager.common.key, Some("queue".into()));
    assert_eq!(pager.common.padding, Insets::xy(4., 2.));
    assert_eq!(pager.common.opacity, 0.75);
    assert_eq!(pager.common.frame, Frame::default());
    assert!(matches!(
        &pager.kind,
        ViewKind::Pager {
            grid: Some(Grid { min_w: 1000.5, min_h: 1000., spacing: 0. }),
            pages, initial_page: 0, open_from, notify: false, ..
        } if pages.len() == MAX_GRID_ITEMS && open_from.is_empty()
    ));
    // 每页只放得下一项时，末页仍按第 32 个原始下标解析无 Key 按钮。
    let layout = layout::expanded(&v, ExpandedSize::Xl, 1280., &Monospace);
    assert_eq!(layout.buttons().count(), MAX_GRID_ITEMS);
    for (i, b) in layout.buttons().enumerate() {
        // 默认 XL 留白 24×20，网格再内缩 4×2；项目的 frame 不得撑大正文。
        assert_eq!(b.rect, Rect::new(28., 22., 424., 216.));
        assert_eq!(b.page, Some(i as u8));
        assert_eq!(b.path.children.as_ref(), [i]);
        let click = actions.get(&b.id, &b.path, Action::Button, false).unwrap();
        assert_eq!(click.call::<usize>(())?, i + 1);
    }
    Ok(())
}

#[test]
fn pager_grid_requires_the_bottom_slot_and_nonempty_items() -> Result<()> {
    let lua = vm()?;
    lua.load(
        r#"
        grid = {min_w=100, min_h=56, spacing=8}
        item = ui.text("one")
        auto = ui.pager {grid=grid, item}
        manual = ui.pager {[3]=item, frame={w="fill"}}
        "#,
    )
    .exec()?;
    for bad in [
        "{minimal=auto}",
        "{compact={leading=auto}}",
        "{expanded={center=auto}}",
        "{expanded={size='s',bottom=auto}}",
        "{expanded={bottom=ui.vstack{auto}}}",
        "{expanded={leading=manual,bottom=auto}}",
        "{expanded={bottom=ui.pager{auto}}}",
        "{expanded={bottom=ui.pager{grid=grid,manual}}}",
        "{expanded={bottom=ui.pager{grid=grid,auto}}}",
        "{expanded={bottom=ui.pager{grid=grid,item,ui.spacer()}}}",
        "{expanded={bottom=ui.pager{grid=grid,ui.text('')}}}",
        "{expanded={bottom=ui.pager{grid=grid,ui.list{key='a',{key='b',title='x'}}}}}",
        "{expanded={bottom=ui.pager{grid=grid,ui.scroll_text('x',{key='x'})}}}",
        "{expanded={bottom=ui.pager{grid=grid,ui.text_editor('x',{key='x',readonly=true})}}}",
    ] {
        assert!(views(lua.load(bad).eval()?).is_err(), "{bad}");
    }
    assert!(super::transient_views(lua.load("{expanded={root=auto}}").eval()?, false).is_err());
    let table: Table = lua
        .load("{compact={leading=item},expanded={bottom=auto}}")
        .eval()?;
    let (v, _) = views(table.clone())?;
    assert!(matches!(
        v.expanded.bottom.as_ref().unwrap().kind,
        ViewKind::Pager {
            grid: Some(Grid { spacing: 8., .. }),
            ..
        }
    ));
    assert!(super::validate_alert(&v).is_err());
    super::transient_views(table, true)?;
    views(lua.load("{expanded={center=manual}}").eval()?)?;
    Ok(())
}

#[test]
fn pager_open_from_snapshots_only_string_keys_and_values() -> Result<()> {
    let lua = vm()?;
    let (v, _) = views(
        lua.load(
            r#"
            local page = ui.text("42", {key="detail"})
            assert(not pcall(ui.pager, {open_from=false, page}))
            for _, bad in ipairs({false, 1, {}, "", "  ", "a\0b", "\0list\0row", "\255"}) do
                assert(not pcall(ui.pager, {open_from={[bad]="detail"}, page}))
                assert(not pcall(ui.pager, {open_from={dial=bad}, page}))
                assert(not pcall(ui.scroll_text, "x", {key=bad}))
            end
            local routes = {dial="detail", ["dial:pct"]="detail", other="missing"}
            local pager = ui.pager{open_from=routes, page}
            routes.dial = nil
            return {expanded={bottom=pager}}
            "#,
        )
        .eval()?,
    )?;
    let ViewKind::Pager { open_from, .. } = v.expanded.bottom.unwrap().kind else {
        unreachable!()
    };
    assert_eq!(open_from[&Key::from("dial")], Key::from("detail"));
    assert_eq!(open_from[&Key::from("dial:pct")], Key::from("detail"));
    assert_eq!(open_from[&Key::from("other")], Key::from("missing"));
    Ok(())
}

#[test]
fn stepper_keeps_its_readout_but_never_hands_a_click_to_another_action() -> Result<()> {
    let lua = vm()?;
    let page: Function = lua
        .load(
            r##"
        return function(mode)
            local step = ui.stepper(.1 + .2, function(n) return n end,
                {key="gain", min=-.3, max=.35, step=.1, color="#FFA200"})
            local row = step
            if mode == "button" then
                row = ui.hstack{key="gain", ui.button(ui.text("other"), function() end)}
            elseif mode == "duplicate" then row = ui.vstack{ui.text("first", {key="gain"}), step}
            elseif mode == "nested" then row = ui.button(step, function() end)
            elseif mode == "hidden" then row = ui.vstack{opacity=0, step}
            elseif mode == "moved" then row = ui.vstack{step} end
            return {compact={trailing=step}, minimal=step, expanded={bottom=row}}
        end
    "##,
        )
        .eval()?;
    let (v, actions) = views(page.call("visible")?)?;
    let expanded = layout::expanded(&v, ExpandedSize::M, 500., &Monospace);
    let readout = expanded
        .primitives
        .iter()
        .find(|p| matches!(p.paint, layout::Paint::Text(_)))
        .unwrap();
    assert!(matches!(&readout.paint, layout::Paint::Text(run)
        if run.text.content.as_ref() == "0.30" && run.text.color == Some(Color::rgb(0xFFA200))
            && !run.cells.is_empty()));
    for collapsed in [
        layout::compact(&v, 500., CompactKind::Single, None, &Monospace),
        layout::minimal(&v, None, &Monospace),
    ] {
        assert_eq!(collapsed.primitives.len(), 1);
        assert_eq!(collapsed.primitives[0].id, readout.id);
        assert!(collapsed.buttons().next().is_none());
    }
    let mut buttons = expanded.buttons();
    let minus = buttons.next().unwrap();
    let plus = buttons.next().unwrap();
    let (_, moved) = views(page.call("moved")?)?;
    for (p, expected) in [(minus, 0.2), (plus, 0.35)] {
        assert_eq!(
            moved
                .get(&p.id, &p.path, Action::Button, false)
                .unwrap()
                .call::<f64>(())?,
            expected
        );
        assert!(actions.get(&p.id, &p.path, Action::Slider, false).is_none());
        let mut stale = p.path.clone();
        stale.generation += 1;
        assert!(actions.get(&p.id, &stale, Action::Button, false).is_none());
    }
    for mode in ["hidden", "nested", "button", "duplicate"] {
        let (v, replaced) = views(page.call(mode)?)?;
        assert!(
            replaced
                .get(&minus.id, &minus.path, Action::Button, false)
                .is_none()
        );
        let other = layout::expanded(&v, ExpandedSize::M, 500., &Monospace);
        for p in other.buttons() {
            assert!(actions.get(&p.id, &p.path, Action::Button, false).is_none());
        }
    }
    Ok(())
}

#[test]
fn stepper_buttons_reach_every_tick_and_the_real_endpoint_in_both_directions() -> Result<()> {
    let lua = vm()?;
    let page: Function = lua
        .load(
            r#"
        return function(value, min, max, step)
            local row = ui.stepper(value, function(n) return n end,
                {key="gain", min=min, max=max, step=step})
            return {expanded={bottom=row}}
        end
    "#,
        )
        .eval()?;
    let large = 2_f64.powi(52);
    let grid = |min: f64| std::array::from_fn::<_, 9, _>(|i| min + i as f64 / 64.);
    for (step, ticks, label) in [
        (5e13, &[-1e14, -5e13, 0., 0.1][..], "0.1"),
        (5e13, &[-1e14, -5e13, -0.1], "-0.1"),
        (5e13, &[-1e14, -5e13, 0., 0.001], "0.001"),
        (1. / 64., &grid(1e14), "100000000000000.125000"),
        (1. / 64., &grid(-1e14 - 0.125), "-100000000000000.000000"),
        (0.125, &[1e14, 1e14 + 0.125], "100000000000000.125"),
        (
            0.02,
            &[
                1e14,
                1e14 + 0.02,
                1e14 + 0.04,
                1e14 + 0.06,
                1e14 + 0.08,
                1e14 + 0.1,
                1e14 + 0.12,
                1e14 + 0.14,
            ],
            "100000000000000.14",
        ),
        (0.2, &[0.1, 0.3], "0.3"),
        (0.1, &[0.2, 0.3], "0.3"),
        (0.3 - 0.1, &[0.1, 0.3], "0.3"),
        (0.1, &[0.1, 0.2, 0.3], "0.3"),
        (1., &[large, large + 1.], "4503599627370497"),
    ] {
        let max = *ticks.last().unwrap();
        for (i, &value) in ticks.iter().enumerate() {
            let (v, actions) = views(page.call((value, ticks[0], max, step))?)?;
            let row = layout::expanded(&v, ExpandedSize::M, 500., &Monospace);
            let mut buttons = row.buttons();
            for (side, target) in [(0, i.checked_sub(1)), (2, Some(i + 1))] {
                let Some(&expected) = target.and_then(|j| ticks.get(j)) else {
                    continue;
                };
                let p = buttons.next().unwrap();
                assert_eq!(p.path.children.as_ref(), [side]);
                assert!(p.opacity > 0. && p.rect.width > 0. && p.rect.height > 0.);
                let change = actions.get(&p.id, &p.path, Action::Button, false).unwrap();
                assert_eq!(
                    change.call::<f64>(())?,
                    expected,
                    "value={value}, max={max}"
                );
            }
            assert!(buttons.next().is_none());
            let text = row
                .primitives
                .iter()
                .find_map(|p| match &p.paint {
                    layout::Paint::Text(run) => Some(run.text.content.as_ref()),
                    _ => None,
                })
                .unwrap();
            assert_eq!(text.parse::<f64>().unwrap().to_bits(), value.to_bits());
            if value == max {
                assert_eq!(text, label);
            }
        }
    }
    // Lua 算术得到的上限向下差一个浮点间隔，对齐后只剩减号且能回到下限。
    let (v, actions) = views(page.call((0.3 - 0.1, 0.1, 0.2, 0.1))?)?;
    let row = layout::expanded(&v, ExpandedSize::M, 500., &Monospace);
    let mut buttons = row.buttons();
    let minus = buttons.next().unwrap();
    assert_eq!(minus.path.children.as_ref(), [0]);
    assert_eq!(
        actions
            .get(&minus.id, &minus.path, Action::Button, false)
            .unwrap()
            .call::<f64>(())?,
        0.1
    );
    assert!(buttons.next().is_none());
    Ok(())
}

#[test]
fn stepper_drops_both_actions_when_its_gaps_consume_the_available_width() -> Result<()> {
    let lua = vm()?;
    let page: Function = lua.load(r#"
        return function(mode)
            local row = ui.stepper(1, function(n) return n end,
                {key="gain", min=0, max=2, step=1, frame={w=mode == "narrow" and 20 or 200}})
            if mode == "padding" then row = ui.vstack{frame={w=28}, padding={x=4}, row} end
            if mode == "hgap" then row = ui.hstack{frame={w=28}, spacing=8, ui.spacer(), row} end
            if mode == "vgap" then row = ui.vstack{frame={h=8}, spacing=8, ui.spacer(), row} end
            if mode == "zero" then row = ui.zstack{frame={h=0}, row} end
            if mode == "empty" then row = ui.hstack{frame={w=21}, spacing=8, ui.vstack{ui.spacer()}, row} end
            if mode == "overlay" then row = ui.zstack{frame={w=21}, spacing=8, ui.symbol("Bell"), row} end
            if mode == "room" then row = ui.hstack{frame={w=29}, spacing=8, ui.spacer(), row} end
            return {expanded={size=mode == "small" and "s" or "m", bottom=row}}
        end
    "#).eval()?;
    let (v, _) = views(page.call("wide")?)?;
    let wide = layout::expanded(&v, ExpandedSize::M, 500., &Monospace);
    assert_eq!(wide.buttons().count(), 2);
    for mode in [
        "narrow", "padding", "hgap", "vgap", "zero", "small", "empty", "overlay", "room", "wide",
    ] {
        let (v, actions) = views(page.call(mode)?)?;
        let row = layout::expanded(&v, v.expanded.size, 500., &Monospace);
        let enabled = matches!(mode, "empty" | "overlay" | "room" | "wide");
        assert_eq!(row.buttons().count(), if enabled { 2 } else { 0 }, "{mode}");
        if matches!(mode, "narrow" | "padding" | "hgap") {
            assert!(
                row.primitives
                    .iter()
                    .any(|p| matches!(p.paint, layout::Paint::Text(_))),
                "{mode}"
            );
        }
        for p in wide.buttons() {
            assert_eq!(
                actions.get(&p.id, &p.path, Action::Button, false).is_some(),
                enabled,
                "{mode}"
            );
        }
    }
    Ok(())
}

#[test]
fn segmented_requires_dense_string_options_and_keeps_actions_scoped_to_the_group() -> Result<()> {
    let lua = vm()?;
    let page: Function = lua
        .load(
            r##"
        local a = {key="a", label="全部"}
        local b = {key="b", label="待办"}
        local function change() end
        for _, opts in ipairs {
            {a,b}, {key="",a,b}, {key=1,a,b}, {key="g",color="#oops",a,b},
            {key="g",a}, {key="g",a,b,a,b,a},
            {key="g",a,b,[9]=a}, {key="g",a,a}, {key="g",a,{key=1,label="空"}},
            {key="g",a,{key="b",label=" "}}, {key="g",a,{key="b",label="空",disabled=0}},
        } do
            assert(not pcall(ui.segmented, "a", change, opts))
        end
        assert(not pcall(ui.segmented, 1, change, {key="g",{key="1",label="一"},b}))
        assert(not pcall(ui.segmented, "missing", change, {key="g",a,b}))
        assert(not pcall(ui.segmented, "a", nil, {key="g",a,b}))
        return function(mode)
            local row = ui.segmented("a", change, {key="g",color="#FF9F0A80",a,b})
            local other = ui.segmented("a", change, {key="other",a,b})
            local body = ui.vstack {row, other}
            if mode == "nested" then body = ui.button(row, change) end
            if mode == "hidden" then body = ui.hstack {opacity=0,row} end
            if mode == "duplicate" then body = ui.hstack {row,row} end
            return {compact={leading=row},minimal=row,expanded={size="l",bottom=body}}
        end
    "##,
        )
        .eval()?;
    let (view, actions) = views(page.call("visible")?)?;
    let layout = layout::expanded(&view, ExpandedSize::L, 500., &Monospace);
    assert!(
        matches!(&layout.primitives[0].paint, layout::Paint::Segmented(p, 2) if p.color == Some(Color::rgba(0xff9f0a80)))
    );
    let mut choices = layout.buttons();
    let selected = choices.next().unwrap();
    assert!(
        actions
            .get(&selected.id, &selected.path, Action::Choice, false)
            .is_none()
    );
    let b = choices.next().unwrap();
    let other = choices.nth(1).unwrap();
    assert_ne!(b.id, other.id);
    assert!(actions.get(&b.id, &b.path, Action::Choice, false).is_some());
    assert!(
        actions
            .get(&other.id, &other.path, Action::Choice, false)
            .is_some()
    );
    assert!(actions.get(&b.id, &b.path, Action::Slider, false).is_none());
    assert!(actions.get(&b.id, &b.path, Action::Button, false).is_none());
    let compact = layout::compact(&view, 500., CompactKind::Single, None, &Monospace);
    assert!(
        matches!(&compact.primitives[0].paint, layout::Paint::Text(t) if t.text.content.as_ref() == "全部")
    );
    for mode in ["nested", "hidden"] {
        let (view, actions) = views(page.call(mode)?)?;
        assert!(actions.get(&b.id, &b.path, Action::Choice, false).is_none());
        let layout = layout::expanded(&view, ExpandedSize::L, 500., &Monospace);
        assert!(!layout.buttons().any(|p| p.id == b.id));
        if mode == "nested" {
            assert_eq!(layout.buttons().count(), 1);
            let label = &layout.primitives[1];
            assert_eq!(label.rect.center(), layout.primitives[0].rect.center());
            assert_eq!(label.rect.width, compact.primitives[0].rect.width);
        }
    }
    assert!(views(page.call("duplicate")?).is_err());
    Ok(())
}

#[test]
fn segmented_rechecks_the_latest_slot_and_room_before_accepting_a_late_click() -> Result<()> {
    let lua = vm()?;
    let page: Function = lua
        .load(
            r#"
        return function(mode)
            local opts = {key="g", {key="a",label="A"}, {key="b",label="B"}}
            if mode == "width" then opts.frame = {w=0} end
            if mode == "height" then opts.frame = {h=6} end
            if mode == "padding" then opts.padding = {x=2} end
            local row = ui.segmented("a", function() end, opts)
            if mode == "parent_w" then row = ui.hstack{frame={w=0}, ui.zstack{row}} end
            if mode == "parent_h" then row = ui.vstack{frame={h=6}, row} end
            if mode == "padding" then row = ui.hstack{frame={w=12}, padding={x=1}, row} end
            if mode == "hgap" then row = ui.hstack{frame={w=14}, spacing=8, ui.spacer(), row} end
            if mode == "vgap" then row = ui.vstack{frame={h=14}, spacing=4, ui.spacer(), row, ui.spacer()} end
            if mode == "empty" then row = ui.hstack{frame={w=7}, spacing=8, ui.button(ui.vstack{ui.spacer()}, function() end), row} end
            if mode == "overlay" then row = ui.zstack{frame={h=7}, spacing=8, ui.text("x"), row} end
            if mode == "moved" then return {expanded={size="s", trailing=row}} end
            return {expanded={size=mode == "small" and "s" or "m", bottom=row}}
        end
    "#,
        )
        .eval()?;
    let (before, _) = views(page.call("visible")?)?;
    let layout = layout::expanded(&before, ExpandedSize::M, 500., &Monospace);
    let b = layout.buttons().nth(1).unwrap();
    for mode in [
        "width", "height", "parent_w", "parent_h", "padding", "hgap", "vgap", "small", "empty",
        "overlay", "moved",
    ] {
        let (current, actions) = views(page.call(mode)?)?;
        let visible = matches!(mode, "empty" | "overlay" | "moved");
        let layout = layout::expanded(&current, current.expanded.size, 500., &Monospace);
        assert_eq!(layout.buttons().any(|p| p.id == b.id), visible, "{mode}");
        assert_eq!(
            actions.get(&b.id, &b.path, Action::Choice, false).is_some(),
            visible,
            "{mode}"
        );
    }
    Ok(())
}

#[test]
fn malformed_views_and_canvas_errors_leave_the_next_evaluation_usable() -> Result<()> {
    let lua = vm()?;
    lua.load(
        r##"
        assert(not pcall(ui.text, "bad", {color="#+abcde"}))
        assert(not pcall(ui.symbol, "Timer", {size=1/0}))
        assert(not pcall(ui.symbol, "Timer", {size=-1, badge="#101010"}))
        assert(not pcall(ui.symbol, "Timer", {size=0}))
        assert(not pcall(ui.symbol, "Timre"))
        assert(not pcall(ui.text, "bad", {lines=1.5}))
        assert(not pcall(ui.text, "bad", {style="Label"}))
        assert(not pcall(ui.text, "bad", {layout_priority=0/0}))
        assert(not pcall(ui.text, "bad", {shrink=0}))
        for _, frame in ipairs {
            {min_w=-1}, {max_h=-1}, {min_w=3,max_w=2}, {min_h=4,max_h=0},
            {min_h="2"}, {max_w=math.huge}, {max_h=0/0}
        } do
            assert(not pcall(ui.text, "bad", {frame=frame}))
        end
        assert(not pcall(ui.slider, 0/0, function() end))
        assert(not pcall(ui.slider, 0.5, nil))
        assert(not pcall(ui.toggle, 0, function() end))
        assert(not pcall(ui.toggle, "false", function() end))
        assert(not pcall(ui.toggle, nil, function() end))
        assert(not pcall(ui.toggle, false, nil))
        assert(not pcall(ui.toggle, true, function() end, {color="red"}))
        local function check(n, key, min, max, step)
            assert(not pcall(ui.stepper, n, function() end, {key=key,min=min,max=max,step=step}))
        end
        for _, n in ipairs({0/0, 1/0, -1/0, "1", false}) do
            check(n, "x", 0, 2, 1)
            check(1, "x", n, 2, 1)
            check(1, "x", 0, n, 1)
            check(1, "x", 0, 2, n)
        end
        for _, key in ipairs({"", " ", 1}) do check(1, key, 0, 2, 1) end
        check(1, nil, 0, 2, 1)
        check(1, "x", 1, 1, 1)
        check(1, "x", 2, 1, 1)
        check(3, "x", 0, 2, 1)
        check(.5, "x", 0, 2, 1)
        check(1, "x", 0, 2, 0)
        check(1, "x", 0, 2, -1)
        check(0, "x", 0, 2, 3)
        check(1, "x", 0, 2, 1e-30)
        check(1e14, "x", 1e14, 1e14+1, .01)
        check(1e14, "x", 1e14, 1e14+.05, .02)
        check(1e14, "x", 1e14, 1e14+1/8, .13)
        check(-1e14, "x", -1e14-1/8, -1e14, .13)
        check(1e14, "x", 1e14, 1e14+1/64, .02)
        check(2^52, "x", 2^52, 2^52+1, 1.25)
        assert(not pcall(ui.stepper, 1, nil, {key="x",min=0,max=2,step=1}))
        assert(ui.stepper(1e9+.1, function() end, {key="x",min=1e9,max=1e9+.2,step=.1}))
        for _, dial in ipairs({ui.ring, ui.gauge}) do
            assert(not pcall(dial, 0/0))
            for _, opts in ipairs({{width=0}, {width=-1}, {width=1/0}, {start_angle=0/0},
                 {direction="left"}, {segments=0}, {segments=1.5}, {segments=60.0000001},
                 {segments="2"}, {segments=61}, {center="!"}, {cap="square"},
                 {cap="round", segments=2}}) do
                assert(not pcall(dial, .5, opts))
            end
        end
        assert(not pcall(ui.hstack, {42}))
        assert(not pcall(ui.canvas, 1, 1, function(g) g:fill({{x=1}}) end))
        assert(not pcall(ui.canvas, 1, 1, function() error("draw failed") end))
    "##,
    )
    .exec()?;
    for bad in ["{minimal={}}", "{expanded={size='xxl'}}"] {
        assert!(views(lua.load(bad).eval::<Table>()?).is_err());
    }
    assert_eq!(
        views(lua.load("{minimal=ui.text('ready')}").eval()?)?
            .0
            .minimal,
        Some(View::text("ready", TextStyle::Label))
    );
    Ok(())
}

#[test]
fn capsule_background_shares_layer_rules_and_does_not_change_layout() -> Result<()> {
    let lua = vm()?;
    lua.load(
        r#"
        function draw(g) g:rect(0, 0, 8, 8) end
        plain = ui.canvas(8, 8, draw)
        shade = ui.canvas(8, 8, draw, {opacity=.5})
        hover = ui.canvas(8, 8, draw, {on_hover=function() end})
        "#,
    )
    .exec()?;
    let (v, _) = views(
        lua.load(
            r#"
        return {compact={leading=ui.text("compact")}, background=ui.zstack{plain, shade},
                minimal=ui.symbol("Cloud"),
                expanded={center=ui.text("expanded"), background=plain}}
        "#,
        )
        .eval()?,
    )?;
    assert!(matches!(
        v.background.as_ref().map(|v| &v.kind),
        Some(ViewKind::ZStack(s)) if s.children.len() == 2
    ));
    assert!(matches!(
        v.expanded.background.as_ref().map(|v| &v.kind),
        Some(ViewKind::Canvas(_))
    ));
    let bare = ActivityViews {
        background: None,
        ..v.clone()
    };
    let compact = layout::compact(&v, 500., CompactKind::Single, None, &Monospace);
    let without = layout::compact(&bare, 500., CompactKind::Single, None, &Monospace);
    assert_eq!(compact.size, without.size);
    assert_eq!(compact.primitives.len(), without.primitives.len() + 2);
    assert!(
        compact.primitives[..2]
            .iter()
            .all(|p| p.path.slot == Slot::CapsuleBackground)
    );
    assert!(
        compact.primitives[2..]
            .iter()
            .all(|p| p.path.slot != Slot::CapsuleBackground)
    );
    let minimal = layout::minimal(&v, None, &Monospace);
    let without = layout::minimal(&bare, None, &Monospace);
    assert_eq!(minimal.size, without.size);
    assert_eq!(minimal.primitives.len(), without.primitives.len() + 2);
    assert!(
        minimal.primitives[..2]
            .iter()
            .all(|p| p.path.slot == Slot::CapsuleBackground)
    );

    // 同一份画布可同时用于胶囊主体背景和展开体全幅背景，两层 Key 空间独立。
    let (both, _) = views(
        lua.load(
            r#"return {compact={leading=ui.text("x")}, background=plain,
                       expanded={center=ui.text("y"), background=plain}}"#,
        )
        .eval()?,
    )?;
    assert!(both.background.is_some() && both.expanded.background.is_some());

    // 展开时迁移走正文 Key，锚点仅剩背景也不算有内容。
    let (keyed, _) = views(
        lua.load(
            r#"return {compact={leading=ui.text("x", {key="v"})}, background=plain,
                       expanded={center=ui.text("x", {key="v"})}}"#,
        )
        .eval()?,
    )?;
    let expanded = layout::expanded(&keyed, ExpandedSize::M, 500., &Monospace);
    let anchor = layout::compact(
        &keyed,
        500.,
        CompactKind::Single,
        Some(&expanded),
        &Monospace,
    );
    assert!(!anchor.has_elements());
    assert!(
        anchor
            .primitives
            .iter()
            .any(|p| p.path.slot == Slot::CapsuleBackground)
    );

    for bad in [
        "ui.text('x')",
        "ui.canvas(8, 8, function() end)",
        "hover",
        "ui.zstack{plain, ui.text('x')}",
        "ui.zstack{ui.zstack{plain}}",
        "ui.zstack{plain, spacing=1}",
    ] {
        let chunk = format!(
            "return {{compact={{leading=ui.text('x')}}, background={bad}, expanded={{center=ui.text('y')}}}}"
        );
        assert!(views(lua.load(chunk).eval()?).is_err(), "{bad}");
    }
    Ok(())
}

#[test]
fn xl_is_an_activity_size_not_an_alert_level_override() -> Result<()> {
    let lua = vm()?;
    let (v, _) = views(
        lua.load("{compact={leading=ui.text('A')}, expanded={size='xl', bottom=ui.text('B')}}")
            .eval()?,
    )?;
    let layout = layout::expanded(&v, v.expanded.size, 1280., &Monospace);
    assert_eq!(layout.size, Size::new(480., 260.));
    assert!(super::validate_alert(&v).is_err());
    Ok(())
}

#[test]
fn canvas_hover_validates_callbacks_rejects_backgrounds_and_expires_when_inert() -> Result<()> {
    let lua = vm()?;
    lua.load(
        r#"
        local function draw(g) g:rect(0, 0, 8, 8) end
        for _, bad in ipairs {false, true, 1, "fn", {}} do
            assert(not pcall(ui.canvas, 8, 8, draw, {on_hover=bad}))
        end
        hover_bg = ui.canvas(8, 8, draw, {on_hover=function() end})
        plain_bg = ui.canvas(8, 8, draw)
        "#,
    )
    .exec()?;
    for bad in [
        "{expanded={background=hover_bg, center=ui.text('x')}}",
        "{expanded={background=ui.zstack{plain_bg, hover_bg}, center=ui.text('x')}}",
    ] {
        assert!(views(lua.load(bad).eval()?).is_err(), "{bad}");
    }

    let page: Function = lua
        .load(
            r#"
        return function(mode)
            local function chart(tag, w, h, opts)
                opts = opts or {}
                if mode ~= "plain" then
                    opts.on_hover = function(x, y)
                        return string.format("%s:%s,%s", tag, tostring(x), tostring(y))
                    end
                end
                return ui.canvas(w, h, function(g) g:rect(0, 0, 4, 4) end, opts)
            end
            local w, h = 40, 20
            local opts = {key="chart"}
            if mode == "zero_w" then w = 0 end
            if mode == "zero_h" then h = 0 end
            if mode == "frame_zero" then opts.frame = {w=0} end
            local c = chart("exp", w, h, opts)
            if mode == "disabled" then c = ui.button(c, nil, {disabled=true}) end
            if mode == "loading" then c = ui.button(c, nil, {loading=true}) end
            if mode == "button" then c = ui.button(c, function() return "clicked" end) end
            if mode == "hidden" then c = ui.vstack{opacity=0, c} end
            if mode == "reordered" then c = ui.hstack{ui.text("lead"), c} end
            return {
                compact={
                    leading=chart("compact", 20, 12, {key="chart"}),
                    vertical=chart("side", 20, 12, {key="chart"}),
                },
                expanded={size=mode == "small" and "s" or "m", bottom=c},
            }
        end
        "#,
        )
        .eval()?;
    let (before, actions) = views(page.call("visible")?)?;
    let compact = layout::compact(&before, 500., CompactKind::Single, None, &Monospace);
    let expanded = layout::expanded(&before, ExpandedSize::M, 500., &Monospace);
    let c_item = &compact.primitives[0];
    let e_item = &expanded.primitives[0];
    assert_eq!(
        actions
            .get(&c_item.id, &c_item.path, Action::CanvasHover, false)
            .unwrap()
            .call::<String>((0.25, 0.75))?,
        "compact:0.25,0.75"
    );
    let mut side = c_item.path.clone();
    side.slot = Slot::CompactVertical;
    assert_eq!(
        actions
            .get(&c_item.id, &side, Action::CanvasHover, false)
            .unwrap()
            .call::<String>((Option::<f32>::None, Option::<f32>::None))?,
        "side:nil,nil"
    );
    assert_eq!(
        actions
            .get(&e_item.id, &e_item.path, Action::CanvasHover, false)
            .unwrap()
            .call::<String>((0.5, 0.5))?,
        "exp:0.5,0.5"
    );

    for mode in [
        "plain",
        "zero_w",
        "zero_h",
        "frame_zero",
        "disabled",
        "loading",
        "hidden",
        "small",
        "button",
        "reordered",
    ] {
        let (_, current) = views(page.call(mode)?)?;
        let active = matches!(mode, "button" | "reordered");
        assert_eq!(
            current
                .get(&e_item.id, &e_item.path, Action::CanvasHover, false)
                .is_some(),
            active,
            "{mode}"
        );
        if mode == "small" {
            assert!(
                current
                    .get(&e_item.id, &e_item.path, Action::CanvasHover, true)
                    .is_some()
            );
        }
    }
    Ok(())
}

#[test]
fn vertical_capsule_background_prefers_its_own_variant_and_falls_back() -> Result<()> {
    let lua = vm()?;
    lua.load(
        r#"
        local function draw(g) g:rect(0, 0, 8, 8) end
        plain = ui.canvas(8, 8, draw)
        shade = ui.canvas(8, 8, draw, {opacity=.5})
        text = ui.text("x")
        "#,
    )
    .exec()?;
    let (v, _) = views(
        lua.load(
            r#"return {compact={leading=ui.text("c")}, background=ui.zstack{plain, shade},
                       background_vertical=plain, minimal=ui.symbol("Cloud"),
                       expanded={center=ui.text("e")}}"#,
        )
        .eval()?,
    )?;
    assert!(matches!(
        v.background_vertical.as_ref().map(|v| &v.kind),
        Some(ViewKind::Canvas(_))
    ));
    let layers = |layout: &layout::Layout| {
        layout
            .primitives
            .iter()
            .filter(|p| p.path.slot == Slot::CapsuleBackground)
            .count()
    };
    let horizontal = layout::compact(&v, 500., CompactKind::Single, None, &Monospace);
    let minimal = layout::minimal(&v, None, &Monospace);
    assert_eq!(layers(&horizontal), 2);
    assert_eq!(layers(&minimal), 1);

    // 没提供 background_vertical 时，窄胶囊沿用 background。
    let fallback = ActivityViews {
        background_vertical: None,
        ..v.clone()
    };
    assert_eq!(layers(&layout::minimal(&fallback, None, &Monospace)), 2);

    // 非法值使用同一套校验。
    let bad = views(
        lua.load(
            r#"return {compact={leading=ui.text("c")}, background_vertical=text,
                       expanded={center=ui.text("e")}}"#,
        )
        .eval()?,
    );
    let error = bad.err().expect("invalid background_vertical");
    assert!(
        error.to_string().contains("background_vertical requires"),
        "{error}"
    );
    Ok(())
}
