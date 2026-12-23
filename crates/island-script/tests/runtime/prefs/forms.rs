use super::*;
use crate::support::send_event;

fn start(f: &Fixture, router: PluginRouter) -> (PluginHost, PrefsSession) {
    let mut host = PluginHost::with_router(router).unwrap();
    let spec = discover(&f.dir).unwrap().plugins.pop().unwrap();
    let id = spec.id.clone();
    // SAFETY: 仅加载本测试生成的源码，插件目录由夹具独占。
    unsafe { host.load(spec, None) }.unwrap();
    let session = host.router().open_preferences(&id).unwrap().unwrap();
    (host, session)
}

fn send(session: &PrefsSession, action: &str, value: Option<SettingValue>) -> Arc<PrefsPage> {
    assert!(session.action(ActionId::Named(action.into()), value));
    page(session)
}

#[test]
fn dependent_fields_bind_only_while_visible() {
    let f = Fixture::new();
    f.plugin(
        "forms",
        r#"
        local f, p = require "island.forms", island.prefs
        local values = {mode = false}
        island.preferences { mount = f.page { tabs = {{ id="a",title="服务",children={
          f.bind { id="server", values=function() return values end,
            fields={ f.toggle("mode","自定义"), f.text("url","地址",{visible_when={mode=true},required=true,
              font="monospace",font_size=16,selectable=false}) },
            on_change=function(k,v) values[k]=v end },
          function() return p.markdown { text="**当前值**："..(values.url or "无") } end,
        }}}}}
    "#,
    );
    let (_host, s) = start(&f, PluginRouter::default());
    let snapshot = |p: Arc<PrefsPage>| format!("{:?}", p.tabs[0].children);
    assert!(!snapshot(page(&s)).contains("地址"));
    let mode = |v| {
        snapshot(send(
            &s,
            "bind:server:toggle:mode",
            Some(SettingValue::Bool(v)),
        ))
    };
    assert!(mode(true).contains("地址"));
    assert!(s.action(
        named("bind:server:text:url"),
        Some(SettingValue::String(" ".into()))
    ));
    assert!(matches!(update(&s), PrefsUpdate::InputFailed(e) if e.contains("请填写地址")));
    let edited = send(
        &s,
        "bind:server:text:url",
        Some(SettingValue::String("abc".into())),
    );
    let PrefsNode::Stack { children, .. } = edited.tabs[0].children[0].content() else {
        panic!()
    };
    assert!(children.iter().any(|node|
        matches!(node, PrefsNode::With { style, .. } if style.font.as_deref() == Some("monospace")
            && style.font_size == Some(16.) && style.selectable == Some(false))));
    assert!(matches!(edited.tabs[0].children.last(),
        Some(PrefsNode::Markdown(text)) if &**text == "**当前值**：abc"));
    assert!(!mode(false).contains("地址"));
    assert!(s.action(
        ActionId::Named("bind:server:text:url".into()),
        Some(SettingValue::String("错投".into()))
    ));
    // 隐藏后的命名输入必须失效；在同一个消息泵中等待失效回执。
    assert!(matches!(update(&s), PrefsUpdate::InputFailed(_)));
    assert!(!mode(true).contains("错投"));
}

#[test]
fn rejected_draft_render_restores_the_visible_values_and_the_previous_task() {
    let f = Fixture::new();
    plugin_with_header(
        &f,
        "==Settings==\ninfo={type='custom',label='设置',default={name='旧值'}}\n==/Settings==\n",
        r#"
        local f, first, pending = require "island.forms", true, {}
        island.on("resolve",function()
          assert(pending["旧值"] and not pending["错误"])
          pending["旧值"]({{label="旧请求", value=1}})
        end)
        island.preferences{mount=f.page{tabs={{id="a",title="编辑",children={
          f.form{key="info", title="设置", fields={
            f.text("name","名称"),
            f.search_select("choice","项目",{depends_on={"name"},source=function(v,done)
              pending[v.name]=done
              return function() pending[v.name]=nil end
            end}),
            f.toggle("extra","选项",{visible_when=function(v)
              if first then first=false; error("首次打开失败") end
              if v.name=="错误" then error("重建失败") end
              return false
            end}),
          }}
        }}}}}
    "#,
    );
    let mut router = PluginRouter::default();
    router.set_draft_writer(|d| {
        assert_eq!(d.settings["info"]["name"].as_str(), Some("旧值"));
        Ok(d.settings)
    });
    let (host, s) = start(&f, router);
    page(&s);
    assert!(s.action(named("edit:info"), None));
    assert!(matches!(update(&s), PrefsUpdate::Failed(e) if e.contains("首次打开失败")));
    assert!(send(&s, "edit:info", None).subview.is_some());
    assert!(s.action(
        named("draft:2:text:name"),
        Some(SettingValue::String("错误".into()))
    ));
    assert!(matches!(update(&s), PrefsUpdate::InputFailed(e) if e.contains("重建失败")));
    custom(&host, "resolve", None);
    assert!(format!("{:?}", page(&s)).contains("旧请求"));
    assert!(send(&s, "draft:2:save", None).subview.is_none());
}

#[test]
fn chained_sources_wait_for_verified_parents_and_clear_invalid_descendants() {
    let f = Fixture::new();
    plugin_with_header(
        &f,
        "==Settings==\ninfo={type='custom',label='设备',default={account=1,room=2,device=3,orphan=7}}\n==/Settings==\n",
        r#"
        local f, complete = require "island.forms"
        island.on("resolve", function() complete({{value=4,label="新账号"}}) end)
        island.preferences{mount=f.page{tabs={{id="a",title="编辑",children={
          f.form{key="info",title="设备",fields={
            f.select("account","账号",{font="monospace",font_size=15,selectable=false,
              source=function(_,done) complete=done; return function() end end}),
            f.select("room","房间",{depends_on={"account"},required=true,source=function()
              return {{value=5,label="房间一"}}
            end}),
            f.select("device","设备",{depends_on={"room"},source=function()
              return {{value=6,label="新设备"}}
            end}),
            f.text("owner","所有者"),
            f.select("orphan","无上级",{depends_on={"owner"},source=function() error("未选择上级") end})
          }}
        }}}}}
    "#,
    );
    let spec = discover(&f.dir).unwrap().plugins.pop().unwrap();
    let mut router = PluginRouter::default();
    router.set_draft_writer(move |d| {
        // 模拟宿主从磁盘递归合并 Header，已清空的可选值不能在保存时复活。
        let effective = spec.validate_settings(&d.settings).unwrap();
        assert_eq!(effective["info"]["device"], false.into());
        assert_eq!(effective["info"]["orphan"], false.into());
        Ok(effective)
    });
    let (host, s) = start(&f, router);
    page(&s);
    let loading = send(&s, "edit:info", None);
    assert!(!format!("{loading:?}").contains("新设备"));
    let notice = &loading.subview.as_ref().unwrap().children[0];
    assert!(matches!(notice.content(), PrefsNode::Callout { .. }));
    assert!(
        matches!(notice, PrefsNode::With { style, .. } if style.selectable == Some(false)
        && style.font.as_deref() == Some("monospace") && style.font_size == Some(15.))
    );
    custom(&host, "resolve", None);
    assert!(format!("{:?}", page(&s)).contains("原选项已失效"));
    let blocked = send(&s, "draft:1:save", None);
    assert!(format!("{blocked:?}").contains("请检查标出的字段"));
    let account = blocked.subview.as_ref().unwrap().children[0].content();
    let PrefsNode::Input { on_change, .. } = account else {
        panic!()
    };
    assert!(s.action(on_change.clone(), Some(SettingValue::Integer(4))));
    let current = page(&s);
    assert!(
        format!("{current:?}").contains("房间一") && !format!("{current:?}").contains("新设备")
    );
    let PrefsNode::Input { on_change, .. } =
        current.subview.as_ref().unwrap().children[1].content()
    else {
        panic!()
    };
    assert!(s.action(on_change.clone(), Some(SettingValue::Integer(5))));
    assert!(format!("{:?}", page(&s)).contains("新设备"));
    assert!(send(&s, "draft:1:save", None).subview.is_none());
}

#[test]
fn stale_wizard_navigation_cannot_skip_a_step() {
    let f = Fixture::new();
    plugin_with_header(
        &f,
        "==Settings==\ninfo={type='custom',label='设置',default={}}\n==/Settings==\n",
        r#"
        local f = require "island.forms"
        island.preferences{mount=f.page{tabs={{id="a",title="编辑",children={
          f.wizard{key="info",title="设置",steps={
            {title="准备",fields={}},
            {title="复核",fields={f.toggle("confirm","确认")}},
            {title="完成",fields={}}
          }}
        }}}}}
    "#,
    );
    let (_host, s) = start(&f, PluginRouter::default());
    page(&s);
    let p = send(&s, "edit:info", None);
    let next = &p.subview.as_ref().unwrap().footer_actions[0].on_click;
    for _ in 0..2 {
        assert!(s.action(next.clone(), None));
    }
    assert!(s.action(
        named("draft:1:toggle:confirm"),
        Some(SettingValue::Bool(true))
    ));
    let mut result = page(&s);
    if !format!("{result:?}").contains("Toggle(true)") {
        result = page(&s)
    }
    assert!(format!("{result:?}").contains("复核"));
}

#[test]
fn quota_editor_separates_credentials_and_retries_the_same_draft() {
    let f = Fixture::new();
    f.plugin_with_header(
        "quota",
        "==Settings==\nservices={type='custom',label='服务',default=[]}\n==/Settings==\n",
        r#"
        local f = require "island.forms"
        island.preferences { mount = f.page {tabs={{id="services", title="服务", children={
          f.entities { key="services", title="服务", searchable=true, toggleable=true,
            add_label="手动输入", add_style="secondary",
            editor=f.form {title="添加服务", fields={
              f.text("name","名称",{required=true}), f.secret("token","凭据",{required=true}),
              f.slider("low","低额度",{min=0,max=100,default=20}),
              f.tags("models","限定模型"),
            }, test=function(_,secret) return secret("token")=="private-test" end },
            item=function(v) return {title=v.name} end },
        }}}}}
    "#,
    );
    let mut router = PluginRouter::default();
    let (tx, rx) = std::sync::mpsc::channel();
    let first = std::sync::atomic::AtomicBool::new(true);
    router.set_draft_writer(move |mut draft| {
        let item = &draft.settings["services"][0];
        let slot = item["token"].as_str().unwrap();
        assert_eq!(
            draft.secrets.remove(slot).unwrap().unwrap(),
            b"private-test"
        );
        assert!(!format!("{:?}", draft.settings).contains("private-test"));
        tx.send(draft.settings.clone()).unwrap();
        if first.swap(false, std::sync::atomic::Ordering::Relaxed) {
            return Err("保存冲突".into());
        }
        Ok(draft.settings)
    });
    let (_host, s) = start(&f, router);
    let initial = page(&s);
    assert!(initial.subview.is_none());
    let PrefsNode::Section { actions, .. } = initial.tabs[0].children[0].content() else {
        panic!("缺少服务列表")
    };
    assert_eq!(actions[0].label, "手动输入");
    assert_eq!(actions[0].style, ActionStyle::Secondary);
    assert!(s.action(actions[0].on_click.clone(), None));
    assert!(page(&s).subview.is_some());
    assert!(format!("{:?}", send(&s, "draft:1:save", None)).contains("请填写名称"));
    send(
        &s,
        "draft:1:text:name",
        Some(SettingValue::String("工作".into())),
    );
    assert!(s.action(
        ActionId::SecretNamed("draft:1:secret:token".into()),
        Some(SettingValue::String("private-test".into()))
    ));
    assert!(!format!("{:?}", page(&s)).contains("private-test"));
    assert!(s.action(ActionId::Named("draft:1:test".into()), None));
    let result = page(&s);
    assert!(format!("{result:?}").contains("连接成功"));
    assert!(rx.try_recv().is_err());
    assert!(s.action(ActionId::Named("draft:1:save".into()), None));
    let failed = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    assert!(matches!(update(&s), PrefsUpdate::Failed(e) if e.contains("保存冲突")));
    assert!(send(&s, "draft:1:save", None).subview.is_none());
    let saved = rx.try_recv().unwrap();
    let item = &saved["services"][0];
    assert_eq!(item["id"], failed["services"][0]["id"]);
    assert_eq!(item["low"].as_integer(), Some(20));
    assert!(item["models"].as_array().unwrap().is_empty());
    assert_eq!(item["name"].as_str(), Some("工作"));
}

#[test]
fn clearing_an_inherited_credential_survives_reopening_and_saving() {
    let f = Fixture::new();
    plugin_with_header(
        &f,
        "==Settings==\ninfo={type='custom',label='服务',default={token='original'}}\n==/Settings==\n",
        r#"
        local f = require "island.forms"
        local mount = f.page {tabs={{id="a",title="服务",children={
          f.form{key="info",title="编辑",fields={f.secret("token","密钥")}}
        }}}}
        island.preferences{mount=function(ctx)
          ctx.secrets={has=function(slot) assert(slot=="original"); return true end}
          return mount(ctx)
        end}
        "#,
    );
    let spec = discover(&f.dir).unwrap().plugins.pop().unwrap();
    let mut router = PluginRouter::default();
    router.set_draft_writer(move |d| {
        let effective = spec.validate_settings(&d.settings).unwrap();
        assert_eq!(effective["info"]["token"].as_bool(), Some(false));
        if d.base["info"]["token"].is_str() {
            assert_eq!(d.secrets["original"], None);
        } else {
            assert!(d.secrets.is_empty());
        }
        Ok(effective)
    });
    let (_host, s) = start(&f, router);
    page(&s);
    let edit = send(&s, "edit:info", None);
    let PrefsNode::SecretInput {
        on_clear,
        has_value: true,
        ..
    } = edit.subview.as_ref().unwrap().children[0].content()
    else {
        panic!()
    };
    assert!(s.action(on_clear.clone(), None));
    page(&s);
    assert!(send(&s, "draft:1:save", None).subview.is_none());
    let reopened = send(&s, "edit:info", None);
    assert!(matches!(
        reopened.subview.as_ref().unwrap().children[0].content(),
        PrefsNode::SecretInput {
            has_value: false,
            ..
        }
    ));
    assert!(send(&s, "draft:2:save", None).subview.is_none());
}

#[test]
fn failed_list_render_cannot_test_a_discarded_draft_or_restore_a_deleted_entity() {
    let f = Fixture::new();
    plugin_with_header(
        &f,
        "==Settings==\nservices={type='custom',label='服务',default=[{id='a',token='old'},{id='b'}]}\n==/Settings==\n",
        r#"
        local f, fail, tests = require "island.forms", false, 0
        island.on("fail",function() fail=true end)
        local mount = f.page {tabs={{id="a",title="服务",children={
          f.entities{key="services",title="列表",toggleable=true,
            editor=f.form{title="编辑",fields={f.text("url","地址"),f.secret("token","密钥")},
              test=function(_,secret) tests=tests+1; return secret("token")=="old" end},
            item=function(v)
              if fail then fail=false; error("中断列表重建") end
              return {title=v.id..":"..tests}
            end}
        }}}}
        island.preferences{mount=function(ctx)
          ctx.secrets={has=function() return true end,get=function(slot) return slot end}
          return mount(ctx)
        end}
        "#,
    );
    let mut router = PluginRouter::default();
    let (tx, rx) = std::sync::mpsc::channel();
    router.set_draft_writer(move |draft| {
        tx.send(draft.settings.clone()).unwrap();
        Ok(draft.settings)
    });
    let (host, s) = start(&f, router);
    fn items(page: &PrefsPage) -> &[EntityItem] {
        let PrefsNode::Section { children, .. } = page.tabs[0].children[0].content() else {
            panic!()
        };
        let PrefsNode::Collection { items, .. } = children[0].content() else {
            panic!()
        };
        items
    }
    let interrupt = |action: &ActionId| {
        custom(&host, "fail", None);
        assert!(s.action(action.clone(), None));
        assert!(matches!(update(&s), PrefsUpdate::Failed(e) if e.contains("中断列表重建")));
    };
    let initial = page(&s);
    assert!(s.action(items(&initial)[0].on_edit.clone().unwrap(), None));
    page(&s);
    send(
        &s,
        "draft:1:text:url",
        Some(SettingValue::String("new".into())),
    );
    interrupt(&named("draft:1:cancel"));
    let list = send(&s, "draft:1:test", None);
    assert_eq!(items(&list)[0].title, "a:0");

    interrupt(items(&list)[0].on_delete.as_ref().unwrap());
    assert_eq!(
        rx.try_recv().unwrap()["services"].as_array().unwrap().len(),
        1
    );
    assert!(s.action(
        items(&list)[1].on_toggle.clone().unwrap(),
        Some(SettingValue::Bool(false))
    ));
    let fresh = page(&s);
    assert_eq!(items(&fresh).len(), 1);
    assert_eq!(items(&fresh)[0].title, "b:0");
    assert!(matches!(update(&s), PrefsUpdate::InputFailed(_)));
    assert!(rx.try_recv().is_err());
}

#[test]
fn replacing_the_parent_cancels_the_previous_request_and_rejects_late_results() {
    let f = Fixture::new();
    f.plugin_with_header("home", "==Settings==\nview={type='custom',label='设备',default={}}\n==/Settings==\n", r#"
        local f = require "island.forms"
        local completions, cancelled = {}, {}
        island.on("resolve",function()
          assert(cancelled[1] and not cancelled[2])
          completions[1]({{value="stale",label="旧设备"}})
          completions[2]({{value="current",label="客厅灯"}})
        end)
        island.preferences { mount=f.page {tabs={{id="a",title="设备",children={
          f.form {key="view", title="选择设备",fields={
            f.select("room","房间",{options={{value=1,label="卧室"},{value=2,label="客厅"}}}),
            f.multiselect("devices","设备",{depends_on={"room"},required=true,source=function(v,done)
              completions[v.room] = done
              return function() cancelled[v.room] = true end
            end}),
          }}
        }}}}}
    "#);
    let (host, s) = start(&f, PluginRouter::default());
    page(&s);
    assert!(format!("{:?}", send(&s, "edit:view", None)).contains("正在加载"));
    send(&s, "draft:1:select:room", Some(SettingValue::Integer(2)));
    send_event(&host, "home", "resolve");
    let result = format!("{:?}", page(&s));
    assert!(result.contains("客厅灯") && !result.contains("旧设备"));
    assert!(send(&s, "draft:1:cancel", None).subview.is_none());
}

#[test]
fn cancelled_authorization_cannot_consume_a_late_response() {
    let f = Fixture::new();
    f.plugin(
        "auth",
        r#"
        local f, p = require "island.forms", island.prefs
        local attempt, cancelled, completed, previous = 0, false, 0
        island.preferences {mount=f.page {tabs={{id="auth",title="授权",children={
          f.authorization {id="sign_in", title="账号", start=function(show,finish)
            attempt = attempt + 1
            if previous then
              assert(cancelled)
              previous("stale")
              finish("ok")
            else
              previous = finish
            end
            return function() cancelled = true end
          end, on_success=function(v) assert(v=="ok"); completed=completed+1 end},
          function() return p.key_value{label="完成次数",value=tostring(completed)} end
        }}}}}
    "#,
    );
    let (_host, s) = start(&f, PluginRouter::default());
    let mut current = page(&s);
    for state in ["取消授权", "开始授权", "授权成功"] {
        let PrefsNode::Section { actions, .. } = current.tabs[0].children[0].content() else {
            panic!()
        };
        assert!(s.action(actions[0].on_click.clone(), None));
        current = page(&s);
        if !format!("{current:?}").contains(state) {
            current = page(&s);
        }
        assert!(format!("{current:?}").contains(state));
    }
    assert!(
        matches!(current.tabs[0].children[1].content(), PrefsNode::Row{description:Some(value),..} if value=="1")
    );
}

#[test]
fn rules_preview_order_filter_batch_and_remove_use_the_same_rule_ids() {
    let f = Fixture::new();
    f.plugin_with_header(
        "feed",
        r#"==Settings==
rules={type="custom",label="订阅规则",default=[]}
==/Settings==
"#,
        r#"
        local f,p = require "island.forms", island.prefs
        local sample = {title="Node[Seek] 讨论",category="VPS"}
        island.preferences {mount=f.page{tabs={{id="filters",title="订阅",children={
          f.rules{key="rules",title="订阅规则",sample=function() return sample end,
            fields={{value="title",label="标题"},{value="category",label="板块"}}},
          function(ctx)
            local decision, id = f.evaluate(ctx.settings.rules, sample)
            return p.status{text=decision or "未命中"}
          end
        }}}}}
    "#,
    );
    let mut router = PluginRouter::default();
    let (tx, rx) = std::sync::mpsc::channel();
    router.set_draft_writer(move |d| {
        assert!(d.secrets.is_empty());
        tx.send((d.settings.clone(), d.remove.map(|r| r.slots)))
            .unwrap();
        Ok(d.settings)
    });
    let (_host, s) = start(&f, router);
    let mut current = page(&s);
    let mut ids = vec![];
    for (i, name) in ["硬件一", "硬件二", "优惠"].iter().enumerate() {
        let prefix = format!("draft:{}", i + 1);
        send(&s, "entities:rules:add", None);
        send(
            &s,
            &format!("{prefix}:text:name"),
            Some(SettingValue::String(name.to_string())),
        );
        let edit = send(&s, &format!("{prefix}:term:add"), None);
        let PrefsNode::Stack { children, .. } =
            edit.subview.as_ref().unwrap().children[2].content()
        else {
            panic!()
        };
        let id = children[0].id().unwrap();
        send(
            &s,
            &format!("{prefix}:term:{id}:value"),
            Some(SettingValue::String("[seek]".into())),
        );
        if i == 0 {
            send(
                &s,
                &format!("{prefix}:select:decision"),
                Some(SettingValue::String("exclude".into())),
            );
            let preview = send(&s, &format!("{prefix}:test"), None);
            assert!(format!("{preview:?}").contains("样本命中"));
            assert!(rx.try_recv().is_err());
        }
        current = send(&s, &format!("{prefix}:save"), None);
        ids.push(
            rx.try_recv().unwrap().0["rules"][i]["id"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
    }
    let result = |page: &PrefsPage| {
        let PrefsNode::Badge(mark) = &page.tabs[0].children[1] else {
            panic!()
        };
        mark.text.clone()
    };
    assert_eq!(result(&current), "exclude");
    let PrefsNode::Section { children, .. } = current.tabs[0].children[0].content() else {
        panic!()
    };
    let PrefsNode::Collection {
        on_reorder: Some(action),
        ..
    } = children[1].content()
    else {
        panic!()
    };
    ids.swap(0, 1);
    assert!(s.action(
        action.clone(),
        Some(SettingValue::Array(
            ids.iter().cloned().map(SettingValue::String).collect()
        ))
    ));
    assert_eq!(result(&page(&s)), "include");
    assert_eq!(
        rx.try_recv().unwrap().0["rules"][0]["id"].as_str(),
        Some(ids[0].as_str())
    );
    let filtered = send(
        &s,
        "entities:rules:search",
        Some(SettingValue::String("硬件".into())),
    );
    let PrefsNode::Section {
        actions, children, ..
    } = filtered.tabs[0].children[0].content()
    else {
        panic!()
    };
    assert!(matches!(
        children[1].content(),
        PrefsNode::Collection {
            reorderable: false,
            ..
        }
    ));
    assert!(s.action(actions[2].on_click.clone(), None));
    let disabled = page(&s);
    let (effective, _) = rx.try_recv().unwrap();
    let enabled: Vec<_> = effective["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["enabled"].as_bool().unwrap())
        .collect();
    assert_eq!(enabled, [false, false, true]);
    let PrefsNode::Section { children, .. } = disabled.tabs[0].children[0].content() else {
        panic!()
    };
    let PrefsNode::Collection { items, .. } = children[1].content() else {
        panic!()
    };
    assert!(s.action(items[0].on_delete.clone().unwrap(), None));
    page(&s);
    let (effective, slots) = rx.try_recv().unwrap();
    assert_eq!(effective["rules"].as_array().unwrap().len(), 2);
    assert!(slots.unwrap().is_empty());
}

#[test]
fn capabilities_follow_device_identity_and_offline_controls_reject_old_input() {
    let f = Fixture::new();
    f.plugin("house", r#"
        local f,p = require "island.forms",island.prefs
        local light = {id="lamp", title="阅读灯", values={on=false,brightness=60,mode="a"},
          capabilities={f.toggle("on","开关"),f.slider("brightness","亮度",{min=1,max=100,visible_when={on=true},
            validate=function(v) if v==80 then return "超出节能限制" end end}),
            f.select("mode","模式",{options={{value="a",label="阅读"},{value="b",label="夜灯"}}})}}
        local other = {id="plug",title="插座",values={on=false},capabilities={f.toggle("on","开关")}}
        local room = {id="study", title="书房", children={light,other}}
        island.preferences {mount=f.page{tabs={{id="room",title="设备",children={
          f.compose(p.grid,{children={
            f.devices{id="home",items=function() return {room} end,
              on_change=function(id,k,v)
                assert(id=="lamp" and not other.values.on)
                light.values[k]=v
                if k=="on" then light.capabilities[3].options[2]=nil end
                if k=="mode" then
                  light.capabilities[3],light.values.mode=f.toggle("mode","夜间模式"),false
                end
                room.children={other,light}
                light.disabled = k=="brightness"
              end},
            p.table{columns={"项目","读数"},rows={{"温度","25 °C"}}}
          }})
        }}}}}
    "#);
    let (_host, s) = start(&f, PluginRouter::default());
    assert!(!format!("{:?}", page(&s)).contains("亮度"));
    let p = send(
        &s,
        "tree:home:lamp:toggle:on",
        Some(SettingValue::Bool(true)),
    );
    assert!(format!("{p:?}").contains("亮度"));
    assert!(s.action(
        named("tree:home:lamp:select:mode"),
        Some(SettingValue::String("b".into()))
    ));
    assert!(matches!(update(&s), PrefsUpdate::InputFailed(e) if e.contains("选项已更新")));
    assert!(s.action(
        named("tree:home:lamp:slider:brightness"),
        Some(SettingValue::Integer(80))
    ));
    assert!(matches!(update(&s), PrefsUpdate::InputFailed(e) if e.contains("超出节能限制")));
    let mode = "tree:home:lamp:select:mode";
    let night = send(&s, mode, Some(SettingValue::String("a".into())));
    assert!(format!("{night:?}").contains("夜间模式"));
    assert!(s.action(named(mode), Some(SettingValue::String("off".into()))));
    assert!(matches!(update(&s), PrefsUpdate::InputFailed(e) if e.contains("页面已更新")));
    let p = send(
        &s,
        "tree:home:lamp:slider:brightness",
        Some(SettingValue::Integer(66)),
    );
    assert!(format!("{p:?}").contains("离线"));
    assert!(s.action(
        named("tree:home:lamp:toggle:on"),
        Some(SettingValue::Bool(false))
    ));
    assert!(matches!(update(&s), PrefsUpdate::InputFailed(_)));
}
