use crate::feed::{Feed, Portal, Sort, normalize};
use anyhow::Result;
use std::{io::Read, net::TcpListener, sync::mpsc, thread, time::Duration};
#[path = "test_server.rs"]
mod test_server;
use test_server::{catalog, index, reply, server};

#[test]
fn canonical_index_and_rejected_aliases() -> Result<()> {
    assert_eq!(
        normalize(" HTTPS://Example.Org:443/ ")?,
        "https://example.org/v3/index.json"
    );
    assert_eq!(
        normalize("http://localhost:5000/feeds/plugins")?,
        "http://localhost:5000/feeds/plugins/v3/index.json"
    );
    assert_eq!(
        normalize("http://[::1]/v3/index.json/")?,
        "http://[::1]/v3/index.json"
    );
    for invalid in [
        "http://example.org",
        "http://127.0.0.1.example.org",
        "ftp://localhost",
        "https://@example.org",
        "https://name:secret@example.org",
        "https://example.org?key=secret",
        "https://example.org/v3/index.json#x",
        "https://example.org/feeds/one/../two",
        "https://example.org/feeds/a%2Fb",
        "https://example.org/other/index.json",
    ] {
        assert!(normalize(invalid).is_err(), "{invalid}");
    }
    Ok(())
}

#[test]
fn portal_requires_an_exact_pending_receipt_without_following_redirects() -> Result<()> {
    use island_script::package;
    use serde_json::json;
    let dir = std::env::temp_dir().join(format!("island-submit-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let file = dir.join("demo.lua");
    std::fs::write(
        &file,
        "--[[\n==IslandPlugin==\n@id demo\n@name 示例\n@version 1.0.0\n@api 1\n==/IslandPlugin==\n]]",
    )?;
    let data = package::pack(&file, &[7; 32], |_| unreachable!())?;
    std::fs::remove_dir_all(dir)?;
    let sha = package::sha256(&data);
    let receipt = |state: &str, digest: &str| {
        json!({
            "id": 9, "plugin": "demo", "version": "1.0.0", "digest": digest, "state": state
        })
        .to_string()
    };
    let token = format!("kfr_{}", "a".repeat(40));
    let (origin, requests) = server(|base| {
        vec![
            reply(201, &receipt("pending", &sha)),
            reply(201, &receipt("pending", "different")),
            reply(201, &receipt("published", &sha)),
            format!(
                "HTTP/1.1 307 Redirect\r\nLocation: {base}/api/v2/package\r\nContent-Length: 0\r\n\r\n"
            )
            .into_bytes(),
            reply(401, &token),
        ]
    });
    let portal = Portal::new(&origin)?;
    assert_eq!(portal.submit(&token, &data, None)?.id, 9);
    for _ in 0..3 {
        assert!(portal.submit(&token, &data, None).is_err());
    }
    let Err(error) = portal.submissions(&token, None) else {
        panic!("expected 401")
    };
    assert!(!error.to_string().contains(&token));
    for method in ["POST", "POST", "POST", "POST", "GET"] {
        let (headers, body) = requests.try_recv()?;
        assert!(headers.starts_with(&format!("{method} /api/submissions HTTP/1.1")));
        assert!(
            headers
                .to_ascii_lowercase()
                .contains(&format!("authorization: bearer {token}"))
        );
        assert!(!headers.to_ascii_lowercase().contains("x-nuget-apikey"));
        if method == "POST" {
            assert_eq!(body, data);
        }
    }
    // 服务端只确认原包或返回另一份附件摘要时，不能报告提审成功。
    let zip = b"PK\x03\x04source";
    let mut item: serde_json::Value = serde_json::from_str(&receipt("pending", &sha))?;
    let (origin, _requests) = server(|_| {
        let missing = reply(201, &item.to_string());
        item["sourceDigest"] = json!(sha);
        let wrong = reply(201, &item.to_string());
        item["sourceDigest"] = json!(package::sha256(zip));
        vec![missing, wrong, reply(201, &item.to_string())]
    });
    let portal = Portal::new(&origin)?;
    assert!(portal.submit(&token, &data, Some(zip)).is_err());
    assert!(portal.submit(&token, &data, Some(zip)).is_err());
    assert_eq!(portal.submit(&token, &data, Some(zip))?.id, 9);
    Ok(())
}

#[test]
fn screenshot_keeps_the_returned_link() -> Result<()> {
    let png = b"\x89PNG\r\n\x1a\n";
    let token = format!("kfr_{}", "a".repeat(40));
    let mirror =
        serde_json::json!([{"url":"http://img.local/asset?v=a%2Bb","alt":"界面+"}]).to_string();
    let (origin, _requests) = server(|_| vec![reply(201, &mirror)]);
    let portal = Portal::new(&origin)?;
    assert_eq!(portal.screenshot(&token, png, "界面+")?, mirror);
    Ok(())
}

#[test]
fn root_and_named_feeds_use_the_same_scoped_protocol() -> Result<()> {
    for prefix in ["", "/feeds/plugins"] {
        let (origin, requests) = server(|origin| {
            let base = format!("{origin}{prefix}");
            vec![
                // 通用操作不依赖服务索引声明 Catalog。
                reply(200, &index(&base)),
                reply(201, r#"{"id":"timer","version":"1.2.0"}"#),
                reply(
                    200,
                    r#"{"totalHits":5,"data":[
                    {"id":"timer","version":"1.2.0","totalDownloads":92,"versions":[{"downloads":4}]},
                    {"id":"clock","version":"2.0.0"}]}"#,
                ),
                reply(
                    200,
                    r##"{"items":[
                    {"@id":"#page/1.0.0/1.1.0","items":[
                        {"catalogEntry":{"listed":true,"version":"1.0.0","published":false}},
                        {"catalogEntry":{"listed":false,"version":"1.1.0"}}]},
                    {"@id":"#page/1.2.0/1.2.0","items":[
                        {"catalogEntry":{"listed":true,"version":"1.2.0"}}]}]}"##,
                ),
                reply(404, "{}"),
                reply(200, "<package/>"),
                reply(200, "PK\0package"),
                reply(
                    200,
                    r#"{"readmeHtml":"<p>说明</p>","iconUrl":"file:///ignore"}"#,
                ),
                reply(200, r#"{"readmeHtml":null}"#),
                reply(204, ""),
            ]
        });
        let feed = Feed::connect(&format!("{origin}{prefix}/v3/index.json"))?;
        feed.publish(b"PK\0\xff", "publisher")?;
        let page = feed.clone().search("岛 +&", 1, 2, Sort::Name)?;
        assert_eq!(page.total, 5);
        assert_eq!(page.items.len(), 2);
        let hit = &page.items[0];
        assert_eq!(hit.id, "timer");
        assert_eq!(hit.version, "1.2.0");
        assert_eq!(hit.downloads, Some(92));
        assert_eq!(page.items[1].downloads, None);
        let versions = feed.versions("timer")?;
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0].entry.version, "1.0.0");
        assert_eq!(versions[1].entry.version, "1.2.0");
        assert!(versions.iter().all(|v| v.entry.published.is_none()));
        assert!(feed.versions("missing")?.is_empty());
        assert_eq!(feed.manifest("timer", "1.2.0")?, b"<package/>");
        assert_eq!(feed.download("timer", &versions[1])?, b"PK\0package");
        assert_eq!(
            feed.icon_url("timer", "1.2.0", None)?,
            format!("{origin}{prefix}/api/packages/timer/1.2.0/icon")
        );
        assert_eq!(
            feed.readme("timer", "1.2.0")?.as_deref(),
            Some("<p>说明</p>")
        );
        assert_eq!(feed.readme("timer", "1.0.0")?, None);
        feed.unlist("timer", "1.2.0", "publisher")?;
        for (method, path) in [
            ("GET", "/v3/index.json"),
            ("PUT", "/api/v2/package"),
            (
                "GET",
                "/v3/search?q=%E5%B2%9B%20%2B%26&skip=1&take=2&sort=name",
            ),
            ("GET", "/v3/registration/timer/index.json"),
            ("GET", "/v3/registration/missing/index.json"),
            ("GET", "/v3/flatcontainer/timer/1.2.0/timer.nuspec"),
            ("GET", "/v3/flatcontainer/timer/1.2.0/timer.1.2.0.nupkg"),
            ("GET", "/api/packages/timer/1.2.0/assets"),
            ("GET", "/api/packages/timer/1.0.0/assets"),
            ("DELETE", "/api/v2/package/timer/1.2.0"),
        ] {
            let (headers, data) = requests.try_recv()?;
            assert_eq!(
                headers.lines().next().unwrap(),
                format!("{method} {prefix}{path} HTTP/1.1")
            );
            let headers = headers.to_ascii_lowercase();
            assert_eq!(
                headers.contains("x-nuget-apikey: publisher"),
                method != "GET"
            );
            assert!(!headers.contains("authorization:") && !headers.contains("cookie:"));
            if method == "PUT" {
                assert!(headers.contains("content-type: application/octet-stream"));
                assert_eq!(data, b"PK\0\xff");
            }
        }
    }
    Ok(())
}

#[test]
fn separate_package_base_and_version_links_are_anonymous() -> Result<()> {
    let (cdn, files) = server(|_| vec![reply(200, "file"); 4]);
    let (base, requests) = server(|base| {
        let registration = serde_json::json!({"items":[{"items":[
            {"catalogEntry":{"version":"1.0.0","listed":true,"packageContent":format!("{base}/v3/flatcontainer/a/1.0.0/a.1.0.0.nupkg")}},
            {"packageContent":format!("{cdn}/objects/abc"),"catalogEntry":{"version":"2.0.0","listed":true}},
            {"packageContent":format!("{base}/v3/flatcontainer/a/3.0.0/a.3.0.0.nupkg"),
             "catalogEntry":{"version":"3.0.0","listed":true,"packageContent":format!("{cdn}/objects/inner?sig=a%2Bb&v=3")}}
        ]}]});
        let index = index(base).replace(
            &format!("{base}/v3/flatcontainer/"),
            &format!("{cdn}/files/?sig=a%2Bb"),
        );
        vec![reply(200, &index), reply(200, &registration.to_string())]
    });
    let feed = Feed::connect(&base)?;
    let releases = feed.versions("a")?;
    assert_eq!(feed.manifest("a", "1.0.0")?, b"file");
    assert_eq!(releases.len(), 3);
    for release in &releases {
        assert_eq!(feed.download("a", release)?, b"file");
    }
    assert_eq!(requests.try_iter().count(), 2);
    for path in [
        "/files/a/1.0.0/a.nuspec?sig=a%2Bb",
        "/files/a/1.0.0/a.1.0.0.nupkg?sig=a%2Bb",
        "/objects/abc",
        "/objects/inner?sig=a%2Bb&v=3",
    ] {
        let (headers, _) = files.try_recv()?;
        assert!(headers.starts_with(&format!("GET {path} ")));
        let headers = headers.to_ascii_lowercase();
        assert!(!headers.contains("authorization:") && !headers.contains("x-nuget-apikey:"));
    }
    Ok(())
}

#[test]
fn rejects_untrusted_endpoints_and_redirects_before_sending_secrets() -> Result<()> {
    let (origin, requests) = server(|origin| {
        let base = format!("{origin}/feeds/a");
        let good = index(&base);
        vec![
            reply(
                200,
                &good.replace("/feeds/a/api/v2/package", "/feeds/b/api/v2/package"),
            ),
            reply(200, &good.replace("/api/v2/package", "/api/admin")),
            reply(
                200,
                &good.replace(&format!("{base}/v3/search"), "http://127.0.0.1:1/v3/search"),
            ),
            reply(
                200,
                &good.replace("/feeds/a/v3/registration", "/v3/registration"),
            ),
            reply(200, &good.replace("PackageBaseAddress", "Other")),
            reply(200, &good),
            reply(200, r#"{"items":[],"count":0,"commitTimeStamp":"1970-01-01T00:00:00Z"}"#),
            catalog(&base, 0),
            catalog(origin, 1),
            format!(
                "HTTP/1.1 307 Redirect\r\nLocation: {origin}/api/v2/package\r\nContent-Length: 0\r\n\r\n"
            ).into_bytes(),
            reply(200, "ok"),
        ]
    });
    let source = format!("{origin}/feeds/a");
    for _ in 0..5 {
        assert!(Feed::connect(&source).is_err());
    }
    let feed = Feed::connect(&source)?;
    // 不能接受无 ETag 的索引，命名源也不能借变更页跳回根源。
    assert!(feed.catalog(None, || true, |_| {}).is_err());
    let cursor = feed.catalog(None, || true, |_| {})?;
    assert!(feed.catalog(Some(&cursor), || true, |_| {}).is_err());
    for invalid in ["", ".", "..", "../b", r"a\b", "v?key", "%2F", "1#x"] {
        assert!(feed.versions(invalid).is_err());
        assert!(feed.unlist("timer", invalid, "secret").is_err());
    }
    assert!(feed.publish(b"pkg", "key\r\nX-Bad: injected").is_err());
    assert!(feed.publish(b"pkg", "secret").is_err());
    assert_eq!(feed.manifest("timer", "1.0.0")?, b"ok");
    let sent: Vec<_> = requests.try_iter().collect();
    assert_eq!(sent.len(), 11);
    for (h, _) in &sent[6..9] {
        assert!(h.starts_with("GET /feeds/a/v3/catalog/index.json "));
    }
    assert!(sent[9].0.starts_with("PUT /feeds/a/api/v2/package "));
    assert!(!sent[10].0.contains("secret"));
    Ok(())
}

#[test]
fn only_the_immutable_version_conflict_can_be_verified_as_a_retry() -> Result<()> {
    let (origin, _requests) = server(|origin| {
        let exists = r#"{"error":"This package version already exists; versions are immutable"}"#;
        vec![
            reply(200, &index(origin)),
            reply(201, &"a".repeat(4097)),
            reply(409, exists),
            reply(409, r#"{"error":"Publication quota exceeded"}"#),
            reply(403, r#"{"error":"Package belongs to another profile"}"#),
            reply(401, r#"{"error":"secret"}"#),
            reply(409, exists),
            b"HTTP/1.1 204 No Content\r\ninvalid header\r\n".to_vec(),
        ]
    });
    let feed = Feed::connect(&origin)?;
    feed.publish(b"pkg", "secret")?;
    feed.publish(b"pkg", "secret")?;
    for reason in ["409", "其他发布者", "401"] {
        let error = feed.publish(b"pkg", "secret").unwrap_err();
        assert!(error.to_string().contains(reason));
        assert!(!format!("{error:?}").contains("secret"));
    }
    assert!(feed.unlist("timer", "1.0.0", "secret").is_err());
    assert!(feed.unlist("timer", "1.0.0", "secret").is_err());
    Ok(())
}

#[test]
fn rejects_oversized_truncated_and_redirected_responses() -> Result<()> {
    let (origin, _requests) =
        server(|origin| {
            vec![
            reply(200, &index(origin)),
            reply(
                200,
                r#"{"totalHits":2,"data":[{"id":"t","version":"1.0.0"}]}"#,
            ),
            "HTTP/1.1 200 OK\r\nContent-Length: 67108865\r\n\r\n".into(),
            format!(
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n40001\r\n{}\r\n0\r\n\r\n",
                "a".repeat(0x40001)
            ).into_bytes(),
            "HTTP/1.1 200 OK\r\nContent-Length: 128\r\n\r\nshort".into(),
            format!(
                "HTTP/1.1 302 Found\r\nLocation: {origin}/elsewhere\r\nContent-Length: 0\r\n\r\n"
            ).into_bytes(),
            reply(200, "ok"),
        ]
        });
    let feed = Feed::connect(&origin)?;
    assert!(feed.search("island", 0, 0, Sort::Relevance).is_err());
    let release = serde_json::from_str(r#"{"catalogEntry":{"version":"1.0.0","listed":true}}"#)?;
    assert!(feed.download("timer", &release).is_err());
    assert!(feed.manifest("timer", "1.0.0").is_err());
    assert!(feed.download("timer", &release).is_err());
    assert!(feed.download("timer", &release).is_err());
    assert_eq!(feed.download("timer", &release)?, b"ok");
    Ok(())
}

#[test]
fn https_starts_with_tls_on_loopback_too() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("https://{}", listener.local_addr()?);
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut prefix = [0; 2];
        socket.read_exact(&mut prefix).unwrap();
        tx.send(prefix).unwrap();
    });
    assert!(Feed::connect(&url).is_err());
    // TLS 握手记录；不能在证书验证前发送明文 HTTP。
    assert_eq!(rx.recv_timeout(Duration::from_secs(5))?, [0x16, 0x03]);
    Ok(())
}

#[test]
fn loopback_and_publishing_ignore_environment_proxies() -> Result<()> {
    const CHILD: &str = "ISLAND_TEST_ENV_PROXY";
    if std::env::var_os(CHILD).is_some() {
        let (base, _requests) = server(|base| {
            vec![
                reply(200, &index(base)),
                reply(200, &index(base)),
                reply(201, ""),
            ]
        });
        Feed::connect(&base)?;
        Feed::publisher(&base)?.publish(b"pkg", "publisher")?;
        return Ok(());
    }
    // 只在子进程设置代理；错误使用环境代理将命中 502。
    let (proxy, requests) = server(|_| vec![reply(502, "")]);
    let child = std::process::Command::new(std::env::current_exe()?)
        .args(["--exact", thread::current().name().unwrap()])
        .env(CHILD, "1")
        .env("ALL_PROXY", &proxy)
        .env("HTTP_PROXY", &proxy)
        .env_remove("NO_PROXY")
        .env("HTTPS_PROXY", proxy)
        .output()?;
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
    assert!(requests.try_recv().is_err());
    Ok(())
}
