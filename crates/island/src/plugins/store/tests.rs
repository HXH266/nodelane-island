use super::*;
use crate::plugins::{
    preferences::connect,
    tests::{isolated_installation, start_runtime},
};
use island_core::{
    activity::HostCommand,
    view::{TextStyle, View, ViewKind},
};
use island_script::package;
use serde_json::json;
use std::io::Write;
use std::net::TcpListener;
use std::path::Path;
#[path = "../../feed/test_server.rs"]
mod test_server;
use test_server::{catalog, index, reply, server};
#[path = "../../../../island-http/test_source.rs"]
mod test_source;
use test_source::gated_source;

fn package_at(dir: &Path, id: &str, version: &str, seed: u8, body: &str) -> Result<Vec<u8>> {
    let path = dir.join(format!("{id}.lua"));
    fs::write(
        &path,
        format!(
            "--[[\n==IslandPlugin==\n@id {id}\n@name 测试\n@version {version}\n@api 1\n@author 作者\n@license MIT\n@source https://example.org/project\n@tags one two three four\n==/IslandPlugin==\n]]\n{body}"
        ),
    )?;
    Ok(package::pack(&path, &[seed; 32], |_| unreachable!())?)
}

fn manifest(p: &package::Verified) -> String {
    format!(
        "<?island-release {}?><package><metadata><id>{}</id><version>{}</version>\
         <packageTypes><packageType name=\"IslandPlugin\"/></packageTypes></metadata></package>",
        p.token, p.release.id, p.release.version
    )
}

fn registration(version: &str) -> Vec<u8> {
    registration_entry(json!({"version":version,"listed":true}))
}

fn registration_entry(entry: serde_json::Value) -> Vec<u8> {
    reply(
        200,
        &json!({"items":[{"items":[{"catalogEntry": entry}]}]}).to_string(),
    )
}

// 已安装插件的检查先建立基线，之后只列出各用例关心的响应。
fn online(
    replies: impl FnOnce(&str) -> Vec<Vec<u8>>,
) -> (String, mpsc::Receiver<(String, Vec<u8>)>) {
    server(|url| {
        let mut responses = vec![reply(200, &index(url)), catalog(url, 0)];
        responses.extend(replies(url));
        responses
    })
}

fn changes() -> Vec<u8> {
    // 同一 ID 多次变更只查一次；读页期间新追加的 other 留到下一轮。
    reply(
        200,
        r#"{"commitTimeStamp":"2026-12-18T00:00:02Z","count":5,"items":[
        {"nuget:id":"other","commitTimeStamp":"2026-12-18T00:00:00Z"},
        {"nuget:id":"probe","commitTimeStamp":"2026-12-18T00:00:00.098916Z"},
        {"nuget:id":"spare","commitTimeStamp":"2026-12-18T00:00:00.5Z"},
        {"nuget:id":"Probe","commitTimeStamp":"2026-12-18T00:00:01Z"},
        {"nuget:id":"other","commitTimeStamp":"2026-12-18T00:00:02Z"}]}"#,
    )
}

fn seed_cache<'a>(urls: &[&str], packages: impl IntoIterator<Item = &'a Vec<u8>>) -> Result<()> {
    let cache = managed::root()?.with_file_name("store-cache");
    fs::create_dir_all(&cache)?;
    let mut entries = vec![];
    for bytes in packages {
        entries.push(json!({"token":package::verify_package(bytes)?.token}));
    }
    let data = serde_json::to_vec(&entries)?;
    for url in urls {
        fs::write(
            cache.join(package::sha256(feed::normalize(url)?.as_bytes())),
            &data,
        )?;
    }
    Ok(())
}

#[test]
fn first_install_accepts_any_author_and_respects_uninstall_markers() -> Result<()> {
    let Some(app) = isolated_installation()? else {
        return Ok(());
    };
    let root = managed::root()?;
    fs::write(
        app.join("config.toml"),
        "[plugins.sample-two]\nenabled=false\npriority=42\n",
    )?;
    let (_, writers) = connect(PluginRouter::default())?;
    let startup = || release::startup(&root, &app, &writers.config);
    fs::write(app.join("plugins/unused-0.1.0.island"), "ignored")?;
    fs::write(app.join("manifest.json"), r#"{"sha256":{}}"#)?;
    startup()?;
    assert!(managed::scan(&root)?.is_empty());
    let mut hashes = BTreeMap::new();
    for (id, seed) in [("sample-one", 4), ("sample-two", 5)] {
        let file = format!("{id}-0.1.0.island");
        let bytes = package_at(&app, id, "0.1.0", seed, "")?;
        fs::write(app.join("plugins").join(&file), &bytes)?;
        hashes.insert(format!("plugins/{file}"), package::sha256(&bytes));
    }
    fs::write(
        app.join("manifest.json"),
        serde_json::to_vec(&json!({"sha256":hashes}))?,
    )?;
    startup()?;
    let values = writers.config.overrides()?;
    let plugin = &values["plugins"]["sample-two"];
    assert!(plugin.get("enabled").is_none());
    assert_eq!(plugin["priority"].as_integer(), Some(42));
    let records = managed::scan(&root)?;
    assert_eq!(records.len(), 2);
    assert_ne!(
        records[0].current.as_ref().unwrap().key,
        records[1].current.as_ref().unwrap().key
    );
    for record in &records {
        let bundled = Candidate::saved(record.current.as_ref().unwrap())?;
        assert_eq!(bundled.package.release.id, record.id);
    }
    assert!(managed::uninstall(&root, "sample-one")?.is_some());
    // 再次启动时既不能复装已卸载的 ID，也不能重置另一个插件的停用选择。
    writers
        .config
        .submit(vec![crate::config_writer::ConfigEdit::new(
            &["plugins", "sample-two", "enabled"],
            None,
            Some(&false.into()),
        )])?;
    startup()?;
    assert_eq!(
        writers.config.overrides()?["plugins"]["sample-two"]["enabled"].as_bool(),
        Some(false)
    );
    let records = managed::scan(&root)?;
    let removed = records.iter().find(|r| r.id == "sample-one").unwrap();
    assert!(removed.current.is_none());
    let other = Candidate::local(&package_at(&app, "sample-one", "1.0.0", 1, "")?, "本地包")?;
    assert_eq!(other.item(Some(removed)).status, Status::Install);
    Ok(())
}

#[test]
fn versions_across_sources_use_only_the_chosen_download_count_and_publish_time() -> Result<()> {
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let make = |name: &str, v: &str, seed, downloads| -> Result<_> {
        let body = if name == "d" { "-- different" } else { "" };
        let p = package::verify_package(&package_at(&dir, "sample", v, seed, body)?)?;
        Candidate::new(
            p,
            Source {
                name: name.into(),
                url: name.into(),
                enabled: true,
            },
            Some(downloads),
        )
    };
    let a = make("a", "1.2.0", 1, 8)?;
    let mirror = make("b", "1.2.0", 1, 45)?;
    let newer = make("c", "1.10.0", 2, 12)?;
    let mut conflict = make("d", "1.10.0", 3, 200)?;
    conflict.published = Some("2026-10-20T04:15:00Z".into());
    // 两个来源可以同名，选择必须依据 URL 并绑定到对应票据。
    conflict.source.name.clone_from(&newer.source.name);
    let choose =
        |list: Vec<&Candidate>, url| select(list.into_iter(), None, url, |_| true).unwrap().1;
    let same = choose(vec![&a, &mirror], None);
    assert_eq!(
        (same.status, same.sources.len(), same.downloads),
        (Status::Install, 2, Some(8))
    );
    assert_eq!(choose(vec![&a, &newer], None).ticket, newer.ticket);
    assert_eq!(
        choose(vec![&newer, &conflict], None).status,
        Status::Conflict
    );
    let chosen = choose(vec![&newer, &conflict], Some("d"));
    assert_eq!(chosen.selected_url.as_deref(), Some("d"));
    assert_eq!(chosen.ticket, conflict.ticket);
    assert_eq!(chosen.published, conflict.published);
    assert_eq!(choose(vec![&newer, &conflict], Some("c")).published, None);
    assert_ne!(chosen.size, newer.package.release.size);
    assert_eq!(chosen.size, conflict.package.release.size);
    assert_eq!(
        (chosen.source.as_str(), chosen.status, chosen.downloads),
        ("c", Status::Install, Some(200))
    );
    assert_ne!(a.ticket, mirror.ticket);
    let old = package_at(&dir, "sample", "1.2.0", 1, "")?;
    a.install(&managed::root()?, &old, Mode::Manual)?;
    let records = managed::scan(&managed::root()?)?;
    assert_eq!(newer.item(records.first()).status, Status::Update);
    assert!(
        newer
            .install(
                &managed::root()?,
                &old,
                Mode::Update(records[0].current.as_ref().unwrap())
            )
            .is_err()
    );
    assert_eq!(managed::scan(&managed::root()?)?, records);
    Ok(())
}

#[test]
fn missing_config_and_an_explicit_empty_list_are_distinct() -> Result<()> {
    let defaults = source::configured(None)?;
    assert_eq!(defaults[0].url, "https://island.nodelane.net/v3/index.json");
    assert!(source::configured(Some(&toml::Value::Array(Vec::new())))?.is_empty());
    let config = "plugin_sources=[{name='A', url='https://example.org'}, {name='B', url='https://EXAMPLE.org/v3/index.json'}]".parse::<toml::Table>()?;
    assert!(source::configured(config.get("plugin_sources")).is_err());
    Ok(())
}

#[test]
fn cached_and_local_candidates_share_compatibility_and_signature_checks() -> Result<()> {
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let source = source::configured(None)?.remove(0);
    let mut entries = Vec::new();
    for (api, reason) in [("2", "API 2"), ("1\n@min_host 99.0.0", "99.0.0")] {
        let path = dir.join("future.lua");
        fs::write(
            &path,
            format!(
                "--[[\n==IslandPlugin==\n@id future\n@version 2.0.0\n@name Future\n@api {api}\n==/IslandPlugin==\n]]\nerror('不可执行')"
            ),
        )?;
        let bytes = package::pack(&path, &[7; 32], |_| unreachable!())?;
        let local = Candidate::local(&bytes, "本地包")?;
        let item = local.item(None);
        assert_eq!(item.status, Status::Incompatible);
        assert!(item.error.unwrap().contains(reason));
        assert!(
            local
                .install(&managed::root()?, &bytes, Mode::Manual)
                .is_err()
        );
        entries.push(json!({"token":local.package.token,"downloads":109}));
    }
    assert!(managed::scan(&managed::root()?)?.is_empty());
    entries.push(json!({"token":"bad.signature","downloads":900}));
    fs::write(
        dir.join(package::sha256(source.url.as_bytes())),
        serde_json::to_vec(&entries)?,
    )?;
    let cache = Origin::new(&dir, &source);
    assert_eq!(cache.items["future"].len(), 2);
    let (_, item) = select(cache.items["future"].iter(), None, None, |_| false).unwrap();
    assert_eq!(
        (item.status, item.downloads),
        (Status::Incompatible, Some(109))
    );
    Ok(())
}

fn send(store: &Service, action: Action) -> Result<Arc<Catalog>> {
    store.send(action)?;
    barrier(store)
}

// 用队列回执等在途任务完成，不进入升级交接状态。
fn barrier(store: &Service) -> Result<Arc<Catalog>> {
    let (done, wait) = mpsc::channel();
    store.tx.send(Request::Drained(done)).unwrap();
    wait.recv_timeout(Duration::from_secs(5))?;
    Ok(store.snapshot())
}

fn normal_start(
    routes: &PluginRouter,
    config: &Arc<ConfigWriter>,
    supervisor: &Supervisor,
) -> Result<(Service, mpsc::Receiver<Input>)> {
    let (tx, rx) = mpsc::channel();
    let send = move |input| tx.send(input).is_ok();
    Ok((
        Service::start(routes, config, supervisor, Ok(()), true, send)?,
        rx,
    ))
}

fn install_probe(dir: &Path, root: &Path) -> Result<Vec<u8>> {
    let old = package_at(dir, "probe", "0.0.9", 1, "island.activity {priority=17}")?;
    Candidate::local(&old, "QA")?.install(root, &old, Mode::Initial)?;
    package_at(dir, "probe", "0.1.0", 2, "island.activity {priority=80}")
}

const PNG: &[u8] = include_bytes!("../../../update.png");

fn probe_with_images(dir: &Path, root: &Path) -> Result<Vec<u8>> {
    install_probe(dir, root)?;
    let store = dir.join("probe.store");
    fs::create_dir(&store)?;
    fs::write(store.join("icon.png"), PNG)?;
    fs::write(store.join("release-notes.md"), "支持**离线**查看")?;
    fs::write(
        store.join("screenshots.json"),
        r#"[{"url":"https://example.org/a.png","alt":"a"},{"url":"https://example.org/b.png","alt":"b"}]"#,
    )?;
    Ok(package::pack(&dir.join("probe.lua"), &[2; 32], |_| {
        Ok(PNG.to_vec())
    })?)
}

fn installed_probe(root: &Path) -> Result<managed::Release> {
    let mut records = managed::scan(root)?;
    assert_eq!(records.len(), 1);
    records[0].current.take().context("缺少生效版本")
}

fn qa_source(url: &str) -> String {
    format!("plugin_sources=[{{name='QA',url='{url}'}}]")
}

fn wait_for(store: &Service, ready: impl Fn(&Catalog) -> bool) -> Arc<Catalog> {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let view = store.snapshot();
        if !view.busy && ready(&view) {
            return view;
        }
        assert!(Instant::now() < end, "商店快照未及时返回");
        thread::yield_now();
    }
}

fn search_snapshot(store: &Service) -> Arc<Catalog> {
    let view = wait_for(store, |_| true);
    assert!(view.checking, "搜索不应等待更新检查");
    view
}

#[test]
fn uninstall_reports_storage_failure_after_removing_the_package() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let root = managed::root()?;
    let bytes = package_at(
        &dir,
        "probe",
        "1.0.0",
        1,
        "island.storage.set('key', 1); island.activity {priority=17}",
    )?;
    Candidate::local(&bytes, "QA")?.install(&root, &bytes, Mode::Initial)?;
    let (tx, rx) = mpsc::channel();
    let rt = start_runtime(move |input| tx.send(input).is_ok())?;
    while !matches!(
        rx.recv_timeout(Duration::from_secs(5))?,
        Input::Command(HostCommand::Upsert(_))
    ) {}
    let key = rt.routes.plugin_spec("probe").unwrap().notification_key();
    let db = root.with_file_name("storage").join(key).join("data.db");
    let lock = fs::File::options().read(true).share_mode(3).open(&db)?;
    let result = send(
        &rt.store,
        Action::Uninstall {
            id: "probe".into(),
            clear_storage: true,
        },
    )?;
    assert!(!result.managed.contains("probe"));
    assert!(
        result
            .error
            .as_deref()
            .is_some_and(|e| e.contains("插件已卸载，但未能清除插件数据"))
    );
    drop(lock);
    rt.supervisor.shutdown()?;
    assert!(db.is_file());
    Ok(())
}

#[test]
fn discovery_batches_uncached_manifests_and_keeps_search_order() -> Result<()> {
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let (base, next) = gated_source(7)?;
    fs::write(dir.join("config.toml"), qa_source(&base))?;
    let rt = start_runtime(|_| true)?;
    rt.store
        .send(Action::Discover(String::new(), None, Sort::default()))?;
    next()?.1.write_all(&reply(200, &index(&base)))?;
    let hits =
        r#"{"totalHits":2,"data":[{"id":"b","version":"2.0.0"},{"id":"a","version":"2.0.0"}]}"#;
    next()?.1.write_all(&reply(200, hits))?;
    for _ in 0..2 {
        let versions = r#"{"items":[{"items":[{"catalogEntry":{"version":"1.0.0","listed":true}},{"catalogEntry":{"version":"2.0.0","listed":true}}]}]}"#;
        next()?.1.write_all(&reply(200, versions))?;
    }
    // 两份清单必须都已请求；b 的新版签名无效，只给它补查旧版。
    let pending = [next()?, next()?];
    let xml = |id, v| -> Result<_> {
        let bytes = package_at(&dir, id, v, 1, "")?;
        Ok(reply(200, &manifest(&package::verify_package(&bytes)?)))
    };
    for (path, mut stream) in pending.into_iter().rev() {
        match path.as_str() {
            "/v3/flatcontainer/a/2.0.0/a.nuspec" => stream.write_all(&xml("a", "2.0.0")?)?,
            "/v3/flatcontainer/b/2.0.0/b.nuspec" => stream.write_all(&reply(200, "invalid"))?,
            _ => panic!("意外请求：{path}"),
        }
    }
    let (path, mut stream) = next()?;
    assert_eq!(path, "/v3/flatcontainer/b/1.0.0/b.nuspec");
    stream.write_all(&xml("b", "1.0.0")?)?;
    let view = barrier(&rt.store)?;
    let items = view
        .items
        .iter()
        .map(|i| (i.id.as_str(), i.version.as_str()));
    assert!(items.eq([("b", "1.0.0"), ("a", "2.0.0")]));
    assert!(view.items.iter().all(|item| item.screenshots.is_empty()));
    // 回退到旧版时，不能把未通过验签的新版列作历史。
    let fallback = send(&rt.store, Action::Detail("b".into()))?;
    assert!(!fallback.detail.as_ref().unwrap().more_history);
    rt.supervisor.shutdown()?;
    Ok(())
}

#[test]
fn offline_sort_uses_instants_and_keeps_missing_stats_last() -> Result<()> {
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let mut origin = Origin::default();
    for (id, published, downloads) in [
        ("a", "2024-03-01T00:01:00+08:00", Some(4)),
        ("b", "2024-02-29T16:01:00.1Z", None),
        ("c", "无效", Some(2)),
    ] {
        let mut c = Candidate::local(&package_at(&dir, id, "1.0.0", 1, "")?, "QA")?;
        c.published = Some(published.into());
        c.downloads = downloads;
        origin.items.insert(id.into(), vec![c]);
    }
    for (sort, expected) in [
        (Sort::Recent, ["b", "a", "c"]),
        (Sort::Downloads, ["a", "c", "b"]),
    ] {
        origin.search = Default::default();
        // 空地址直接走离线缓存。
        origin.discover(&Source::default(), "", sort, || true);
        assert_eq!(origin.search.page, expected);
    }
    Ok(())
}

#[test]
fn history_verifies_each_version_and_cancels_on_close() -> Result<()> {
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let (base, next) = gated_source(10)?;
    fs::write(dir.join("config.toml"), qa_source(&base))?;
    fs::create_dir(dir.join("probe.store"))?;
    let xml = |version: &str| -> Result<_> {
        let bytes = package_at(&dir, "probe", version, 1, "")?;
        Ok(reply(200, &manifest(&package::verify_package(&bytes)?)))
    };
    let rt = start_runtime(|_| true)?;
    rt.store
        .send(Action::Discover(String::new(), None, Sort::Recent))?;
    next()?.1.write_all(&reply(200, &index(&base)))?;
    next()?.1.write_all(&reply(
        200,
        r#"{"totalHits":1,"data":[{"id":"probe","version":"1.0.11"}]}"#,
    ))?;
    let entries = [1, 2, 3, 4, 5, 6, 10, 11]
        .map(|n| json!({"catalogEntry":{"version":format!("1.0.{n}"),"listed":n != 6}}));
    next()?.1.write_all(&reply(
        200,
        &json!({"items":[{"items":entries}]}).to_string(),
    ))?;
    let notes = dir.join("probe.store/release-notes.md");
    fs::write(&notes, "本次更新")?;
    next()?.1.write_all(&xml("1.0.11")?)?;
    let snapshot = send(&rt.store, Action::Detail("probe".into()))?;
    let detail = snapshot.detail.as_ref().unwrap();
    assert_eq!(detail.release_notes.as_deref(), Some("本次更新"));
    assert!(detail.history.is_empty() && detail.more_history);
    let load = Action::History(detail.ticket.clone());
    rt.store.send(load.clone())?;
    // 五份清单并发读取，单个身份不符不影响其他版本。
    let requests = (0..5).map(|_| next()).collect::<Result<Vec<_>>>()?;
    fs::write(&notes, "- 旧版")?;
    for (path, mut stream) in requests.into_iter().rev() {
        let version = path.split('/').nth(4).unwrap();
        stream.write_all(&xml(if version == "1.0.5" { "1.0.9" } else { version })?)?;
    }
    let page = barrier(&rt.store)?;
    let item = page.detail.as_ref().unwrap();
    assert!(item.more_history && item.history.len() == 5);
    assert_eq!(item.history[0].version, "1.0.10");
    assert_eq!(item.history[0].notes, Ok(Some("• 旧版".into())));
    assert!(item.history[1].notes.is_err());
    // 第二页仅剩一版；源一直不回包时，关闭详情也必须及时释放请求槽。
    rt.store.send(load)?;
    let (path, _stalled) = next()?;
    assert_eq!(path, "/v3/flatcontainer/probe/1.0.1/probe.nuspec");
    let closed = send(&rt.store, Action::CloseDetail)?;
    assert!(closed.detail.is_none() && closed.error.is_none() && !closed.busy);
    rt.supervisor.shutdown()?;
    Ok(())
}

#[test]
fn discovery_returns_before_startup_catalog_and_survives_its_completion() -> Result<()> {
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let update = probe_with_images(&dir, &managed::root()?)?;
    let (base, next) = gated_source(10)?;
    seed_cache(&[&base], [&update])?;
    fs::write(dir.join("config.toml"), qa_source(&base))?;
    let (routes, writers) = connect(PluginRouter::default())?;
    let supervisor = Supervisor::installed(routes.clone(), |_| true)?;
    let (store, alerts) = normal_start(&routes, &writers.config, &supervisor)?;
    let service = reply(200, &index(&base));
    next()?.1.write_all(&service)?;
    let (path, mut stalled) = next()?;
    assert_eq!(path, "/v3/catalog/index.json");
    store.send(Action::Discover(String::new(), None, Sort::default()))?;
    let (mut path, mut search) = next()?;
    if path == "/v3/index.json" {
        search.write_all(&service)?;
        (path, search) = next()?;
    }
    assert_eq!(path, "/v3/search?q=island&skip=0&take=20&sort=recent");
    let hits = r#"{"totalHits":2,"data":[{"id":"probe","version":"0.1.0","totalDownloads":42}]}"#;
    search.write_all(&reply(200, hits))?;
    let cover = format!("{base}/cover.png");
    next()?.1.write_all(&registration_entry(json!({
        "version":"0.1.0","listed":true,"screenshotUrls":[cover]
    })))?;
    let first = search_snapshot(&store);
    assert!(first.more && first.items[0].downloads == Some(42));
    let [shot] = first.items[0].screenshots.as_slice() else {
        panic!("发现列表只传首张截图")
    };
    assert_eq!(shot.alt, "a");
    assert_eq!(shot.image.url.as_ref(), Some(&cover));
    assert_eq!(shot.image.sha256, package::sha256(PNG));
    assert!(first.show_screenshots);
    store.send(Action::ShowScreenshots(false))?;
    let hidden = search_snapshot(&store);
    assert!(!hidden.show_screenshots && hidden.items[0].screenshots.is_empty());
    assert_eq!(
        writers.config.overrides()?[SHOW_SCREENSHOTS].as_bool(),
        Some(false)
    );
    assert!(alerts.try_recv().is_err());
    let drain = store.drained()?;
    assert!(matches!(
        drain.ready.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    stalled.write_all(&catalog(&base, 0))?;
    next()?.1.write_all(&registration("0.1.0"))?;
    drain.ready.recv_timeout(Duration::from_secs(5))?;
    let view = store.snapshot();
    assert_eq!(view.update_count, 1);
    assert_eq!(view.items[0].ticket, first.items[0].ticket);
    assert_eq!(view.items[0].downloads, Some(42));
    assert!(!view.checking && view.more && alerts.try_recv().is_ok());
    drop(drain);
    let detail = send(&store, Action::Detail("probe".into()))?;
    assert_eq!(detail.detail.as_ref().unwrap().screenshots.len(), 2);
    let restored = send(&store, Action::ShowScreenshots(true))?;
    assert!(restored.show_screenshots && restored.items[0].screenshots.len() == 1);
    assert!(!writers.config.overrides()?.contains_key(SHOW_SCREENSHOTS));

    // 已发出的注册页迟于新搜索返回，不能让已下架的版本重新获得在线确认。
    store.send(Action::Refresh)?;
    next()?.1.write_all(&catalog(&base, 1))?;
    let (path, mut old) = next()?;
    assert!(path.contains("/registration/"));
    store.send(Action::Discover(String::new(), None, Sort::default()))?;
    next()?.1.write_all(&reply(200, hits))?;
    next()?.1.write_all(&reply(404, ""))?;
    assert!(search_snapshot(&store).items.is_empty());
    old.write_all(&registration("0.1.0"))?;
    let view = barrier(&store)?;
    assert!(view.items.is_empty() && view.updates.is_empty());
    assert!(
        Origin::new(
            &managed::root()?.with_file_name("store-cache"),
            &view.sources[0]
        )
        .items
        .is_empty()
    );
    drop(store);
    supervisor.shutdown()?;
    Ok(())
}

#[test]
fn search_failure_cannot_hide_a_startup_conflict_and_authorize_another_source() -> Result<()> {
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let root = managed::root()?;
    let other = install_probe(&dir, &root)?;
    let same_key = package_at(&dir, "probe", "0.1.0", 1, "")?;
    let (a, requests) = online(|_| vec![registration("0.1.0"), reply(503, "")]);
    let (b, next) = gated_source(8)?;
    // sample 两源同签，A 搜索失败只能读缓存，检查结束后仍应选在线的 B。
    let sample = package_at(&dir, "sample", "1.0.0", 1, "")?;
    seed_cache(&[&a], [&same_key, &sample])?;
    seed_cache(&[&b], [&sample])?;
    fs::write(
        dir.join("config.toml"),
        format!("plugin_sources=[{{name='A',url='{a}'}},{{name='B',url='{b}'}}]"),
    )?;
    let (routes, writers) = connect(PluginRouter::default())?;
    let supervisor = Supervisor::installed(routes.clone(), |_| true)?;
    let (store, alerts) = normal_start(&routes, &writers.config, &supervisor)?;
    let index = reply(200, &index(&b));
    next()?.1.write_all(&index)?;
    next()?.1.write_all(&catalog(&b, 0))?;
    next()?.1.write_all(&registration("0.1.0"))?;
    let (path, mut manifest_request) = next()?;
    assert!(path.ends_with(".nuspec"));
    for _ in 0..3 {
        requests.recv_timeout(Duration::from_secs(5))?;
    }
    store.send(Action::Discover(String::new(), None, Sort::default()))?;
    next()?.1.write_all(&index)?;
    next()?.1.write_all(&reply(
        200,
        r#"{"totalHits":2,"data":[{"id":"probe","version":"0.1.0"},{"id":"sample","version":"1.0.0"}]}"#,
    ))?;
    for _ in 0..2 {
        let (path, mut request) = next()?;
        request.write_all(&if path.contains("/sample/") {
            registration("1.0.0")
        } else {
            reply(503, "")
        })?;
    }
    let first = search_snapshot(&store);
    assert_eq!(first.search_errors.len(), 2);
    assert_eq!(
        first
            .items
            .iter()
            .find(|i| i.id == "sample")
            .unwrap()
            .source,
        "B"
    );
    manifest_request.write_all(&reply(200, &manifest(&package::verify_package(&other)?)))?;
    let view = barrier(&store)?;
    assert_eq!(
        view.items.iter().find(|i| i.id == "sample").unwrap().source,
        "B"
    );
    assert_eq!(view.updates.len(), 1);
    assert!(view.updates[0].error.is_none() && alerts.try_recv().is_err());
    assert_eq!(requests.try_iter().count(), 1);
    assert_eq!(installed_probe(&root)?.version, "0.0.9");
    drop(store);
    supervisor.shutdown()?;
    Ok(())
}

#[test]
fn search_and_paging_bypass_auto_download_and_manual_check() -> Result<()> {
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let root = managed::root()?;
    let old = package_at(&dir, "probe", "1.0.0", 1, "")?;
    Candidate::local(&old, "QA")?.install(&root, &old, Mode::Initial)?;
    let new = package_at(&dir, "probe", "2.0.0", 1, "")?;
    let (base, next) = gated_source(8)?;
    seed_cache(&[&base], [&new])?;
    fs::write(dir.join("config.toml"), qa_source(&base))?;
    let (routes, writers) = connect(PluginRouter::default())?;
    let supervisor = Supervisor::installed(routes.clone(), |_| true)?;
    let (store, alerts) = normal_start(&routes, &writers.config, &supervisor)?;
    next()?.1.write_all(&reply(200, &index(&base)))?;
    next()?.1.write_all(&catalog(&base, 0))?;
    next()?.1.write_all(&registration("2.0.0"))?;
    let (path, mut download) = next()?;
    assert!(path.ends_with(".nupkg"));
    store.send(Action::Discover(String::new(), None, Sort::Downloads))?;
    let hits = r#"{"totalHits":2,"data":[{"id":"probe","version":"2.0.0"}]}"#;
    let (path, mut first_page) = next()?;
    assert!(path.ends_with("&sort=downloads"));
    first_page.write_all(&reply(200, hits))?;
    next()?.1.write_all(&registration("2.0.0"))?;
    let first = wait_for(&store, |_| true);
    assert!(first.more && !first.checking && first.installing.contains_key("probe"));
    assert_eq!(first.items[0].installed.as_deref(), Some("1.0.0"));
    // 不相关的导入错误不能吞掉启动更新提醒。
    store.send(Action::Import(vec![dir.join("missing.island")]))?;
    assert!(wait_for(&store, |_| true).error.is_some());
    // 下载期间另一安装已生效；即使同签且仍可升级，也不能替换用户刚选的版本。
    let other = package_at(&dir, "probe", "1.1.0", 1, "")?;
    Candidate::local(&other, "QA")?.install(
        &root,
        &other,
        Mode::Update(&installed_probe(&root)?),
    )?;
    download.write_all(&reply(200, &new))?;
    let view = barrier(&store)?;
    assert_eq!(view.items[0].installed.as_deref(), Some("1.1.0"));
    assert!(view.items[0].error.is_some() && alerts.try_recv().is_ok());

    store.send(Action::RefreshAll)?;
    let (path, mut check) = next()?;
    assert_eq!(path, "/v3/catalog/index.json");
    store.send(Action::More)?;
    let (path, mut page) = next()?;
    assert_eq!(path, "/v3/search?q=island&skip=1&take=20&sort=downloads");
    page.write_all(&reply(200, r#"{"totalHits":1,"data":[]}"#))?;
    let more = search_snapshot(&store);
    assert!(!more.more && more.items.len() == 1);
    check.write_all(&reply(503, ""))?;
    let view = barrier(&store)?;
    assert!(!view.checking && view.search_errors.is_empty());
    assert_eq!(view.source_errors.len(), 1);
    drop(store);
    supervisor.shutdown()?;
    Ok(())
}

#[test]
fn cold_import_is_offline_and_clears_invalid_preview() -> Result<()> {
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let server = TcpListener::bind("127.0.0.1:0")?;
    server.set_nonblocking(true)?;
    let base = format!("http://{}", server.local_addr()?);
    fs::write(dir.join("config.toml"), qa_source(&base))?;
    let root = managed::root()?;
    let path = dir.join("本地 更新.island");
    let bytes = probe_with_images(&dir, &root)?;
    fs::write(&path, &bytes)?;
    seed_cache(&[&base], [&bytes])?;
    let (routes, writers) = connect(PluginRouter::default())?;
    let supervisor = Supervisor::installed(routes.clone(), |_| true)?;
    let store = Service::start(&routes, &writers.config, &supervisor, Ok(()), false, |_| {
        panic!("冷导入不应提醒")
    })?;
    let view = send(&store, Action::Import(vec![path.clone()]))?;
    let item = view.detail.as_ref().unwrap();
    assert_eq!(item.status, Status::Update);
    assert_eq!(item.release_notes.as_deref(), Some("支持离线查看"));
    assert!(!item.more_history);
    let icon = item.image.as_ref().unwrap();
    assert!(item.screenshots.is_empty() && icon.url.is_none());
    assert_eq!(icon.local.as_deref(), Some(PNG));
    fs::write(&path, "invalid")?;
    let invalid = send(&store, Action::Import(vec![path]))?;
    assert!(invalid.detail.is_none() && invalid.error.is_some());
    assert_eq!(installed_probe(&root)?.version, "0.0.9");
    // 冷启动从离线清单恢复的详情只能按摘要查缓存。
    let offline = send(&store, Action::Detail("probe".into()))?;
    let item = offline.detail.as_ref().unwrap();
    assert!(item.image.as_ref().unwrap().url.is_none());
    assert!(item.screenshots[0].image.url.is_none());

    assert_eq!(
        server.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    drop(store);
    supervisor.shutdown()?;
    Ok(())
}

#[test]
fn local_batch_previews_and_rechecks_each_file_before_install() -> Result<()> {
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let root = managed::root()?;
    let file = |name: &str, bytes: &[u8]| -> Result<_> {
        let path = dir.join(format!("{name}.island"));
        fs::write(&path, bytes)?;
        Ok(path)
    };
    let probe = |version, seed| package_at(&dir, "probe", version, seed, "");
    let mut update = install_probe(&dir, &root)?;
    let old = probe("0.0.10", 1)?;
    let new = package_at(&dir, "new", "1.0.0", 1, "")?;
    // 两个旧版冲突，最高版本不兼容。兼容更新仍应留在旧版首次出现的位置。
    let batch = Action::Import(vec![
        file("新装", &new)?,
        file("旧版", &old)?,
        file("损坏", b"invalid")?,
        file("副本", &new)?,
        dir.join("缺失.island"),
        file("旧版异签", &probe("0.0.10", 2)?)?,
        file("更新", &update)?,
        file("新版", &probe("0.2.0\n@min_host 99.0.0", 1)?)?,
    ]);
    let rt = start_runtime(|_| true)?;
    let store = &rt.store;
    let confirm = |items: &[&Item]| {
        let tickets = items.iter().map(|item| item.ticket.clone()).collect();
        send(store, Action::InstallLocal(tickets))
    };
    let preview = send(store, batch.clone())?;
    assert!(preview.detail.is_none() && preview.error.is_none());
    let [a, b, bad, missing] = preview.imports.as_slice() else {
        panic!("相同票据只应预览一次")
    };
    assert_eq!((a.status, b.status), (Status::Install, Status::Update));
    assert_eq!(a.source, "新装.island");
    assert_eq!(b.source, "更新.island");
    for (item, name) in [(bad, "损坏.island"), (missing, "缺失.island")] {
        assert_eq!(item.name, name);
        assert_eq!(item.source, name);
        assert!(item.ticket.is_empty() && item.status == Status::Incompatible);
        assert!(!item.error.as_ref().unwrap().contains(dir.to_str().unwrap()));
    }

    // 先同步另一份仍可升级的安装记录，也不能沿用原确认。
    let current = installed_probe(&root)?;
    assert_eq!(current.version, "0.0.9");
    Candidate::local(&old, "QA")?.install(&root, &old, Mode::Update(&current))?;
    store.sync();
    let changed = confirm(&[b])?;
    assert_eq!(installed_probe(&root)?.version, "0.0.10");
    assert!(changed.imports[1].ticket.is_empty() && changed.imports[1].error.is_some());
    assert_eq!(
        changed.install_results[&b.ticket],
        Err(format!("{}：{IMPORT_CHANGED}", b.name))
    );

    // 新装包换成同 ID 同版本的异签包；更新包只给外层 ZIP 加一字节注释。
    let preview = send(store, batch)?;
    let (a, b) = (&preview.imports[0], &preview.imports[1]);
    file("新装", &package_at(&dir, "new", "1.0.0", 2, "")?)?;
    update.splice(update.len() - 2.., [1, 0, b'!']);
    file("更新", &update)?;
    let done = confirm(&[a, b, b])?;
    assert!(done.error.is_none());
    let error = done.install_results[&a.ticket].as_ref().unwrap_err();
    assert!(error.starts_with(&format!("{}：", a.name)));
    assert!(error.contains("签名清单不符"));
    assert_eq!(done.imports[0].error.as_ref(), Some(error));
    assert_eq!(done.install_results[&b.ticket], Ok(()));
    assert_eq!(done.imports[1].status, Status::Installed);
    assert_eq!(installed_probe(&root)?.version, "0.1.0");

    // 关闭后换路径重开同一清单，旧票据既不能带来旧错误，也不能确认新预览。
    let closed = send(store, Action::CloseDetail)?;
    assert!(closed.imports.is_empty());
    assert_eq!(closed.install_results, done.install_results);
    let update = file("更新", &probe("0.2.0", 1)?)?;
    let batch = Action::Import(vec![update, dir.join("副本.island")]);
    let reopened = send(store, batch.clone())?;
    let (next, retry) = (&reopened.imports[0], &reopened.imports[1]);
    assert_ne!(retry.ticket, a.ticket);
    assert!(retry.error.is_none() && reopened.install_results.is_empty());
    let stale = confirm(&[a, b])?;
    assert!(stale.error.is_some() && !stale.managed.contains("new"));

    // 临时丢失的文件可用原票据重试；同批已卸载的插件不能转成新装。
    fs::remove_file(dir.join("副本.island"))?;
    let failed = confirm(&[retry])?;
    assert!(failed.install_results[&retry.ticket].is_err());
    assert_eq!(failed.imports[1].ticket, retry.ticket);
    file("副本", &new)?;
    send(
        store,
        Action::Uninstall {
            id: "probe".into(),
            clear_storage: false,
        },
    )?;
    let retried = confirm(&[next, retry])?;
    assert!(retried.install_results[&next.ticket].is_err() && !retried.managed.contains("probe"));
    assert!(retried.imports[0].ticket.is_empty() && retried.imports[0].error.is_some());
    assert_eq!(retried.install_results[&retry.ticket], Ok(()));
    assert!(retried.imports[1].error.is_none() && retried.managed.contains("new"));

    // 预览后将插件配置表改成布尔值，启用设置会在安装记录生效后写入失败。
    send(
        store,
        Action::Uninstall {
            id: "new".into(),
            clear_storage: false,
        },
    )?;
    let preview = send(store, batch)?;
    let (item, missing) = (&preview.imports[0], &preview.imports[1]);
    fs::remove_file(dir.join("副本.island"))?;
    fs::write(dir.join("config.toml"), "[plugins]\nprobe = false")?;
    let saved = confirm(&[item, missing])?;
    let error = saved.install_results[&item.ticket].as_ref().unwrap_err();
    assert!(saved.managed.contains(&item.id) && error.contains("启用设置写入失败"));
    assert_eq!(saved.imports[0].error.as_ref(), Some(error));
    assert_eq!(saved.imports[0].status, Status::Installed);
    assert!(saved.install_results[&missing.ticket].is_err());

    // 同清单由外部安装，不能沿用缺失文件的回执；重放已安装项也不能覆盖启用错误。
    Candidate::local(&new, "QA")?.install(&root, &new, Mode::Manual)?;
    store.sync();
    let replay = confirm(&[item])?;
    assert_eq!(replay.imports[1].error.as_deref(), Some(IMPORT_CHANGED));
    assert!(replay.imports[1].ticket.is_empty() && replay.error.is_none());
    assert_eq!(replay.install_results[&item.ticket].as_ref(), Err(error));
    assert_eq!(replay.imports[0].error.as_ref(), Some(error));
    rt.supervisor.shutdown()?;
    Ok(())
}

#[test]
fn startup_updates_continue_after_failure_and_leave_changed_keys_and_stale_cache() -> Result<()> {
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let root = managed::root()?;
    let mut packages = BTreeMap::new();
    for id in ["a", "b", "c", "d", "e", "f", "g"] {
        let seed = if id == "c" { 2 } else { 1 };
        let old = package_at(&dir, id, "1.0.0", 1, "")?;
        Candidate::local(&old, "QA")?.install(&root, &old, Mode::Initial)?;
        packages.insert(id, package_at(&dir, id, "2.0.0", seed, "")?);
    }
    let (base, next) = gated_source(14)?;
    // 同清单的首选镜像只有离线缓存，不能挡住在线源，也不能替换成其他签名。
    let (offline, checks) = server(|_| vec![reply(503, "")]);
    seed_cache(&[&base, &offline], packages.values())?;
    let notified = root.with_file_name("store-cache").join("notified.json");
    let previous = r#"{"e":[2,0,0]}"#;
    fs::write(&notified, previous)?;
    let config = dir.join("config.toml");
    fs::write(
        &config,
        format!(
            "plugin_sources=[{{name='旧镜像',url='{offline}'}},{{name='QA',url='{base}'}}]\n[plugins.b]\nenabled=false\n"
        ),
    )?;
    let (routes, writers) = connect(PluginRouter::default())?;
    let saved = || -> Result<_> { Ok(fs::read_to_string(&config)?.parse::<toml::Table>()?) };
    let supervisor = Supervisor::installed(routes.clone(), |_| true)?;
    let (store, rx) = normal_start(&routes, &writers.config, &supervisor)?;
    next()?.1.write_all(&reply(200, &index(&base)))?;
    let mut check = next()?.1;
    // e 在检查时关闭，f 在下载时关闭，g 在等下载位时关闭。
    let toggle = |id: &str, enabled| Action::PluginAutoUpdate(id.into(), enabled);
    store.send(toggle("e", false))?;
    assert!(search_snapshot(&store).auto_update_excluded.contains("e"));
    check.write_all(&catalog(&base, 0))?;
    for _ in 0..packages.len() {
        let (path, mut stream) = next()?;
        stream.write_all(&if path.contains("/d/") {
            reply(503, "")
        } else {
            registration("2.0.0")
        })?;
    }
    // 两个包同时在途，a 下载失败不影响 b。
    let mut jobs = [next()?, next()?];
    jobs.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(jobs[0].0.contains("/a/") && jobs[1].0.contains("/b/"));
    store.send(toggle("g", false))?;
    let queued = wait_for(&store, |_| true);
    assert!(queued.auto_update_excluded.contains("g"));
    jobs[1].1.write_all(&reply(200, &packages["b"]))?;
    let (path, mut active) = next()?;
    assert!(path.contains("/f/"));
    store.send(toggle("f", false))?;
    assert_eq!(wait_for(&store, |_| true).auto_update_excluded.len(), 3);
    active.write_all(&reply(200, &packages["f"]))?;
    jobs[0].1.write_all(&reply(502, ""))?;
    let view = barrier(&store)?;
    assert!(view.auto_update && view.error.is_none());
    assert_eq!(checks.try_iter().count(), 1);
    assert_eq!(view.updates[0].source, "QA");
    let pending = view.updates.iter().map(|i| i.id.as_str());
    assert!(pending.eq(["a", "c", "d", "e", "f", "g"]));
    assert!(view.updates[3..].iter().all(|i| i.error.is_none()));
    // a 下载失败、c 换签、f 和 g 关闭自动更新，均首次提醒；d 仅有缓存、e 已提醒，只计入角标。
    assert_eq!(view.update_count, 6);
    let Input::Command(HostCommand::Alert(alert)) = rx.try_recv()? else {
        panic!("缺少插件更新提醒")
    };
    assert_eq!(&*alert.id.id, crate::plugins::update::PLUGIN_ACTION);
    let expanded = &alert.views.expanded;
    assert_eq!(
        expanded.center,
        Some(View::text("4 个插件可更新", TextStyle::Title))
    );
    let ViewKind::HStack(actions) = &expanded.bottom.as_ref().unwrap().kind else {
        panic!("缺少更新操作")
    };
    assert!(actions.children[0].common.key.is_none());
    let view_key = actions.children[1].common.key.as_ref().unwrap();
    assert_eq!(view_key.0, alert.id.id);
    assert_eq!(fs::read_to_string(&notified)?, previous);
    assert!(view.updates[0].error.as_ref().unwrap().contains("502"));
    assert_eq!(saved()?["plugins"]["b"]["enabled"].as_bool(), Some(false));
    let ticket = view.updates[0].ticket.clone();
    let excluded = &view.updates[4].ticket;
    let tickets = vec![ticket.clone(), ticket, excluded.clone()];
    store.send(Action::UpdateAll(tickets))?;
    for _ in 0..2 {
        let (path, mut download) = next()?;
        let id = if path.contains("/a/") { "a" } else { "f" };
        download.write_all(&reply(200, &packages[id]))?;
    }
    let retry = barrier(&store)?;
    assert_eq!(retry.updates.len(), 4);
    assert_eq!(retry.install_results[excluded], Ok(()));
    store.mark_notified()?;
    let seen: serde_json::Value = serde_json::from_slice(&fs::read(notified)?)?;
    assert_eq!(
        seen,
        json!({"a":[2,0,0],"c":[2,0,0],"e":[2,0,0],"f":[2,0,0],"g":[2,0,0]})
    );
    assert!(!send(&store, Action::AutoUpdate(false))?.auto_update);
    assert_eq!(saved()?["plugin_auto_update"].as_bool(), Some(false));
    assert_eq!(saved()?[EXCLUDED], Value::from(vec!["e", "g", "f"]));
    for id in ["e", "f", "g"] {
        assert!(!send(&store, toggle(id, true))?.auto_update);
    }
    assert!(!saved()?.contains_key(EXCLUDED));
    assert!(send(&store, Action::AutoUpdate(true))?.auto_update);
    assert!(!saved()?.contains_key("plugin_auto_update"));
    drop(store);
    supervisor.shutdown()?;
    Ok(())
}

#[test]
fn catalog_only_rechecks_changed_or_failed_ids_and_never_installs_or_alerts() -> Result<()> {
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let root = managed::root()?;
    for id in ["probe", "other"] {
        let old = package_at(&dir, id, "1.0.0", 1, "")?;
        Candidate::local(&old, "QA")?.install(&root, &old, Mode::Initial)?;
    }
    let new = package_at(&dir, "probe", "2.0.0", 1, "")?;
    let manifest = reply(200, &manifest(&package::verify_package(&new)?));
    let (base, requests) = online(|url| {
        let hits = r#"{"totalHits":3,"data":[{"id":"probe","version":"1.0.0"},{"id":"spare","version":"1.0.0"}]}"#;
        let missing = reply(404, "");
        let mut responses = vec![missing.clone(); 2];
        responses.extend([reply(200, hits), missing.clone(), registration("1.0.0")]);
        // 第一页已有下架变更，第二页失败；重读后注册页失败，304 时补查。
        let next = catalog(&url.replace("http:", "HTTP:"), 2);
        responses.extend([reply(304, ""), next.clone(), changes(), reply(503, "")]);
        responses.push(missing.clone());
        let page = r#"{"commitTimeStamp":"2026-12-18T00:00:02Z","count":1,"items":[{"nuget:id":"probe","commitTimeStamp":"2026-12-18T00:00:02Z"}]}"#;
        responses.extend([next, changes(), reply(200, page), reply(503, "")]);
        responses.extend([reply(304, ""), registration("2.0.0"), manifest]);
        let service = reply(200, &index(url));
        let restart = [service, catalog(url, 2), missing, registration("2.0.0")];
        responses.extend(restart.clone());
        responses.extend(restart);
        responses
    });
    let spare = package_at(&dir, "spare", "1.0.0", 1, "")?;
    seed_cache(&[&base], [&spare])?;
    fs::write(dir.join("config.toml"), qa_source(&base))?;
    let (routes, writers) = connect(PluginRouter::default())?;
    let supervisor = Supervisor::installed(routes.clone(), |_| true)?;
    let start = || normal_start(&routes, &writers.config, &supervisor);
    let (store, alerts) = start()?;
    // 此夹具按顺序回放启动检查和下一次搜索；并行场景单独用受控响应验证。
    barrier(&store)?;
    let before = send(
        &store,
        Action::Discover("用户搜索".into(), None, Sort::Relevance),
    )?;
    assert!(before.more && before.auto_update && before.updates.is_empty());
    assert_eq!(before.total_hits, Some(3));
    assert_eq!(requests.try_iter().count(), 7);
    let page = "/v3/catalog/pages/1.json";
    let next = "/v3/catalog/pages/2.json";
    let lookup = "/v3/registration/probe/index.json";
    let xml = "/v3/flatcontainer/probe/2.0.0/probe.nuspec";
    for (etag, extra, pending) in [
        (0, vec![], 0),
        (0, vec![page, next], 0),
        (0, vec![page, next, lookup], 0),
        (2, vec![lookup, xml], 1),
    ] {
        store.tx.send(Request::CheckUpdates).unwrap();
        let view = barrier(&store)?;
        let headers = requests.try_recv()?.0.to_ascii_lowercase();
        assert!(headers.starts_with("get /v3/catalog/index.json "));
        assert!(headers.contains(&format!("if-none-match: \"{etag}\"")));
        for path in &extra {
            assert!(requests.try_recv()?.0.starts_with(&format!("GET {path} ")));
        }
        assert!(requests.try_recv().is_err());
        if extra.is_empty() {
            assert!(Arc::ptr_eq(&before, &view));
        } else if extra.last() == Some(&next) {
            // 跨页失败后旧票据必须复查，不得下载仍由源保留的下架包。
            let stale = send(&store, Action::Install(before.items[0].ticket.clone()))?;
            assert!(stale.install_results[&before.items[0].ticket].is_err());
            let request = requests.try_recv()?.0;
            assert!(request.starts_with("GET /v3/registration/spare/"));
            assert!(requests.try_recv().is_err());
        }
        assert!(view.more && !view.busy && view.check_errors.is_empty());
        assert_eq!(view.update_count, pending);
    }
    let view = store.snapshot();
    // probe 首次搜索时没有可用版本，静默补查成功后应追加在已展示的 spare 后面。
    assert_eq!(view.items[0].ticket, before.items[0].ticket);
    assert_eq!(view.items[1].ticket, view.updates[0].ticket);
    assert_eq!(view.updates[0].installed.as_deref(), Some("1.0.0"));
    assert!(alerts.try_recv().is_err());
    send(&store, Action::AutoUpdate(false))?;
    send(&store, Action::PluginAutoUpdate("probe".into(), false))?;
    drop(store);
    for (auto_update, count) in [(false, 1), (true, 0)] {
        let (store, alerts) = start()?;
        let view = barrier(&store)?;
        assert_eq!(view.auto_update, auto_update);
        assert!(view.auto_update_excluded.contains("probe"));
        assert_eq!(view.update_count, 1);
        assert_eq!(view.updates[0].status, Status::Update);
        assert!(view.updates[0].error.is_none());
        assert_eq!(alerts.try_iter().count(), count);
        store.mark_notified()?;
        // 重新打开总开关后，重启仍须保留 probe 的例外，不能自动下载。
        if !auto_update {
            send(&store, Action::AutoUpdate(true))?;
        }
    }
    supervisor.shutdown()?;
    Ok(())
}

#[test]
fn repairing_sources_without_a_window_wakes_a_silent_check() -> Result<()> {
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let update = package::verify_package(&install_probe(&dir, &managed::root()?)?)?;
    let (base, requests) = online(|url| {
        vec![
            registration("0.1.0"),
            reply(200, &manifest(&update)),
            catalog(url, 1),
            changes(),
            reply(404, ""),
        ]
    });
    let path = dir.join("config.toml");
    fs::write(&path, "plugin_sources=false")?;
    let (routes, writers) = connect(PluginRouter::default())?;
    let supervisor = Supervisor::installed(routes.clone(), |_| true)?;
    let (store, alerts) = normal_start(&routes, &writers.config, &supervisor)?;
    let timeout = Duration::from_secs(5);
    let invalid = barrier(&store)?;
    assert!(invalid.error.as_ref().unwrap().contains("plugin_sources"));
    // 由真实目录监听唤醒，不开窗口、不显式发送同步或检查请求。
    let config = qa_source(&base);
    fs::write(&path, &config)?;
    for _ in 0..4 {
        assert!(!requests.recv_timeout(timeout)?.0.contains("/search"));
    }
    let view = barrier(&store)?;
    assert!(view.error.is_none() && !view.busy);
    assert_eq!(view.update_count, 1);
    // 定时检查遇到损坏配置，恢复原值也须补查；升级交接时只同步本机状态。
    fs::write(&path, "plugin_sources=false")?;
    store.tx.send(Request::CheckUpdates).unwrap();
    let drain = store.drained()?;
    drain.ready.recv_timeout(timeout)?;
    fs::write(&path, config)?;
    store.sync();
    assert!(barrier(&store)?.error.is_none() && requests.try_recv().is_err());
    drop(drain);
    for _ in 0..3 {
        requests.recv_timeout(timeout)?;
    }
    assert_eq!(barrier(&store)?.update_count, 0);
    assert!(alerts.try_recv().is_err());
    drop(store);
    supervisor.shutdown()?;
    Ok(())
}

#[test]
fn manual_downloads_only_lock_their_ids_and_keep_the_confirmed_source() -> Result<()> {
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let root = managed::root()?;
    let probe = install_probe(&dir, &root)?;
    let a = package_at(&dir, "a", "0.1.0", 1, "")?;
    let b = package_at(&dir, "b", "0.1.0", 2, "")?;
    let (base, next) = gated_source(9)?;
    seed_cache(&[&base], [&probe, &a, &b])?;
    fs::write(
        dir.join("config.toml"),
        format!(
            "{}\nplugin_auto_update_excluded=['probe',1,'bad id','other']",
            qa_source(&base)
        ),
    )?;
    let rt = start_runtime(|_| true)?;
    let store = &rt.store;
    store.send(Action::Discover(String::new(), None, Sort::Recent))?;
    next()?.1.write_all(&reply(200, &index(&base)))?;
    let hits = ["probe", "a", "b"].map(|id| json!({"id":id,"version":"0.1.0"}));
    next()?
        .1
        .write_all(&reply(200, &json!({"totalHits":3,"data":hits}).to_string()))?;
    for _ in hits {
        next()?.1.write_all(&registration("0.1.0"))?;
    }
    let view = send(store, Action::PluginAutoUpdate("other".into(), true))?;
    assert!(view.auto_update && view.check_errors.is_empty());
    assert_eq!(view.auto_update_excluded, BTreeSet::from(["probe".into()]));
    assert_eq!(
        rt.writers.config.overrides()?[EXCLUDED],
        Value::Array(vec!["probe".into(), 1.into(), "bad id".into()])
    );
    let install = |n: usize| store.send(Action::Install(view.items[n].ticket.clone()));
    install(0)?;
    let (path, mut slow) = next()?;
    assert!(path.contains("/probe/"));
    let first = wait_for(store, |_| true);
    assert_eq!(first.updates[0].status, Status::Busy);
    assert_eq!(first.items[1].status, Status::Install);
    store.send(Action::Uninstall {
        id: "probe".into(),
        clear_storage: false,
    })?;
    assert!(wait_for(store, |_| true).error.is_some());
    install(0)?;
    install(1)?;
    let (path, mut fast) = next()?;
    assert!(path.contains("/a/"));
    install(2)?;
    assert_eq!(wait_for(store, |_| true).installing.len(), 3);

    // 两个下载位都被占用，第三个包排队，搜索仍能返回并清空列表。
    store.send(Action::Discover("other".into(), None, Sort::Recent))?;
    let (path, mut search) = next()?;
    assert!(path.contains("search?q=other"));
    search.write_all(&reply(200, r#"{"totalHits":0,"data":[]}"#))?;
    assert!(wait_for(store, |_| true).items.is_empty());
    store.send(Action::EnableSource(view.sources[0].url.clone(), false))?;
    assert!(!wait_for(store, |_| true).sources[0].enabled);
    fast.write_all(&reply(200, &a))?;
    let (path, mut queued) = next()?;
    assert!(path.contains("/b/"));
    queued.write_all(&reply(200, &b))?;
    let done = wait_for(store, |s| s.managed.contains("b"));
    assert!(done.managed.contains("a"));
    store.send(Action::Uninstall {
        id: "a".into(),
        clear_storage: false,
    })?;
    assert!(!wait_for(store, |_| true).managed.contains("a"));
    let drain = store.drained()?;
    assert!(matches!(
        drain.ready.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    slow.write_all(&reply(200, &probe))?;
    drain.ready.recv_timeout(Duration::from_secs(5))?;
    let done = store.snapshot();
    assert!(done.installing.is_empty());
    assert!(
        view.items
            .iter()
            .all(|i| done.install_results[&i.ticket].is_ok())
    );
    assert_eq!(done.managed, BTreeSet::from(["probe".into(), "b".into()]));
    rt.supervisor.shutdown()?;
    Ok(())
}

#[test]
fn selected_installs_reject_swapped_packages_continue_and_retry_only_the_failed_item() -> Result<()>
{
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let root = managed::root()?;
    install_probe(&dir, &root)?;
    let mut packages = BTreeMap::new();
    let mut hits = vec![];
    for id in ["a", "b", "c", "probe"] {
        hits.push(json!({"id":id,"version":"1.0.0"}));
        packages.insert(id, package_at(&dir, id, "1.0.0", 2, "")?);
    }
    // a 的下载被替换成同 ID 同版本的另一份签名包；b 仍须安装。c 未选，probe 只能更新。
    let swapped = package_at(&dir, "a", "1.0.0", 3, "")?;
    let (base, next) = gated_source(10)?;
    seed_cache(&[&base], packages.values())?;
    fs::write(
        dir.join("config.toml"),
        format!("plugin_sources=[{{name='QA',url='{base}'}}]\n[plugins.b]\nenabled=false\n"),
    )?;
    let rt = start_runtime(|_| true)?;
    // Catalog 缺失只是更新检查失败，不阻断搜索和手动安装。
    rt.store.send(Action::Refresh)?;
    next()?.1.write_all(&reply(200, &index(&base)))?;
    next()?.1.write_all(&reply(404, ""))?;
    let check = barrier(&rt.store)?;
    assert!(check.source_errors[&check.sources[0].url].starts_with("无法检查插件更新"));
    rt.store
        .send(Action::Discover(String::new(), None, Sort::default()))?;
    let page = json!({"totalHits":hits.len(),"data":hits});
    next()?.1.write_all(&reply(200, &page.to_string()))?;
    for _ in &hits {
        next()?.1.write_all(&registration("1.0.0"))?;
    }
    let view = barrier(&rt.store)?;
    let [a, b, c, update] = view.items.as_slice() else {
        panic!("发现结果不全")
    };
    assert_eq!(update.status, Status::Update);
    let batch = Action::InstallSelected(vec![a.ticket.clone(), a.ticket.clone(), b.ticket.clone()]);
    rt.store.send(batch)?;
    let mut jobs = [next()?, next()?];
    jobs.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(jobs[0].0.contains("/a/") && jobs[1].0.contains("/b/"));
    jobs[1].1.write_all(&reply(200, &packages["b"]))?;
    let partial = wait_for(&rt.store, |s| s.managed.contains("b"));
    assert_eq!(partial.items[0].status, Status::Busy);
    assert_eq!(partial.items[1].status, Status::Installed);
    jobs[0].1.write_all(&reply(200, &swapped))?;
    let first = barrier(&rt.store)?;
    assert!(first.error.is_none());
    let error = first.items[0].error.as_ref().unwrap();
    assert!(error.contains("签名清单不符"));
    assert_eq!(first.items[0].status, Status::Install);
    assert_eq!(first.items[1].status, Status::Installed);
    assert!(!first.managed.contains(&c.id));
    assert!(!rt.writers.config.overrides()?.contains_key("plugins"));
    // 已安装、可更新及其他版本的票据都失效，但不阻止有效票据重试。
    let old = Candidate::new(
        package::verify_package(&package_at(&dir, "c", "0.9.0", 2, "")?)?,
        view.sources[0].clone(),
        None,
    )?;
    let retry = Action::InstallSelected(vec![
        a.ticket.clone(),
        b.ticket.clone(),
        update.ticket.clone(),
        old.ticket,
    ]);
    rt.store.send(retry)?;
    let (path, mut stream) = next()?;
    assert!(path.contains("/a/"));
    stream.write_all(&reply(200, &packages["a"]))?;
    let done = barrier(&rt.store)?;
    assert!(done.error.is_some());
    assert!(done.install_results[&a.ticket].is_ok());
    assert!(!done.install_results.contains_key(&b.ticket));
    assert_eq!(done.items[0].status, Status::Installed);
    assert!(done.items[0].error.is_none());
    assert!(!done.managed.contains(&c.id));
    assert_eq!(done.updates[0].installed.as_deref(), Some("0.0.9"));
    assert_eq!(managed::scan(&root)?.len(), 3);
    rt.supervisor.shutdown()?;
    Ok(())
}

#[test]
fn invalid_auto_update_does_not_block_uninstall() -> Result<()> {
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    fs::write(
        dir.join("config.toml"),
        "plugin_auto_update='false'\nplugin_sources=[]",
    )?;
    let (routes, writers) = connect(PluginRouter::default())?;
    let mut state = State::new(&routes, &writers.config, |_| Ok(()))?;
    install_probe(&dir, &state.root)?;
    state.sync()?;
    state.publish(false);
    let catalog = state.shared.lock().catalog.clone();
    assert!(!catalog.auto_update && catalog.managed.contains("probe"));
    assert!(catalog.check_errors[0].contains("plugin_auto_update"));
    state.handle(Action::Uninstall {
        id: "probe".into(),
        clear_storage: false,
    })?;
    assert!(state.records["probe"].current.is_none());
    Ok(())
}

#[test]
fn batch_rejects_detail_choices_local_tickets_and_uninstalled_plugins() -> Result<()> {
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    fs::write(
        dir.join("config.toml"),
        "plugin_sources=[{name='A',url='http://127.0.0.1:1'},{name='B',url='http://127.0.0.1:2'}]",
    )?;
    let (routes, writers) = connect(PluginRouter::default())?;
    let mut state = State::new(&routes, &writers.config, |_| Ok(()))?;
    let other = install_probe(&dir, &state.root)?;
    state.sync()?;
    let update = package_at(&dir, "probe", "0.1.0", 1, "")?;
    for (source, bytes) in state.sources.iter().zip([&update, &other]) {
        let c = Candidate::new(package::verify_package(bytes)?, source.clone(), None)?;
        let origin = state.origins.get_mut(&source.url).unwrap();
        origin.checked.insert("probe".into());
        origin.search.visible.insert("probe".into());
        origin.items.insert("probe".into(), vec![c]);
    }
    // 同版冲突可以提醒，不能加入启动自动更新，即使其中一份同签。
    let (notice, automatic) = state.startup_tickets();
    assert_eq!(notice.len(), 1);
    assert!(automatic.is_empty());
    let reject = |state: &mut State, action| {
        assert!(state.handle(action).is_err());
        assert!(state.install_results.is_empty());
    };
    let url = state.sources[0].url.clone();
    state.details("probe".into(), Some(url.clone()))?;
    let online = state.detail.as_ref().unwrap().item.ticket.clone();
    reject(&mut state, Action::UpdateAll(vec![online.clone()]));
    state.filter = Some(url.clone());
    let file = dir.join("local.island");
    fs::write(&file, &update)?;
    state.handle(Action::Import(vec![file.clone()]))?;
    let local = &state.detail.as_ref().unwrap().item;
    assert_eq!(local.status, Status::Update);
    let ticket = local.ticket.clone();
    reject(&mut state, Action::UpdateAll(vec![ticket]));
    let second = dir.join("other.island");
    fs::write(&second, &other)?;
    state.handle(Action::Import(vec![file.clone(), second, file]))?;
    state.publish(false);
    let preview = state.shared.lock().catalog.clone();
    assert!(preview.detail.is_none() && preview.imports.len() == 1);
    assert_eq!(preview.imports[0].status, Status::Conflict);
    assert!(preview.imports[0].ticket.is_empty());
    // 即使回传本批候选的真实票据，也不能跳过同版异签冲突。
    let (candidate, _) = state.imports[0].file.as_ref().unwrap();
    let ticket = candidate.ticket.clone();
    reject(&mut state, Action::InstallLocal(vec![ticket]));
    reject(&mut state, Action::InstallLocal(vec![online.clone()]));
    assert_eq!(installed_probe(&state.root)?.version, "0.0.9");
    // 模拟下载期间被卸载；写锁内复核和下一次旧票据重放都不得重装。
    managed::uninstall(&state.root, "probe")?;
    let (candidate, _) = state.selected("probe", None).unwrap();
    assert!(
        state
            .apply_package(candidate, &update, state.records["probe"].current.as_ref())
            .is_err()
    );
    reject(&mut state, Action::UpdateAll(vec![online.clone()]));
    assert!(managed::scan(&state.root)?[0].current.is_none());

    // 卸载后同一票据可用于新装，但不能拿详情选源绕过发现列表中的冲突。
    state.filter = None;
    state.details("probe".into(), Some(url.clone()))?;
    state.publish(false);
    reject(&mut state, Action::InstallSelected(vec![online.clone()]));
    state.filter = Some(url);
    state.publish(false);
    let (candidate, item) = state.selected("probe", None).unwrap();
    assert_eq!(item.status, Status::Install);
    // 另一份安装在排队或下载时生效，原先的新装动作不能升级它。
    let old = package_at(&dir, "probe", "0.0.9", 1, "")?;
    Candidate::local(&old, "QA")?.install(&state.root, &old, Mode::Manual)?;
    assert!(state.apply_package(candidate, &update, None).is_err());
    reject(&mut state, Action::InstallSelected(vec![online]));
    assert_eq!(installed_probe(&state.root)?.version, "0.0.9");
    Ok(())
}

#[test]
fn failed_lookups_keep_their_cache_and_do_not_block_other_updates() -> Result<()> {
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let (base, requests) = online(|url| {
        vec![
            registration("0.1.0"),
            reply(
                200,
                r#"{"totalHits":4,"data":[{"id":"a","version":"2.0.0"},{"id":"b","version":"2.0.0"},{"id":"probe","version":"0.1.0","totalDownloads":17}]}"#,
            ),
            reply(502, ""),
            registration("2.0.0"),
            reply(
                200,
                r#"{"items":[{"items":[{"catalogEntry":{"version":"0.1.0","listed":true,"published":"2026-12-15T08:00:00Z"}}]}]}"#,
            ),
            reply(503, ""),
            catalog(url, 1),
            changes(),
            reply(404, ""),
            reply(200, &index(url)),
            reply(503, ""),
        ]
    });
    let source = Source {
        name: "QA".into(),
        url: feed::normalize(&base)?,
        enabled: true,
    };
    let (routes, writers) = connect(PluginRouter::default())?;
    let mut state = State::new(&routes, &writers.config, |_| Ok(()))?;
    let update = install_probe(&dir, &state.root)?;
    let a = package_at(&dir, "a", "1.0.0", 1, "")?;
    let b = package_at(&dir, "b", "1.0.0", 2, "")?;
    seed_cache(&[&base], [&a, &b, &update])?;
    state.records()?;
    state.configure(vec![source.clone()]);
    state.check(Check::Refresh);
    state.check(Check::Discover { more: false });
    state.publish(false);
    let view = state.shared.lock().catalog.clone();
    assert!(view.source_errors.is_empty() && view.more);
    assert!(view.check_errors.is_empty());
    assert_eq!(view.search_errors.len(), 2);
    assert!(view.search_errors[0].contains("502") && view.search_errors[1].contains("503"));
    assert_eq!(view.items.len(), 3);
    let saved = Origin::new(&state.cache, &source);
    for id in ["a", "b"] {
        assert_eq!(saved.items[id][0].package.release.version, "1.0.0");
    }
    assert_eq!(saved.items["probe"][0].downloads, Some(17));
    assert_eq!(view.updates[0].id, "probe");
    let published = view.updates[0].published.as_deref();
    assert_eq!(published, Some("2026-12-15T08:00:00Z"));
    assert_eq!(saved.items["probe"][0].published.as_deref(), published);
    assert_eq!(installed_probe(&state.root)?.version, "0.0.9");
    assert_eq!(requests.try_iter().count(), 8);
    // 注册页在途时用户点击旧票据，不能等到整轮结束才撤销在线确认。
    let origin = state.origins.get_mut(&source.url).unwrap();
    assert!(origin.checked.contains("probe"));
    let keep = || {
        !requests
            .try_iter()
            .any(|(h, _)| h.contains("/registration/"))
    };
    assert!(
        origin
            .updates(&source, &["probe".into()], true, keep)
            .is_err()
    );
    assert!(!origin.checked.contains("probe"));
    // 在镜像单独搜索后热停用镜像，不能带回原来源的旧结果或页码。
    let (mirror, checks) = server(|url| {
        let service = reply(200, &index(url));
        vec![
            service.clone(),
            reply(503, ""),
            service,
            catalog(url, 0),
            registration("0.1.0"),
            reply(200, &manifest(&saved.items["probe"][0].package)),
        ]
    });
    let mirror = Source {
        name: "镜像".into(),
        url: feed::normalize(&mirror)?,
        enabled: true,
    };
    state.configure(vec![source.clone(), mirror.clone()]);
    state.filter = Some(mirror.url.clone());
    state.query = "new".into();
    state.check(Check::Discover { more: false });
    state.configure(vec![source.clone()]);
    state.handle(Action::More)?;
    state.publish(false);
    let reset = state.shared.lock().catalog.clone();
    assert!(reset.filter.is_none() && reset.items.is_empty() && !reset.more);
    assert_eq!(reset.total_hits, None);
    assert_eq!(checks.try_iter().count(), 2);
    // 在单源筛选中重新启用另一源，立即计入其签名缓存并补查。
    state.configure(vec![mirror.clone()]);
    state.filter = Some(mirror.url.clone());
    state.next_check = Instant::now() + CHECK_INTERVAL;
    state.configure(vec![source, mirror.clone()]);
    state.publish(false);
    let filtered = state.shared.lock().catalog.clone();
    assert!(filtered.updates.is_empty());
    assert_eq!(filtered.update_count, 1);
    // 用户操作打断到期检查时，先处理队列，空闲即补查。
    state.shared.lock().queued = 1;
    assert!(state.next_check <= Instant::now());
    state.check(Check::Background);
    assert!(state.next_check <= Instant::now());
    state.tx.send(Request::Action(Action::Refresh)).unwrap();
    assert!(matches!(state.receive(true), Some(Request::Action(_))));
    state.shared.lock().queued = 0;
    assert!(matches!(state.receive(true), Some(Request::CheckUpdates)));
    let before = Instant::now();
    state.check(Check::Background);
    let interval = Duration::from_secs(1800);
    assert!((before + interval..=Instant::now() + interval).contains(&state.next_check));
    assert_eq!(state.filter.as_deref(), Some(mirror.url.as_str()));
    // 首选源本轮失败，同版镜像应接替它。提醒直达不应重放搜索。
    state.handle(Action::Filter(None))?;
    state.publish(false);
    let all = state.shared.lock().catalog.clone();
    assert_eq!(all.update_count, 1);
    assert_eq!(all.updates[0].source, "镜像");
    // 下一轮让路给用户的安装时，不能把已确认的镜像降级成离线缓存。
    state.shared.lock().queued = 1;
    state.check(Check::Background);
    assert_eq!(
        state.selected("probe", None).unwrap().1.ticket,
        all.updates[0].ticket
    );
    assert_eq!(requests.try_iter().count(), 2);
    assert_eq!(checks.try_iter().count(), 4);
    Ok(())
}

#[test]
fn changed_signer_update_waits_for_click_hot_reloads_and_survives_source_removal() -> Result<()> {
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let root = managed::root()?;
    let update = probe_with_images(&dir, &root)?;
    let icon = "http://images.local/icon?sig=1";
    let cover = "http://127.0.0.1/cover?sig=2";
    let (cdn, files) = server(|_| vec![reply(200, &update)]);
    let (base, requests) = online(|_| {
        vec![registration_entry(json!({
            "version":"0.1.0","listed":true,"packageContent":format!("{cdn}/probe.island"),
            "iconUrl":icon,"screenshotUrls":[cover,null,"https://images.example.org/extra"]
        }))]
    });
    fs::write(dir.join("config.toml"), qa_source(&base))?;
    let mut candidate = Candidate::local(&update, "QA")?;
    candidate.source.url = feed::normalize(&base)?;
    seed_cache(&[&base], [&update])?;
    let (routes, writers) = connect(PluginRouter::default())?;
    let (tx, rx) = mpsc::channel();
    let supervisor = Supervisor::installed(routes.clone(), move |input| tx.send(input).is_ok())?;
    let activity = || -> Result<u8> {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if let Input::Command(HostCommand::Upsert(a)) =
                rx.recv_timeout(end.saturating_duration_since(Instant::now()))?
                && a.id.plugin.as_ref() == "probe"
            {
                return Ok(a.priority);
            }
        }
    };
    assert_eq!(activity()?, 17);
    let old = routes.generation("probe").unwrap().handle;
    let origin = routes.plugin_spec("probe").unwrap().origin.clone();
    let (store, _) = normal_start(&routes, &writers.config, &supervisor)?;
    let view = send(&store, Action::Detail("probe".into()))?;
    assert_eq!(view.updates[0].status, Status::Update);
    let detail = view.detail.as_ref().unwrap();
    assert_eq!(detail.image.as_ref().unwrap().url.as_deref(), Some(icon));
    assert_eq!(detail.screenshots.len(), 2);
    assert_eq!(detail.screenshots[0].image.url.as_deref(), Some(cover));
    assert_eq!(detail.screenshots[0].image.sha256, package::sha256(PNG));
    assert_eq!(
        detail.screenshots[1].image.url.as_deref(),
        Some("https://example.org/b.png")
    );
    assert_eq!(requests.try_iter().count(), 3);
    assert_eq!(routes.generation("probe").unwrap().handle, old);
    let ticket = view.updates[0].ticket.clone();
    let updated = send(&store, Action::Install(ticket.clone()))?;
    assert!(updated.updates.is_empty());
    assert_eq!(updated.install_results[&ticket], Ok(()));
    assert_eq!(activity()?, 80);
    let current = routes.generation("probe").unwrap().handle;
    assert_ne!(current, old);
    assert_ne!(routes.plugin_spec("probe").unwrap().origin, origin);
    assert_eq!(routes.plugin_spec("probe").unwrap().version, "0.1.0");
    let removed = send(&store, Action::RemoveSource(candidate.source.url.clone()))?;
    assert!(removed.sources.is_empty() && removed.managed.contains("probe"));
    assert_eq!(routes.generation("probe").unwrap().handle, current);
    assert_eq!(installed_probe(&root)?, candidate.release());
    assert!(files.try_recv()?.0.starts_with("GET /probe.island "));
    assert!(requests.try_recv().is_err());
    drop(store);
    supervisor.shutdown()?;
    Ok(())
}

#[test]
fn a_failed_download_reports_the_selected_source_without_retrying_a_mirror() -> Result<()> {
    let Some(dir) = isolated_installation()? else {
        return Ok(());
    };
    let root = managed::root()?;
    let update = install_probe(&dir, &root)?;
    let newer = package_at(&dir, "probe", "9.0.0", 9, "")?;
    // 两源都有多个签名者的相同发行包，按版本选取，只从选定源下载。
    let versions = reply(
        200,
        r#"{"items":[{"items":[{"catalogEntry":{"version":"0.1.0","listed":true}},{"catalogEntry":{"version":"9.0.0","listed":true}}]}]}"#,
    );
    let (a, first) = online(|url| {
        vec![
            versions.clone(),
            reply(502, ""),
            reply(503, ""),
            catalog(url, 1),
            reply(404, "{}"),
            reply(304, ""),
        ]
    });
    let (b, second) = online(|url| {
        vec![
            versions.clone(),
            catalog(url, 0),
            versions,
            reply(304, ""),
            reply(503, ""),
            reply(200, &newer),
        ]
    });
    fs::write(
        dir.join("config.toml"),
        format!("plugin_sources=[{{name='A',url='{a}'}},{{name='B',url='{b}'}}]"),
    )?;
    seed_cache(&[&a, &b], [&update, &newer])?;
    let (tx, rx) = mpsc::channel();
    let rt = start_runtime(move |i| tx.send(i).is_ok())?;
    // 开发夹具不联网启动；手动检查两个源后再打开详情。
    send(&rt.store, Action::Refresh)?;
    let view = send(&rt.store, Action::Detail("probe".into()))?;
    let item = &view.updates[0];
    assert!(item.sources.len() == 2 && item.source == "A" && item.version == "9.0.0");
    let failed = send(&rt.store, Action::Install(item.ticket.clone()))?;
    let error = failed.updates[0].error.as_deref().unwrap();
    assert_eq!(failed.install_results[&item.ticket], Err(error.into()));
    assert!(error.contains("「A」") && error.contains("502"), "{error}");
    assert!(failed.error.is_none());
    while !matches!(rx.recv_timeout(Duration::from_secs(5))?,
        Input::Command(HostCommand::Upsert(a)) if a.priority == 17)
    {}
    let live = rt.routes.generation("probe").unwrap().handle;
    let get = first.try_iter().nth(3).unwrap().0;
    assert!(get.starts_with("GET /v3/flatcontainer/probe/9.0.0/probe.9.0.0.nupkg "));
    assert!(first.try_recv().is_err());
    assert_eq!(second.try_iter().count(), 3);
    // 已安装页的全源检查不得向 B 重放 A 的搜索，也不能清除搜索失败提示。
    let filter = Some(feed::normalize(&a)?);
    send(&rt.store, Action::Filter(filter.clone()))?;
    let search = Action::Discover("private".into(), filter, Sort::Recent);
    let invalid = send(&rt.store, search.clone())?;
    assert_eq!(invalid.search_errors.len(), 1);
    assert!(first.try_recv()?.0.starts_with("GET /v3/search?q=private"));
    let refreshed = send(&rt.store, Action::RefreshAll)?;
    assert_eq!(refreshed.search_errors, invalid.search_errors);
    assert!(refreshed.filter.is_none() && refreshed.source_errors.is_empty());
    let item = &refreshed.updates[0];
    assert_eq!(item.source, "B");
    assert_eq!(item.sources.len(), 1);
    assert_eq!(second.try_iter().count(), 2);
    rt.store.tx.send(Request::CheckUpdates).unwrap();
    assert!(Arc::ptr_eq(&refreshed, &barrier(&rt.store)?));
    assert!(second.try_recv()?.0.starts_with("GET /v3/catalog/"));
    // 发送与消费间失去原筛选时，不得以全部来源接手旧请求。
    assert!(send(&rt.store, search)?.error.is_some());
    assert!(second.try_recv().is_err());
    let retry = Action::Install(item.ticket.clone());
    let failed = send(&rt.store, retry.clone())?;
    assert!(failed.updates[0].error.as_ref().unwrap().contains("503"));
    assert_eq!(rt.routes.generation("probe").unwrap().handle, live);
    assert_eq!(installed_probe(&root)?.version, "0.0.9");
    assert!(send(&rt.store, retry)?.updates.is_empty());
    assert_eq!(installed_probe(&root)?.version, "9.0.0");
    assert_eq!(second.try_iter().count(), 2);
    rt.supervisor.shutdown()?;
    Ok(())
}
