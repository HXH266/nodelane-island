use super::*;
use island::feed;

fn parse(args: &[&str]) -> Result<Command> {
    args::parse(args.iter().map(Into::into))
}

#[test]
fn login_and_publish_use_the_same_normalized_source() -> Result<()> {
    let Command::Login(Target::Source(source)) = parse(&[
        "login",
        "--source",
        "https://EXAMPLE.invalid:443/feeds/plugins/",
    ])?
    else {
        panic!("expected login")
    };
    let Command::Publish {
        source: index,
        input,
        key,
    } = parse(&[
        "publish",
        "--key",
        "测试.seed",
        "--source",
        "https://example.invalid/feeds/plugins/v3/index.json",
    ])?
    else {
        panic!("expected publish")
    };
    assert_eq!(input, Path::new("."));
    assert_eq!(key.as_deref(), Some(Path::new("测试.seed")));
    assert_eq!(api_slot(&index), api_slot(&source));
    let other = feed::normalize("https://example.invalid/feeds/lab")?;
    assert_ne!(api_slot(&index), api_slot(&other));
    Ok(())
}

#[test]
fn credentials_are_isolated_even_on_the_same_origin() -> Result<()> {
    let Command::Login(login) = parse(&["login", "--portal", "https://EXAMPLE.org:443/"])? else {
        panic!("expected portal login")
    };
    let Command::Submit {
        portal, source_zip, ..
    } = parse(&[
        "submit",
        "demo.island",
        "--source-zip",
        "源码.zip",
        "--portal",
        "https://example.org",
    ])?
    else {
        panic!("expected submit")
    };
    assert_eq!(source_zip.as_deref(), Some(Path::new("源码.zip")));
    assert_eq!(api_slot(login.url()), api_slot(portal.origin()));
    assert_ne!(
        api_slot(login.url()),
        api_slot(&feed::normalize(login.url())?)
    );
    let Command::Status(default) = parse(&["status"])? else {
        panic!("expected status")
    };
    assert_eq!(default.origin(), "https://island-dev.nodelane.net");
    Ok(())
}

#[test]
fn invalid_commands_do_not_echo_values() {
    for args in [
        &["login", "--api-key=not-a-real-key"][..],
        &[
            "login",
            "--source",
            "https://example.org",
            "--portal",
            "https://example.org",
        ],
        &["login", "--portal", "https://not-a-real-key@example.org"],
        &["login", "--portal", "http://example.org"],
        &["submit", "demo.island", "--source", "https://example.org"],
        &[
            "submit",
            "demo.island",
            "--source-zip",
            "a.zip",
            "--source-zip",
            "b.zip",
        ],
        &[
            "publish",
            "demo.island",
            "--source",
            "https://example.org",
            "--source-zip",
            "a.zip",
        ],
        &["submit", "--portal", "https://example.org"],
        &["status", "--portal", "https://example.org/feeds/a/.."],
        &["screenshot", "demo.png"],
        &["publish", "--portal", "https://example.org"],
        &[
            "login",
            "--source",
            "https://not-a-real-key@example.invalid",
        ],
        &["publish", "timer.island"],
        &["pack", "--key", "--output", "file"],
        &["pack", "--key", "a", "--key", "b"],
        &["pack", "a", "b"],
        &["verify"],
        &["verify", "a.island", "b.island"],
        &["verify", "a.island", "--source", "https://example.invalid"],
        &["verify", "a.island", "--key", "file"],
        &["unlist", "timer", "--source", "https://example.invalid"],
        &[
            "unlist",
            "Timer",
            "1.0.0",
            "--source",
            "https://example.invalid",
        ],
        &[
            "unlist",
            "timer",
            "1.0.01",
            "--source",
            "https://example.invalid",
        ],
    ] {
        let Err(error) = parse(args) else {
            panic!("accepted invalid arguments")
        };
        assert!(!error.to_string().contains("not-a-real-key"));
    }
}

#[test]
fn screenshot_conflict_skips_upload_and_failure_releases_path() -> Result<()> {
    let path = std::env::temp_dir().join(format!("island-shots-{}.json", std::process::id()));
    let failed = save_new(&path, || -> Result<String> {
        anyhow::bail!("上传失败")
    });
    assert_eq!(failed.unwrap_err().to_string(), "上传失败");
    assert!(!path.exists());
    save_new(&path, || Ok("原有清单"))?;
    assert!(save_new(&path, || -> Result<String> { panic!("不应上传") }).is_err());
    assert_eq!(fs::read_to_string(&path)?, "原有清单");
    fs::remove_file(path)?;
    Ok(())
}

#[test]
fn explicit_seed_round_trip_and_readback() -> Result<()> {
    // 只使用隔离目录中的测试种子，不访问用户凭据或外部源。
    let root = std::env::temp_dir().join(format!("island-cli-test-{}", std::process::id()));
    fs::create_dir(&root)?;
    let plugin = root.join("demo");
    fs::create_dir(&plugin)?;
    let script = plugin.join("init.lua");
    fs::write(
        &script,
        "--[[\n==IslandPlugin==\n@id demo\n@name 示例\n@version 1.2.3\n@api 1\n==/IslandPlugin==\n]]",
    )?;
    let key = root.join("fixture.seed");
    for len in [31, 33] {
        fs::write(&key, vec![0; len])?;
        assert!(pack(&script, Some(&key)).is_err());
    }

    fs::write(&key, [7; 32])?;
    let data = pack(&script, Some(&key))?;
    let local = package::verify_package(&data)?;
    assert_eq!(local.key, package::public_key(&[7; 32]));
    let file = save_package(&data, Some(root.join("mirror.ISLAND")))?;
    assert_eq!(publish_data(&file, None)?, data);
    assert!(save_package(&data, Some(key.clone())).is_err());
    assert_eq!(fs::read(&key)?, [7; 32]);

    let from_dir = || -> Result<package::Verified> {
        let data = publish_data(&plugin, Some(&key))?;
        Ok(package::verify_package(&data)?)
    };
    confirm(&local, &from_dir()?)?;
    // 展示资料变化不改变插件 ZIP 摘要，仍须按不同发行包拒绝。
    let store = root.join("demo.store");
    fs::create_dir(&store)?;
    fs::write(store.join("README.md"), "新的介绍")?;
    let changed = from_dir()?;
    assert_eq!(local.release.sha256, changed.release.sha256);
    assert!(confirm(&local, &changed).is_err());
    fs::write(&key, [8; 32])?;
    assert!(confirm(&changed, &from_dir()?).is_err());

    let misplaced = plugin.join("data.bin");
    fs::rename(&key, &misplaced)?;
    assert!(pack(&plugin, Some(&misplaced)).is_err());
    fs::remove_dir_all(root)?;
    Ok(())
}
