use super::*;
use island::upgrade::ZONE;
use std::{fs, sync::mpsc};

// scripts/update-manifest.py 用独立测试种子 bytes(range(32)) 对 b"abc" 生成。
const KEY: &str = "03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8";
const SIGNED: &str = r#"{
    "schema":1, "channel":"stable", "latest":{
        "version":"1.10.2", "published_at":"2026-12-14T01:02:03Z", "notes":"Island\n\"更新\"",
        "targets":{"future":{}, "windows-x64":{
            "url":"https://island.nodelane.net/releases/1.10.2/Island-1.10.2-windows-x64-setup.exe",
            "size":3, "sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            "signature":"c47909877350a49c42c0b032cde622e71c51dc8b0ec51fad9f919c310c06973a8a7dbfb2b12537f0d5d7c07303147213d1d335818c28e20f9395ee740586c00b"
        }, "windows-x64-zip":{
            "url":"https://cdn.example.org/archive/portable?version=1.10.2",
            "size":3, "sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            "signature":"03fbbf98b548ff76ff0ac99b884149ff30309284a5cfddd167cc4e2f42d461e90e0ab2ff68ce233c12fad7ffefe0d04469dc770c0331517501849235f9cc680b"
        }}
    }
}"#;

#[test]
fn each_distribution_uses_only_its_signed_target() -> Result<()> {
    let check = |kind: Kind, data: &str| kind.parse(data.as_bytes(), "1.0.0", KEY);
    let old = SIGNED.replace("windows-x64-zip", "unrelated");
    assert!(matches!(
        check(Kind::Zip, &old)?,
        (AppUpdate::Unpublished, None)
    ));
    assert_eq!(
        check(Kind::Zip, SIGNED)?.1.unwrap(),
        "https://cdn.example.org/archive/portable?version=1.10.2"
    );
    assert!(check(Kind::Zip, &SIGNED.replace("?version=", "?other=")).is_err());
    for (target, kind, other) in [
        ("windows-x64", Kind::Setup, Kind::Zip),
        ("windows-x64-zip", Kind::Zip, Kind::Setup),
    ] {
        let mut index: serde_json::Value = serde_json::from_str(SIGNED)?;
        index["latest"]["targets"][target] = false.into();
        let data = index.to_string();
        assert!(check(kind, &data).is_err());
        assert!(matches!(
            check(other, &data)?,
            (AppUpdate::Available(..), Some(_))
        ));
    }
    // ZIP 地址正确也不能复用安装版的签名。
    let mut index: serde_json::Value = serde_json::from_str(SIGNED)?;
    let targets = &mut index["latest"]["targets"];
    targets["windows-x64-zip"]["signature"] = targets["windows-x64"]["signature"].clone();
    assert!(check(Kind::Zip, &index.to_string()).is_err());
    Ok(())
}

#[test]
fn regional_download_url_changes_only_the_location() -> Result<()> {
    let direct = "http://mirror.local/file?id=1&token=a%2Bb";
    let mut index: serde_json::Value = serde_json::from_str(SIGNED)?;
    index["latest"]["targets"]["windows-x64"]["downloadUrl"] = direct.into();
    let update = Kind::Setup.parse(index.to_string().as_bytes(), "1.0.0", KEY)?;
    let (AppUpdate::Available(setup, ..), Some(url)) = update else {
        panic!("缺少镜像下载地址")
    };
    assert_eq!(url, direct);
    verify(&setup, b"abc")?;
    assert!(verify(&setup, b"bad").is_err());
    Ok(())
}

#[test]
fn only_explicit_empty_or_signed_stable_is_valid() -> Result<()> {
    let check = |data: &str| Kind::Setup.parse(data.as_bytes(), "2.0.0", KEY);
    let empty = r#"{"schema":1,"channel":"stable","latest":null}"#;
    assert!(matches!(check(empty)?, (AppUpdate::Unpublished, None)));
    assert!(check(r#"{"schema":1,"channel":"stable"}"#).is_err());
    assert!(matches!(check(SIGNED)?, (AppUpdate::Current, None)));
    assert!(
        Kind::Setup
            .parse(SIGNED.as_bytes(), "1.0.0", PUBLIC_KEY)
            .is_err()
    );
    for (old, new) in [
        ("schema\":1", "schema\":2"),
        ("stable", "beta"),
        ("1.10.2", "1.01.2"),
        ("1.10.2", "1.10.3"),
        ("2026-", "2027-"),
        ("更新", "修改"),
        ("windows-x64\"", "windows-arm64\""),
        ("https://", "http://"),
        ("nodelane.net", "nodelane.net.example"),
        ("-setup.exe", ".zip"),
        ("size\":3", "size\":4"),
        ("\"size\":3", "\"size\":4,\"size\":3"),
        ("ba7816", "ca7816"),
        ("signature", "unknown"),
        ("c47909", "xxxxx"),
    ] {
        assert!(check(&SIGNED.replace(old, new)).is_err(), "{old}");
    }
    Ok(())
}

#[test]
fn a_failed_check_wakes_preferences_and_can_retry() -> Result<()> {
    // 测试程序不在登记的安装目录内，连手动请求也不能启动更新任务。
    let service = Service::new()?;
    service.check(None);
    assert!(matches!(service.snapshot(), AppUpdate::Disabled));
    let cancel = Event::auto_reset(None)?;
    let (send, wait) = mpsc::channel();
    service.lock().update = AppUpdate::Checking;
    service.start(&mut service.lock(), move |_| {
        wait.recv()?;
        anyhow::bail!("离线")
    });
    assert!(service.snapshot().busy());
    send.send(())?;
    assert!(service.changed.wait_or_cancel(&cancel)?);
    assert!(matches!(service.snapshot(), AppUpdate::Failed(e) if e == "离线"));
    service.start(&mut service.lock(), |service| {
        service.lock().update = Kind::Setup.parse(SIGNED.as_bytes(), "1.9.9", KEY)?.0;
        Ok(())
    });
    assert!(service.changed.wait_or_cancel(&cancel)?);
    assert!(matches!(service.snapshot(), AppUpdate::Available(..)));
    Ok(())
}

fn offered(kind: Kind) -> Result<(Arc<Service>, Installer)> {
    let mut service = Service::new()?;
    Arc::get_mut(&mut service).unwrap().kind = kind;
    {
        let mut state = service.lock();
        (state.update, state.download_url) = kind.parse(SIGNED.as_bytes(), "1.0.0", KEY)?;
    }
    let AppUpdate::Available(installer, _, UpdateStage::Offered) = service.snapshot() else {
        panic!("测试清单须有新版");
    };
    Ok((service, installer))
}

#[test]
fn blocked_reads_keep_only_the_latest_retry() -> Result<()> {
    let (service, setup) = offered(Kind::Setup)?;
    let mut blocked = Vec::new();
    for _ in 0..2 {
        let (entered, reading) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let setup = setup.clone();
        let mut state = service.lock();
        let id = state.begin_download(&setup)?;
        service.start(&mut state, move |s| {
            entered.send(())?;
            wait.recv_timeout(Duration::from_secs(5))?;
            s.finish_download(id, &setup, &[])
        });
        drop(state);
        reading.recv_timeout(Duration::from_secs(3))?;
        service.cancel(id);
        blocked.push(release);
    }
    // 两个读取都未返回时，反复取消不得开新连接。迟到的 EOF 不能将新下载标为失败。
    let (started, requests) = mpsc::channel();
    let mut last = 0;
    for _ in 0..5 {
        service.cancel(last);
        let mut state = service.lock();
        last = state.begin_download(&setup)?;
        let started = started.clone();
        service.start(&mut state, move |_| Ok(started.send(last)?));
        assert!(state.queued.is_some());
    }
    for release in blocked {
        release.send(())?;
    }
    drop(started);
    assert_eq!(requests.recv_timeout(Duration::from_secs(3))?, last);
    assert!(matches!(
        requests.recv_timeout(Duration::from_secs(3)),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
    assert!(service.lock().downloading(last).is_some());
    Ok(())
}

#[test]
fn only_the_active_download_can_publish_and_schedule_the_signed_zip() -> Result<()> {
    if crate::plugins::tests::isolated_installation()?.is_none() {
        return Ok(());
    }
    let (service, setup) = offered(Kind::Zip)?;
    service.lock().zip_index = Some(SIGNED.as_bytes().into());
    let dir = folder(true)?.0;
    let path = dir.join(Kind::Zip.filename(&setup.version));
    let mut changed = setup.clone();
    changed.size += 1;
    assert!(service.lock().begin_download(&changed).is_err());
    let first = service.lock().begin_download(&setup)?;
    assert!(service.lock().begin_download(&setup).is_err());
    assert!(service.schedule(&setup, true).is_err());
    service.cancel(first);
    let retry = service.lock().begin_download(&setup)?;
    // 旧读取和旧按钮回执迟到时，新任务仍可完成。
    service.cancel(first);
    assert!(service.finish_download(first, &setup, b"abc").is_err());
    assert!(!path.exists());
    service.finish_download(retry, &setup, b"abc")?;
    assert!(matches!(
        service.snapshot(),
        AppUpdate::Available(_, _, UpdateStage::Ready)
    ));
    assert!(!dir.join(Kind::Setup.filename(&setup.version)).exists());
    assert_eq!(verified_file(&path, &setup)?.1, b"abc");
    assert!(service.deferred().is_none());
    assert!(service.schedule(&changed, true).is_err());
    service.schedule(&setup, true)?;
    service.check(None);
    let pending = service.deferred().unwrap();
    assert!(pending.installer == setup);
    assert_eq!(pending.zip_index.as_deref(), Some(SIGNED.as_bytes()));
    service.schedule(&setup, false)?;
    assert!(service.deferred().is_none());
    fs::remove_file(path.with_extension("zip:Zone.Identifier"))?;
    assert!(verified_file(&path, &setup).is_err());
    Ok(())
}

#[test]
fn bad_or_incomplete_download_never_replaces_an_existing_file() -> Result<()> {
    let dir = std::env::current_exe()?.with_extension(format!("update-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let (_, setup) = offered(Kind::Setup)?;
    let path = dir.join(Kind::Setup.filename(&setup.version));
    let publish = package::lock_directory(&dir, true)?;
    assert!(should_notify(&dir, "1.9.3")?);
    assert!(!dir.join("notified").exists());
    assert!(mark_notified(&dir, "1.9.3")?);
    assert!(should_notify(&dir, "1.10.2")?);
    assert!(mark_notified(&dir, "1.10.2")?);
    assert!(!mark_notified(&dir, "1.9.9")?);
    assert!(!should_notify(&dir, "1.10.2")?);
    assert!(!should_notify(&dir, "1.9.9")?);
    assert_eq!(fs::read_to_string(dir.join("notified"))?, "1.10.2");
    let stale = dir.join(format!(".island-{}.part", std::process::id()));
    fs::write(&stale, b"old")?;
    save(Kind::Setup, &dir, &setup, b"abc")?;
    assert_eq!(fs::read(stale)?, b"old");
    assert!(save(Kind::Setup, &dir, &setup, b"ab").is_err());
    assert!(save(Kind::Setup, &dir, &setup, b"abd").is_err());
    assert_eq!(fs::read(&path)?, b"abc");
    drop(publish);
    let zone = path.with_extension("exe:Zone.Identifier");
    {
        let _directory = package::lock_directory(&dir, false)?;
        let _files = verified_file(&path, &setup)?;
        assert!(fs::rename(&dir, dir.with_extension("moved")).is_err());
        assert!(fs::write(&path, b"xyz").is_err());
        assert!(fs::write(&zone, b"").is_err());
    }
    fs::write(&zone, b"ZoneId=0")?;
    assert!(verified_file(&path, &setup).is_err());
    fs::write(&zone, ZONE)?;
    fs::hard_link(&path, dir.join("other.exe"))?;
    assert!(verified_file(&path, &setup).is_err());
    fs::remove_file(dir.join("other.exe"))?;
    fs::write(&path, b"xyz")?;
    assert!(verified_file(&path, &setup).is_err());
    fs::remove_dir_all(dir)?;
    Ok(())
}
