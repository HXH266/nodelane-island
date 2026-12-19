use super::*;
use ::windows::{
    Data::Xml::Dom::XmlDocument,
    core::{GUID, HSTRING, factory, imp::IGenericFactory},
};

fn xml_document() -> XmlDocument {
    // 各用例独立初始化和释放 COM，不能跨用例复用 XmlDocument::new 的静态激活工厂。
    let factory = factory::<XmlDocument, IGenericFactory>().unwrap();
    factory.ActivateInstance().unwrap()
}

fn row(tag: &str, text: &str) -> Toast {
    Toast {
        source: "App".into(),
        group: "group".into(),
        tag: tag.into(),
        texts: vec![text.into()],
        avatar: None,
        has_inline_image: false,
        activation: BTreeMap::new(),
        launch: None,
    }
}

const GENERIC: Id = (1, 0);
const EXACT: Id = (2, 0);
const UNIVERSAL: Id = (3, 0);

impl Hub {
    fn take(&self, id: Id) -> Option<Batch> {
        let (batch, next) = self.pending(id)?;
        assert!(self.accept(id, next));
        Some(batch)
    }

    fn scan(&self, read: impl Fn(&str, &Activation) -> Result<Items, &'static str>) -> bool {
        self.scan_with(|| panic!("按来源订阅不应枚举通知中心"), read)
    }
}

fn watch(key: &str, source: Option<&str>) -> Watch {
    Watch {
        generation: Weak::new(),
        key: key.into(),
        source: source.map(String::from),
        default_enabled: false,
        activation: Arc::default(),
        seen: None,
    }
}

fn routed() -> Arc<Hub> {
    let hub = Arc::new(Hub::default());
    {
        // 用固定的合并信号代替后台线程，任何自动化测试都不读桌面通知。
        let mut r = hub.0.lock().unwrap();
        r.wake = Some(mpsc::sync_channel(1).0);
        r.watches.insert(GENERIC, watch("a", None));
        r.watches.insert(EXACT, watch("b", Some("App")));
    }
    hub.configure(Some(
        [
            ("a".into(), BTreeSet::from(["App".into(), "Other".into()])),
            ("b".into(), BTreeSet::from(["App".into(), "Other".into()])),
        ]
        .into(),
    ));
    hub
}

fn apps(sources: &[&str]) -> Apps {
    sources
        .iter()
        .map(|s| (s.to_string(), Some(format!("{s} Name"))))
        .collect()
}

fn message(source: &str, text: &str) -> Items {
    snapshot(vec![Toast {
        source: source.into(),
        ..row("tag", text)
    }])
}

#[test]
fn all_discovers_first_messages_and_only_rebaselines_handed_over_sources() {
    let hub = routed();
    {
        let mut r = hub.0.lock().unwrap();
        let mut all = watch("c", Some(ALL));
        all.default_enabled = true;
        r.watches.insert(UNIVERSAL, all);
        hub.route(&mut r);
    }
    let scan = |sources: &[&str], text| {
        let mut read = BTreeSet::new();
        hub.scan_with(
            || Ok(apps(sources)),
            |source, _| {
                assert!(source != ALL && read.insert(source.to_owned()));
                Ok(message(source, text))
            },
        );
    };
    scan(&["App", "Other", "Old"], "history");
    let first = hub.take(UNIVERSAL).unwrap();
    assert!(first.added.is_empty());
    assert_eq!(
        first.sources,
        [(ALL.into(), "ready"), ("Old".into(), "ready")].into()
    );
    // 枚举刚结束时 App 才送到，专属已读到它，全应用还没有发现这个来源。
    scan(&["Other", "Old", "New"], "new");
    assert_eq!(hub.take(EXACT).unwrap().added[0].1.source, "App");
    assert_eq!(hub.take(GENERIC).unwrap().added[0].1.source, "Other");
    let batch = hub.take(UNIVERSAL).unwrap();
    assert_eq!(batch.added.len(), 2);
    let lua = Lua::new();
    let added = batch
        .table(&lua, &Rc::default(), Rc::new(|_| {}))
        .unwrap()
        .get::<Table>("added")
        .unwrap();
    lua.load(
        r#"
        local items = ...
        for _, item in ipairs(items) do
            assert(item.source == "Old" or item.source == "New")
            assert(item.app_name == item.source .. " Name")
            assert(item.texts[1] == "new")
        end
    "#,
    )
    .call::<()>(added)
    .unwrap();

    // 撤掉专属和点名订阅，全应用接手时原有两项保持可见。
    hub.configure(Some(Grants::new()));
    let sources = ["App", "Other", "Old", "New"];
    scan(&sources, "new");
    let transfer = hub.take(UNIVERSAL).unwrap();
    assert!(
        transfer.added.is_empty() && transfer.updated.is_empty() && transfer.removed.is_empty()
    );
    scan(&sources, "edit");
    let edit = hub.take(UNIVERSAL).unwrap();
    assert_eq!((edit.added.len(), edit.updated.len()), (2, 2));
    let app = edit
        .added
        .iter()
        .find(|(_, row, _)| row.source == "App")
        .unwrap()
        .0
        .clone();
    hub.configure(Some([("b".into(), BTreeSet::from(["App".into()]))].into()));
    assert_eq!(hub.take(UNIVERSAL).unwrap().removed, [app]);
    scan(&["App"], "edit");
    assert!(hub.take(EXACT).unwrap().added.is_empty());
    assert_eq!(hub.take(UNIVERSAL).unwrap().removed.len(), 3);
}

#[test]
fn all_selection_is_separate_from_named_sources_and_recovers_without_replay() {
    let hub = routed();
    {
        let mut r = hub.0.lock().unwrap();
        r.watches.insert(UNIVERSAL, watch("c", Some(ALL)));
        r.watches.insert((3, 1), watch("c", Some("Private")));
        r.watches.insert((3, 2), watch("c", None));
        r.watches.insert((4, 0), watch("d", Some(ALL)));
    }
    hub.configure(Some(
        [
            ("c".into(), BTreeSet::from([ALL.into(), "*-Private".into()])),
            ("d".into(), BTreeSet::from([ALL.into()])),
        ]
        .into(),
    ));
    assert!(hub.take((3, 2)).unwrap().sources.is_empty());
    assert_eq!(hub.take((4, 0)).unwrap().sources[ALL], "standby");
    let scan = |text| {
        hub.scan_with(
            || Ok(apps(&["App", "Private"])),
            |source, _| {
                assert_eq!(source, "App");
                Ok(message(source, text))
            },
        )
    };
    scan("history");
    scan("new");
    let id = hub.take(UNIVERSAL).unwrap().added[0].0.clone();
    assert_eq!(
        hub.choices(3).0,
        [(ALL.into(), true), ("Private".into(), false)].into()
    );
    hub.remove(3, Some(1));
    scan("new");
    assert!(hub.take(UNIVERSAL).is_none());
    for error in ["unavailable", "denied"] {
        hub.scan_with(|| Err(error), |_, _| unreachable!());
        let failed = hub.take(UNIVERSAL).unwrap();
        assert_eq!(failed.sources, [(ALL.into(), error)].into());
        assert_eq!(failed.removed, std::slice::from_ref(&id));
        scan("new");
        assert!(hub.take(UNIVERSAL).unwrap().added.is_empty());
        scan("changed");
        assert_eq!(hub.take(UNIVERSAL).unwrap().added.len(), 1);
    }
    hub.remove(3, None);
    assert_eq!(
        hub.take((4, 0)).unwrap().sources,
        [(ALL.into(), "starting")].into()
    );
    hub.scan_with(
        || {
            hub.configure(Some([("d".into(), BTreeSet::new())].into()));
            Ok(apps(&["late"]))
        },
        |_, _| unreachable!(),
    );
    assert!(hub.take((4, 0)).unwrap().sources.is_empty());
    assert!(!hub.choices(4).0[ALL]);
    assert!(!hub.scan(|_, _| unreachable!()));
}

#[test]
fn a_new_per_app_switch_revokes_an_inflight_first_message() {
    let hub = routed();
    hub.0
        .lock()
        .unwrap()
        .watches
        .insert(UNIVERSAL, watch("c", Some(ALL)));
    hub.configure(Some([("c".into(), BTreeSet::from([ALL.into()]))].into()));
    hub.scan_with(|| Ok(Apps::new()), |_, _| unreachable!());
    assert_eq!(hub.take(UNIVERSAL).unwrap().sources[ALL], "ready");
    let discover = || Ok(apps(&["New"]));
    hub.scan_with(discover, |source, _| {
        let mut r = hub.0.lock().unwrap();
        r.watches.insert((3, 1), watch("c", Some("New")));
        hub.route(&mut r);
        Ok(message(source, "pending"))
    });
    assert!(hub.take(UNIVERSAL).is_none());
    hub.scan_with(discover, |_, _| unreachable!());
    assert!(hub.take(UNIVERSAL).is_none());

    // 构造回调参数时专属接手，未交给 Lua 的批次不能把其他来源也标记成已消费。
    hub.scan_with(|| Ok(apps(&["App", "Other"])), |s, _| Ok(message(s, "new")));
    let (pending, next) = hub.pending(UNIVERSAL).unwrap();
    assert_eq!(pending.added.len(), 2);
    drop(pending);
    hub.configure(Some(
        [
            ("c".into(), BTreeSet::from([ALL.into()])),
            ("b".into(), BTreeSet::from(["App".into()])),
        ]
        .into(),
    ));
    assert!(!hub.accept(UNIVERSAL, next));
    let actual = hub.take(UNIVERSAL).unwrap();
    assert_eq!(actual.added.len(), 1);
    assert_eq!(actual.added[0].1.source, "Other");
    assert!(actual.removed.is_empty());
}

#[test]
fn defaults_yield_to_the_saved_selection_and_unreadable_config() {
    let hub = routed();
    hub.0
        .lock()
        .unwrap()
        .watches
        .get_mut(&EXACT)
        .unwrap()
        .default_enabled = true;
    hub.configure(Some(Grants::new()));
    assert!(hub.choices(EXACT.0).0["App"]);
    assert!(hub.take(GENERIC).unwrap().sources.is_empty());
    hub.scan(|_, _| Ok(Items::new()));
    hub.scan(|_, _| Ok(snapshot(vec![row("1", "new")])));
    let id = hub.take(EXACT).unwrap().added[0].0.clone();
    hub.configure(Some([("b".into(), BTreeSet::new())].into()));
    assert_eq!(hub.take(EXACT).unwrap().removed, [id]);
    assert!(!hub.choices(EXACT.0).0["App"]);
    hub.configure(Some(Grants::new()));
    assert!(hub.choices(EXACT.0).0["App"]);
    hub.configure(None);
    assert!(!hub.choices(EXACT.0).0["App"]);
}

#[test]
fn avatar_replacement_uses_the_local_logo_and_keeps_the_notification_id() {
    let _apt = Apartment::new().unwrap();
    let path = std::env::temp_dir().join(format!("Island avatar {:?}.png", GUID::new().unwrap()));
    image::RgbaImage::new(1, 1).save(&path).unwrap();
    let uri = url::Url::from_file_path(&path).unwrap();
    let xml = xml_document();
    xml.LoadXml(&HSTRING::from(format!(
        r#"<toast><visual><binding template="ToastGeneric"><text>same</text><image placement="appLogoOverride" src="{uri}"/></binding></visual></toast>"#
    ))).unwrap();
    let hub = routed();
    hub.scan(|_, _| Ok(Items::new()));
    hub.scan(|_, _| Ok(snapshot(vec![row("a", "same")])));
    let id = hub.take(EXACT).unwrap().added[0].0.clone();
    hub.scan(|source, keys| {
        Ok(snapshot(vec![
            windows::toast(source, "group".into(), "a".into(), &xml, keys).unwrap(),
        ]))
    });
    let batch = hub.take(EXACT).unwrap();
    assert_eq!(batch.updated[0].0, id);
    let lua = Lua::new();
    let item = batch
        .table(&lua, &Rc::default(), Rc::new(|_| {}))
        .unwrap()
        .get::<Table>("updated")
        .unwrap()
        .get::<Table>(1)
        .unwrap();
    assert!(!item.get::<bool>("has_inline_image").unwrap());
    assert!(!item.contains_key("activation").unwrap());
    assert_eq!(
        item.get::<mlua::LuaString>("avatar")
            .unwrap()
            .as_bytes()
            .as_ref(),
        std::fs::read(&path).unwrap()
    );
    std::fs::remove_file(&path).unwrap();
    for invalid in [
        uri.as_str(),
        "file://server/share/a.png",
        "https://example.org/a.png",
        "relative.png",
    ] {
        assert!(windows::avatar(invalid).is_none());
    }
}

#[test]
fn only_the_matching_subscription_gets_requested_protocol_markers() {
    let _apt = Apartment::new().unwrap();
    let xml = xml_document();
    let hub = routed();
    hub.0
        .lock()
        .unwrap()
        .watches
        .get_mut(&EXACT)
        .unwrap()
        .activation = Arc::new(Activation {
        keys: vec!["kind".into(), "type".into(), "target".into()],
        origins: vec![],
    });
    hub.scan(|_, _| Ok(Items::new()));
    let send = |mode: &str| {
        xml.LoadXml(&HSTRING::from(format!(
            r#"<toast activationType="{mode}" launch="app://open?Kind=News;id=123&amp;type=2&amp;target=https://example.org">
            <visual><binding template="ToastGeneric"><image src="banner"/></binding></visual></toast>"#
        ))).unwrap();
        hub.scan(|source, keys| {
            Ok(snapshot(vec![
                windows::toast(source, "g".into(), "a".into(), &xml, keys).unwrap(),
            ]))
        });
    };
    send("foreground");
    let batch = hub.take(EXACT).unwrap();
    let row = &batch.added[0].1;
    assert!(row.has_inline_image && row.avatar.is_none() && row.activation.is_empty());
    send("protocol");
    assert!(hub.take(GENERIC).unwrap().updated.is_empty());
    let lua = Lua::new();
    let batch = hub
        .take(EXACT)
        .unwrap()
        .table(&lua, &Rc::default(), Rc::new(|_| {}))
        .unwrap();
    let item = batch
        .get::<Table>("updated")
        .unwrap()
        .get::<Table>(1)
        .unwrap();
    assert_eq!(
        item.get::<BTreeMap<String, String>>("activation").unwrap(),
        [("kind".into(), "News".into()), ("type".into(), "2".into())].into()
    );
    assert!(!item.contains_key("activate").unwrap());
}

#[test]
fn activation_is_bound_to_the_current_root_protocol_and_user_action() {
    use mlua::Value;
    let _apt = Apartment::new().unwrap();
    let xml = xml_document();
    let hub = routed();
    hub.0
        .lock()
        .unwrap()
        .watches
        .get_mut(&EXACT)
        .unwrap()
        .activation = Arc::new(Activation {
        keys: vec![],
        origins: vec!["example-chat://open".into()],
    });
    let send = |attrs: &str| {
        xml.LoadXml(&HSTRING::from(format!(
            r#"<toast {attrs}><actions><action activationType="protocol" arguments="example-chat://open?join=1"/></actions></toast>"#
        ))).unwrap();
        hub.scan(|source, filter| {
            Ok(snapshot(vec![
                windows::toast(source, "g".into(), "a".into(), &xml, filter).unwrap(),
            ]))
        });
    };
    hub.scan(|_, _| Ok(Items::new()));
    send("");
    assert!(hub.take(EXACT).unwrap().added[0].1.launch.is_none());
    send(
        r#"activationType="protocol" launch="example-chat://open" protocolActivationTargetApplicationPfn="Other_123""#,
    );
    assert!(hub.take(EXACT).is_none());
    for other in [
        "https://open",
        "example-chat://open.other",
        "example-chat://a@open",
        "example-chat://open/path/..",
        "example-chat://open?x=&quot; arg",
    ] {
        send(&format!(r#"activationType="protocol" launch="{other}""#));
        assert!(hub.take(EXACT).is_none());
    }
    send(r#"activationType="protocol" launch="Example-Chat://Open/?id=A;type=1&amp;b=2""#);
    let batch = hub.take(EXACT).unwrap();
    let id = batch.updated[0].0.clone();
    assert_eq!(
        batch.updated[0].1.launch.as_deref(),
        Some("Example-Chat://Open/?id=A;type=1&b=2")
    );
    assert!(hub.take(GENERIC).unwrap().added[0].1.launch.is_none());
    let lua = Lua::new();
    let allowed = Rc::new(Cell::new(false));
    let item = batch
        .table(&lua, &allowed, Rc::new(|_| {}))
        .unwrap()
        .get::<Table>("updated")
        .unwrap()
        .get::<Table>(1)
        .unwrap();
    let activate = item.get::<mlua::Function>("activate").unwrap();
    assert!(activate.call::<Value>(()).unwrap().is_nil());
    // 只换目标也得通知插件；旧动作不可打开相同标签的新会话。
    send(r#"activationType="protocol" launch="example-chat://open?id=B""#);
    let batch = hub.take(EXACT).unwrap();
    assert_eq!(batch.updated[0].0, id);
    allowed.set(true);
    assert!(activate.call::<Value>(()).unwrap().is_nil() && !allowed.get());
    let second = Arc::downgrade(&batch.updated[0].1);
    drop(batch);
    hub.scan(|_, _| Ok(Items::new()));
    send(r#"activationType="protocol" launch="example-chat://open?id=B""#);
    assert!(second.upgrade().is_none());
    let latest = Arc::downgrade(&hub.take(EXACT).unwrap().updated[0].1);
    assert!(latest.upgrade().is_some());
    hub.configure(None);
    assert!(latest.upgrade().is_none());
}

#[test]
fn routing_rebaseline_and_coalescing_follow_the_actual_consumer() {
    let hub = routed();
    let (generic, exact) = (GENERIC, EXACT);
    let read = |result| {
        hub.0
            .lock()
            .unwrap()
            .feeds
            .get_mut("App")
            .unwrap()
            .refresh(result)
    };
    let send = |rows| read(Ok(snapshot(rows)));
    assert!(send(vec![row("a", "history")]));
    let initial = hub.take(exact).unwrap();
    assert_eq!(initial.sources, [("App".into(), "ready")].into());
    assert!(initial.added.is_empty());
    let fallback = hub.take(generic).unwrap();
    assert_eq!(fallback.sources["App"], "standby");
    assert_eq!(fallback.sources["Other"], "starting");
    assert!(!send(vec![row("a", "history")]));
    assert!(send(vec![row("a", "first"), row("b", "gone")]));
    assert!(send(vec![row("a", "second")]));
    let added = hub.take(exact).unwrap();
    assert_eq!(added.added.len(), 1);
    assert_eq!(added.added[0].1.texts, ["second"]);
    assert!(hub.take(generic).is_none());
    let id = added.added[0].0.clone();
    send(vec![row("a", "third")]);
    assert_eq!(hub.take(exact).unwrap().updated[0].0, id);
    assert!(read(Err("denied")));
    let revoked = hub.take(exact).unwrap();
    assert_eq!(revoked.removed, [id]);
    assert_eq!(revoked.sources["App"], "denied");
    send(vec![row("a", "third")]);
    assert!(hub.take(exact).unwrap().added.is_empty());
    send(vec![row("a", "pending")]);
    hub.remove(2, None);
    assert!(hub.take(exact).is_none());
    send(vec![row("a", "pending")]);
    assert!(hub.take(generic).unwrap().added.is_empty());
    send(vec![row("", "same"), row("", "same")]);
    let pair = hub.take(generic).unwrap();
    assert_eq!(pair.added.len(), 2);
    send(vec![row("", "same")]);
    assert_eq!(hub.take(generic).unwrap().removed.len(), 1);
    hub.configure(Some(Grants::new()));
    let closed = hub.take(generic).unwrap();
    assert!(closed.sources.is_empty() && closed.removed.len() == 1);
    assert!(hub.0.lock().unwrap().feeds.is_empty());
}

#[test]
fn system_denial_discards_pending_content_across_sources_but_read_errors_are_local() {
    let hub = routed();
    hub.scan(|_, _| Ok(Items::new()));
    hub.scan(|s, _| match s {
        "App" => Ok(snapshot(vec![row("a", "visible")])),
        _ => Err("unavailable"),
    });
    let id = hub.take(EXACT).unwrap().added[0].0.clone();
    assert_eq!(hub.take(GENERIC).unwrap().sources["Other"], "unavailable");
    hub.scan(|s, _| match s {
        "App" => Ok(snapshot(vec![row("a", "pending")])),
        _ => Err("denied"),
    });
    let revoked = hub.take(EXACT).unwrap();
    assert!(revoked.updated.is_empty() && revoked.added.is_empty());
    assert_eq!(revoked.removed, [id]);
    assert_eq!(revoked.sources["App"], "denied");
    assert_eq!(hub.take(GENERIC).unwrap().sources["Other"], "denied");
    hub.scan(|_, _| Ok(snapshot(vec![row("a", "pending")])));
    assert!(hub.take(EXACT).unwrap().added.is_empty());
}

#[test]
fn unrelated_edits_keep_inflight_reads_but_revocation_stops_the_scan() {
    let hub = routed();
    hub.scan(|_, _| Ok(Items::new()));
    let mut grants = hub.0.lock().unwrap().grants.clone().unwrap();
    grants.insert("unsubscribed".into(), BTreeSet::from(["App".into()]));
    hub.scan(|s, _| {
        if s == "App" {
            hub.configure(Some(grants.clone()));
            return Ok(snapshot(vec![row("a", "kept")]));
        }
        Ok(Items::new())
    });
    assert_eq!(hub.take(EXACT).unwrap().added.len(), 1);
    hub.scan(|s, _| {
        assert_eq!(s, "App");
        hub.configure(None);
        Ok(snapshot(vec![row("a", "late")]))
    });
    let closed = hub.take(EXACT).unwrap();
    assert!(closed.sources.is_empty() && closed.removed.len() == 1 && closed.updated.is_empty());
    assert!(!hub.scan(|_, _| unreachable!()));
    assert!(hub.0.lock().unwrap().wake.is_none());
}

#[test]
fn removed_subscription_messages_dismiss_matching_published_alerts() {
    use crate::{PluginEvent, PluginHost};
    use island_core::activity::HostCommand;
    let dir = std::env::temp_dir().join(format!(
        "Island notification dismiss {}",
        std::process::id()
    ));
    let plugins = dir.join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::write(
        plugins.join("probe.lua"),
        r#"--[[
==IslandPlugin==
@id          probe
@name        probe
@version     1
@api         1
==/IslandPlugin==
]]
local label = island.ui.text("notice")
island.notifications.watch({source = "App"}, function(batch)
    for _, item in ipairs(batch.added) do
        local text = island.ui.text("notice alert")
        island.alert {id = item.id, channel = "notice",
            view = function() return {compact = {leading = text}, expanded = {center = text}} end}
    end
    if #batch.removed > 0 then
        local text = island.ui.text("closed")
        island.activity {id = "closed", channel = "closed",
            view = function() return {minimal = text} end}
    end
end)
island.activity {id = "ready", channel = "ready", view = function() return {minimal = label} end}
"#,
    )
    .unwrap();
    let mut host = unsafe { PluginHost::open(&dir) }.unwrap();
    host.notifications.0.lock().unwrap().wake = Some(mpsc::sync_channel(1).0);
    loop {
        let command = host
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        match command {
            HostCommand::Upsert(activity) if activity.id.id.as_ref() == "ready" => break,
            HostCommand::Alert(alert) => {
                panic!("unexpected alert {:?}", alert.views.expanded.center)
            }
            _ => continue,
        }
    }
    let key = host.plugins()[0].notification_key();
    host.notifications
        .configure(Some([(key, BTreeSet::from(["App".to_string()]))].into()));
    let app_name = || {
        Ok::<_, &'static str>(BTreeMap::from([(
            "App".to_string(),
            Some("App Name".to_string()),
        )]))
    };
    host.notifications
        .scan_with(app_name, |_, _| Ok(Items::new()));
    host.notifications
        .scan_with(app_name, |_, _| Ok(message("App", "first")));
    let id = loop {
        match host
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
        {
            HostCommand::Alert(alert) => break alert.id.id.clone(),
            _ => continue,
        }
    };
    host.notifications
        .scan_with(app_name, |_, _| Ok(Items::new()));
    let mut dismissed = false;
    let mut closed = false;
    for _ in 0..8 {
        match host
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
        {
            HostCommand::Dismiss(alert) if alert.id == id => dismissed = true,
            HostCommand::Upsert(activity) if activity.id.id.as_ref() == "closed" => closed = true,
            _ => {}
        }
        if dismissed && closed {
            break;
        }
    }
    assert!(dismissed, "removed subscription id must dismiss the alert");
    assert!(closed, "plugin callback still runs after removal");
    assert!(host.send("probe", PluginEvent::Unload));
    assert_eq!(host.unload("probe"), crate::UnloadResult::Exited);
    drop(host);
    let _ = std::fs::remove_dir_all(&dir);
}
