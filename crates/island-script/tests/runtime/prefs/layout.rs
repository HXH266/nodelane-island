use super::*;

fn children(node: &PrefsNode) -> &[PrefsNode] {
    match node.content() {
        PrefsNode::Card { children, .. }
        | PrefsNode::Grid { children, .. }
        | PrefsNode::Stack { children, .. } => children,
        other => panic!("expected layout, got {other:?}"),
    }
}

#[test]
fn layouts_filter_before_binding_and_disabled_inputs_cannot_borrow_enabled_actions() {
    let f = Fixture::new();
    plugin(
        &f,
        r#"
        island.preferences { mount = function()
            local function record(value) mark(value or "unexpected") end
            return { actions = { record = record, hidden = record }, view = function()
                return tab("layout", { p.card { id="account", title="账号", gap="lg", children={
                    p.stack { visible=false, id="fields", children={
                        p.text {value="", on_change="hidden"}, p.action {on_click="absent"}
                    }},
                    p.grid { id="fields", gap="xs", children={
                        p.row { id="row", title="账号", on_reset="record", trailing=
                            p.text {id="name", disabled=true, value="a", on_change="record"} },
                        p.row { title="占位", trailing=p.text {visible=false} }
                    }},
                    p.divider { id="rule" },
                    p.columns { columns=3, children={p.stack {axis="horizontal", gap="sm", disabled=true, children={
                        p.secret { label="凭据", has_value=true, on_change="record", on_clear="record" },
                        p.range_pair { low=1, high=2, on_change=record, on_reset="record" }
                    }}}},
                    p.stack { children={p.text {id="name", value="", on_change="record"}} }
                }}})
            end }
        end }
        "#,
    );
    let mut host = f.start();
    let s = open(&host);
    let snapshot = page(&s);
    let card = &snapshot.tabs[0].children[0];
    assert_eq!(card.id(), Some("account"));
    assert!(matches!(
        card.content(),
        PrefsNode::Card {
            gap: PrefsGap::Lg,
            ..
        }
    ));
    let [grid, divider, columns, stack] = children(card) else {
        panic!()
    };
    assert_eq!(grid.id(), Some("fields"));
    assert_eq!(divider.id(), Some("rule"));
    assert_eq!(divider.content(), &PrefsNode::Divider);
    assert!(matches!(
        grid.content(),
        PrefsNode::Grid {
            columns: 2,
            gap: PrefsGap::Xs,
            ..
        }
    ));
    let [row, PrefsNode::Row { trailing: None, .. }] = children(grid) else {
        panic!()
    };
    assert_eq!(row.id(), Some("row"));
    let PrefsNode::Row {
        trailing: Some(text),
        on_reset: Some(reset),
        ..
    } = row.content()
    else {
        panic!()
    };
    assert!(text.disabled());
    assert_eq!(text.id(), Some("name"));
    let PrefsNode::Input {
        on_change: change, ..
    } = text.content()
    else {
        panic!()
    };
    assert!(matches!(
        columns,
        PrefsNode::Grid {
            columns: 3,
            gap: PrefsGap::Md,
            ..
        }
    ));
    let disabled = &children(columns)[0];
    assert!(disabled.disabled());
    assert!(matches!(
        disabled.content(),
        PrefsNode::Stack {
            axis: PrefsAxis::Horizontal,
            gap: PrefsGap::Sm,
            ..
        }
    ));
    let [
        PrefsNode::SecretInput {
            on_change: secret,
            on_clear,
            ..
        },
        PrefsNode::RangePair {
            on_change: range,
            on_reset: Some(range_reset),
            ..
        },
    ] = children(disabled)
    else {
        panic!()
    };
    assert!(matches!(secret, ActionId::SecretInline(_)));
    assert!(matches!(
        stack,
        PrefsNode::Stack {
            axis: PrefsAxis::Vertical,
            gap: PrefsGap::Md,
            ..
        }
    ));

    // 即使另一个输入注册了同名动作，禁用路径上的回调也不能触发。
    for action in [change, reset, secret, on_clear, range, range_reset] {
        assert!(s.action(action.clone(), Some(SettingValue::String("blocked".into()))));
    }
    assert!(s.action(
        named("record"),
        Some(SettingValue::String("enabled".into()))
    ));
    assert_eq!(marker(&host), "enabled");
    assert!(s.action(named("hidden"), Some(SettingValue::String("hidden".into()))));
    assert!(matches!(update(&s), PrefsUpdate::InputFailed(_)));
    host.unload(PLUGIN);
}

#[test]
fn invalid_layouts_recover_and_trailing_shares_the_depth_limit() {
    let f = Fixture::new();
    plugin(
        &f,
        r#"
        local session
        island.on("case", function(name) session:set {name=name} end)
        island.preferences { mount=function(ctx)
            session = ctx.session
            return { view=function(s)
                local name = s.name
                if name=="duplicate" then return tab(name, {p.entity_item{id="x",title="x"}, p.divider{id="x"}}) end
                if name=="blank" then return tab(name, {p.divider{id=" "}}) end
                if name=="id" then return tab(name, {p.divider{id=3}}) end
                if name=="entity" then return tab(name, {p.entity_item{id=3,title="x"}}) end
                if name=="gap" then return tab(name, {p.stack{gap=12,children={}}}) end
                if name=="axis" then return tab(name, {p.stack{axis="row",children={}}}) end
                if name=="columns" then return tab(name, {p.grid{columns=1.5,children={}}}) end
                if name=="zero" then return tab(name, {p.columns{columns=0,children={}}}) end
                if name=="missing" then return tab(name, {p.card{}}) end
                if name=="visible" then return tab(name, {p.divider{visible=0}}) end
                if name=="disabled" then return tab(name, {p.stack{disabled=1,children={}}}) end
                local invalid = {
                    content={text=42}, nul={text="a\0b"}, selectable={text="x",selectable=1},
                    quotes={text=("> "):rep(64).."x"}, lists={text=("- "):rep(32).."x"},
                    fences={text="$$\n```\n$$\n"..("> "):rep(64).."x"},
                    inline={text="$"..("*"):rep(40).."x"..("*"):rep(40).."$"},
                    font={text="x",font=("😀"):rep(16)}, blank_font={text="x",font=" "},
                    size={text="x",font_size=0/0}, small={text="x",font_size=7.9},
                    big={text="x",font_size=49}
                }
                if invalid[name] then return tab(name,{p.markdown(invalid[name])}) end
                if name=="recovered" then return tab(name,{
                    p.markdown{text="**说明**\n\n正文", font="Microsoft YaHei UI", font_size=15.5},
                    p.markdown{text=("a"):rep(65537)}, p.markdown{visible=false},
                    p.markdown{text=("- 项\n"):rep(40), font_size=8},
                    p.markdown{text="```\n"..("> "):rep(64).."\n```", font="Consolas"},
                    p.row{title="指令", selectable=false, trailing=p.text{value="  echo ok",font="monospace",selectable=true}}
                }) end
                if name=="cycle" then
                    local t = {}
                    local stack = p.stack{children=t}
                    t[1] = p.row{title="cycle",trailing=stack}
                    return tab(name,t)
                end
                local node = p.divider{}
                for i=1,15 do node=p.card{id="card",children={node}} end
                if name=="depth" then node=p.row{title=name,trailing=node} end
                return tab(name or "ready",{node})
            end }
        end }
        "#,
    );
    let mut host = f.start();
    let s = open(&host);
    assert_eq!(page(&s).tabs[0].title, "ready");
    for (case, reason) in [
        ("duplicate", "duplicate id"),
        ("blank", "empty id"),
        ("id", "string"),
        ("entity", "string"),
        ("gap", "gap"),
        ("axis", "axis"),
        ("columns", "columns"),
        ("zero", "columns"),
        ("missing", "children"),
        ("visible", "boolean"),
        ("disabled", "boolean"),
        ("content", "text"),
        ("nul", "NUL"),
        ("selectable", "boolean"),
        ("quotes", "depth"),
        ("lists", "depth"),
        ("fences", "depth"),
        ("inline", "depth"),
        ("font", "font"),
        ("blank_font", "font"),
        ("size", "font_size"),
        ("small", "font_size"),
        ("big", "font_size"),
        ("cycle", "cyclic"),
        ("depth", "depth"),
    ] {
        custom(&host, "case", Some(case));
        let result = update(&s);
        assert!(
            matches!(&result, PrefsUpdate::Failed(e) if e.contains(reason)),
            "{case}: {result:?}"
        );
    }
    custom(&host, "case", Some("recovered"));
    let recovered = page(&s);
    assert_eq!(recovered.tabs[0].title, "recovered");
    let [guide, long, list, code, row] = recovered.tabs[0].children.as_slice() else {
        panic!()
    };
    assert!(matches!(guide.content(), PrefsNode::Markdown(text) if &**text == "**说明**\n\n正文"));
    assert!(
        matches!(guide, PrefsNode::With{style,..} if style.font.as_deref() == Some("Microsoft YaHei UI") && style.font_size == Some(15.5))
    );
    assert!(matches!(long, PrefsNode::Markdown(text) if text.len() == 65537));
    assert!(
        matches!(list, PrefsNode::With{style,..} if style.font.is_none() && style.font_size == Some(8.))
    );
    assert!(
        matches!(code, PrefsNode::With{style,..} if style.font.as_deref() == Some("Consolas") && style.font_size.is_none())
    );
    assert!(matches!(row, PrefsNode::With{style,..} if style.selectable == Some(false)));
    let PrefsNode::Row {
        trailing: Some(tail),
        ..
    } = row.content()
    else {
        panic!()
    };
    assert!(
        matches!(&**tail, PrefsNode::With{style,..} if style.selectable == Some(true) && style.font.as_deref() == Some("monospace"))
    );
    assert!(matches!(tail.content(), PrefsNode::Text(text) if &**text == "  echo ok"));
    host.unload(PLUGIN);
}
