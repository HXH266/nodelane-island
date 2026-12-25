//! 真实签名与 ZIP 往返。恶意内层也重新签名，避免只测到外层摘要不符。
#[allow(dead_code)]
#[path = "runtime/support.rs"]
mod support;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use island_script::{
    discover,
    package::{
        Error, Store, Verified, extract, pack, public_key, read_store, sha256, validate_id,
        verify_manifest, verify_package, verify_token, version,
    },
};
use ring::signature::Ed25519KeyPair;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Cursor, Read, Write},
};
use support::Fixture;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const SEED: [u8; 32] = [42; 32];
const SOURCE: &str = "--[=[\n==IslandPlugin==\n@id demo\n@version 1.2.3\n@api 1\n@name 示例\n==/IslandPlugin==\n]=]\nerror('不应执行')";
const PLUGIN: &str = "content/plugin.zip";

fn no_fetch(url: &str) -> Result<Vec<u8>, String> {
    panic!("unexpected screenshot request: {url}");
}

fn member(bytes: &[u8], name: &str) -> Vec<u8> {
    let mut zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut data = Vec::new();
    zip.by_name(name).unwrap().read_to_end(&mut data).unwrap();
    data
}

fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in files {
        out.start_file(name, SimpleFileOptions::default()).unwrap();
        out.write_all(data).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn png(pixel: u8) -> Vec<u8> {
    let mut data = Cursor::new(Vec::new());
    image::GrayImage::from_pixel(4, 2, image::Luma([pixel]))
        .write_to(&mut data, image::ImageFormat::Png)
        .unwrap();
    data.into_inner()
}

#[test]
fn single_file_plugins_are_reproducible_and_install_only_init_lua() {
    let f = Fixture::new();
    for id in ["demo", "another-id"] {
        let input = f.dir.join(format!("{id}.lua"));
        fs::write(&input, SOURCE.replace("@id demo", &format!("@id {id}"))).unwrap();
        let bytes = pack(&input, &SEED, no_fetch).unwrap();
        assert_eq!(bytes, pack(&input, &SEED, no_fetch).unwrap());
        let selected = verify_manifest(&member(&bytes, &format!("{id}.nuspec"))).unwrap();
        assert_eq!(selected.key, public_key(&SEED));
        assert_eq!(selected.release.id, id);
        assert_eq!(verify_token(&selected.token).unwrap(), selected);
        assert_eq!(verify_package(&bytes).unwrap(), selected);
        let dest = f.dir.join(id);
        fs::create_dir(&dest).unwrap();
        extract(&bytes, &selected, &dest).unwrap();
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 1);
        assert_eq!(
            fs::read(dest.join("init.lua")).unwrap(),
            fs::read(input).unwrap()
        );
    }
}

#[test]
fn directory_metadata_assets_and_native_modules_round_trip() {
    let f = Fixture::new();
    let dir = f.dir.join("plugins/demo");
    let sidecar = f.dir.join("plugins/demo.store");
    fs::create_dir_all(dir.join("资源/子目录")).unwrap();
    fs::create_dir(dir.join(".git")).unwrap();
    fs::write(dir.join(".git/config"), "private").unwrap();
    fs::write(dir.join(".env"), "secret").unwrap();
    fs::write(dir.join("signing.KEY"), SEED).unwrap();
    fs::write(f.dir.join("outside"), "private").unwrap();
    fs::hard_link(f.dir.join("outside"), dir.join("link")).unwrap();
    fs::write(dir.join("资源/依赖.dll"), b"\0binary").unwrap();
    let source = SOURCE.replace(
        "@name 示例",
        r#"@name 示例 & <演示> -- 注释
@author A & B
@description 测试 "引号"
@icon Timer
@license MIT OR Apache-2.0
@source https://example.org/org/demo?a=1&b=2
@tags 倒计时   tool
@min_host 0.1.0"#,
    );
    fs::write(dir.join("init.lua"), &source).unwrap();
    fs::write(dir.join("backup.bin"), SEED).unwrap();
    assert!(pack(&dir, &SEED, no_fetch).is_err());
    fs::remove_file(dir.join("backup.bin")).unwrap();
    fs::create_dir(&sidecar).unwrap();
    fs::write(sidecar.join("README.md"), "# 简介\r\n").unwrap();
    fs::write(
        sidecar.join("release-notes.md"),
        "\u{feff}- A & B\n- 修复 <列表>\r\n",
    )
    .unwrap();
    fs::write(sidecar.join("icon.png"), png(5)).unwrap();
    fs::write(
        sidecar.join("screenshots.json"),
        r#"[
        {"url":"https://img.example.org/1.png?v=2&fit=cover","alt":"第一张"},
        {"url":"https://img.example.org/2.png","alt":"第二张"}
    ]"#,
    )
    .unwrap();
    let mut calls = Vec::new();
    let bytes = pack(&dir, &SEED, |url| {
        calls.push(url.to_owned());
        Ok(png(calls.len() as u8))
    })
    .unwrap();
    assert_eq!(
        calls,
        [
            "https://img.example.org/1.png?v=2&fit=cover",
            "https://img.example.org/2.png"
        ]
    );
    let xml = String::from_utf8(member(&bytes, "demo.nuspec")).unwrap();
    assert!(xml.contains("<title>示例 &amp; &lt;演示&gt;</title>"));
    assert!(xml.contains("<license type=\"expression\">MIT OR Apache-2.0</license>"));
    assert!(xml.contains("<tags>island 倒计时 tool</tags>"));
    assert!(
        xml.contains(r#"<repository type="git" url="https://example.org/org/demo?a=1&amp;b=2""#)
    );
    assert!(xml.contains("<icon>store/icon.png</icon>"));
    assert!(xml.contains("<readme>store/README.md</readme>"));
    assert!(xml.contains("<releaseNotes>- A &amp; B\n- 修复 &lt;列表&gt;</releaseNotes>"));
    let v = verify_package(&bytes).unwrap();
    assert_eq!(v, verify_manifest(xml.as_bytes()).unwrap());
    let r = &v.release;
    let spec = discover(&f.dir).unwrap().plugins.remove(0);
    assert_eq!(r.name, spec.name);
    assert_eq!(r.author, spec.author);
    assert_eq!(r.license, spec.license);
    assert_eq!(r.tags, ["倒计时", "tool"]);
    assert_eq!(r.source, spec.source_url);
    assert_eq!(r.icon.as_deref(), Some("Timer"));
    assert_eq!(r.min_host.as_deref(), Some("0.1.0"));
    assert_eq!(r.sha256, sha256(&member(&bytes, PLUGIN)));
    assert_eq!(
        r.store.release_notes.as_deref(),
        Some("- A & B\n- 修复 <列表>")
    );
    assert_eq!(r.store.screenshots[0].url, calls[0]);
    assert_eq!(r.store.screenshots[0].alt, "第一张");
    assert_eq!(r.store.screenshots[1].sha256, sha256(&png(2)));
    let archive = ZipArchive::new(Cursor::new(&bytes)).unwrap();
    assert_eq!(archive.len(), 7);
    assert!(archive.index_for_name("[Content_Types].xml").is_some());
    assert!(archive.index_for_name("_rels/.rels").is_some());
    assert_eq!(read_store(&bytes, &v, "store/icon.png").unwrap(), png(5));
    assert_eq!(
        read_store(&bytes, &v, "store/README.md").unwrap(),
        "# 简介\r\n".as_bytes()
    );
    assert!(read_store(&bytes, &v, PLUGIN).is_err());
    assert!(read_store(&bytes, &v, "store/../demo.nuspec").is_err());
    let dest = f.dir.join("dest");
    fs::create_dir(&dest).unwrap();
    extract(&bytes, &v, &dest).unwrap();
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 2);
    assert_eq!(fs::read_to_string(dest.join("init.lua")).unwrap(), source);
    assert_eq!(fs::read(dest.join("资源/依赖.dll")).unwrap(), b"\0binary");
    assert!(dest.join("资源/子目录").is_dir());
}

#[test]
fn signed_store_icon_fills_the_conventional_in_plugin_logo_path() {
    let f = Fixture::new();
    let dir = f.dir.join("plugins/demo");
    let sidecar = f.dir.join("plugins/demo.store");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir(&sidecar).unwrap();
    let source = SOURCE.replace("@name 示例", "@name 示例\n@icon demo.store/icon.png");
    fs::write(dir.join("init.lua"), source).unwrap();
    fs::write(sidecar.join("icon.png"), png(7)).unwrap();

    let bytes = pack(&dir, &SEED, no_fetch).unwrap();
    let verified = verify_package(&bytes).unwrap();
    assert_eq!(
        verified.release.icon.as_deref(),
        Some("demo.store/icon.png")
    );
    assert_eq!(member(&bytes, "store/icon.png"), png(7));

    let dest = f.dir.join("dest");
    fs::create_dir(&dest).unwrap();
    extract(&bytes, &verified, &dest).unwrap();
    assert_eq!(fs::read(dest.join("demo.store/icon.png")).unwrap(), png(7));
}

#[test]
fn plugin_owned_logo_path_is_never_overwritten_by_the_store_icon() {
    let f = Fixture::new();
    let dir = f.dir.join("plugins/demo");
    let sidecar = f.dir.join("plugins/demo.store");
    fs::create_dir_all(dir.join("demo.store")).unwrap();
    fs::create_dir(&sidecar).unwrap();
    let source = SOURCE.replace("@name 示例", "@name 示例\n@icon demo.store/icon.png");
    fs::write(dir.join("init.lua"), source).unwrap();
    fs::write(dir.join("demo.store/icon.png"), png(9)).unwrap();
    fs::write(sidecar.join("icon.png"), png(7)).unwrap();

    let bytes = pack(&dir, &SEED, no_fetch).unwrap();
    let verified = verify_package(&bytes).unwrap();
    let dest = f.dir.join("dest");
    fs::create_dir(&dest).unwrap();
    extract(&bytes, &verified, &dest).unwrap();
    assert_eq!(fs::read(dest.join("demo.store/icon.png")).unwrap(), png(9));
}

#[test]
fn implicit_icon_directory_is_never_replaced_by_the_store_icon() {
    let f = Fixture::new();
    // 省略目录条目的 ZIP：`demo.store/icon.png/child` 隐式占用该目录名。
    let source = SOURCE.replace("@name 示例", "@name 示例\n@icon demo.store/icon.png");
    let inner = zip(&[
        ("init.lua", source.as_bytes()),
        ("demo.store/icon.png/child", b"x"),
    ]);
    let icon = png(7);
    let mut payload = claims(&inner);
    payload["icon"] = json!("demo.store/icon.png");
    payload["store"] = json!({
        "icon": { "path": "store/icon.png", "size": icon.len(), "sha256": sha256(&icon) }
    });
    let token = token("EdDSA", &payload);
    let xml = format!(
        r#"<?xml version="1.0"?>
<?island-release {token}?>
<package><metadata><id>demo</id><version>1.2.3</version>
<packageTypes><packageType name="IslandPlugin" /></packageTypes>
</metadata></package>"#
    );
    let bytes = zip(&[
        ("demo.nuspec", xml.as_bytes()),
        (PLUGIN, &inner),
        ("store/icon.png", &icon),
    ]);
    let verified = verify_package(&bytes).unwrap();
    let dest = f.dir.join("dest");
    fs::create_dir(&dest).unwrap();
    extract(&bytes, &verified, &dest).unwrap();
    assert_eq!(
        fs::read(dest.join("demo.store/icon.png/child")).unwrap(),
        b"x"
    );
    assert!(!dest.join("demo.store/icon.png").is_file());
}

#[test]
fn metadata_defaults_and_publication_rules_do_not_change_development_ids_or_versions() {
    let f = Fixture::new();
    let file = f.dir.join("plugins/demo.lua");
    fs::write(&file, SOURCE).unwrap();
    let bytes = pack(&file, &SEED, no_fetch).unwrap();
    let xml = String::from_utf8(member(&bytes, "demo.nuspec")).unwrap();
    assert!(xml.contains("<authors>未署名</authors>"));
    assert!(xml.contains("<description>示例</description>"));
    assert!(xml.contains("<tags>island</tags>"));
    let v = verify_package(&bytes).unwrap();
    assert_eq!(v.release.author, None);
    assert_eq!(v.release.description, None);
    assert_eq!(v.release.store, Store::default());
    assert!(read_store(&bytes, &v, "store/icon.png").is_err());
    for id in ["a", "abc-123-def", &"a".repeat(64)] {
        validate_id(id).unwrap();
    }
    for id in ["", "host", "Bad", "a.b", "a_b", "con", "com1", "../demo"] {
        assert!(validate_id(id).is_err(), "{id}");
    }
    for id in ["x--y", "x-", "-x", &"a".repeat(65)] {
        assert!(validate_id(id).is_err());
        fs::write(&file, SOURCE.replace("@id demo", &format!("@id {id}"))).unwrap();
        assert_eq!(discover(&f.dir).unwrap().plugins[0].id, id);
        assert!(pack(&file, &SEED, no_fetch).is_err());
    }
    assert!(version("1.10.0").unwrap() > version("1.9.11").unwrap());
    for s in [
        "1",
        "0.0",
        "01.0.0",
        "0.0.+1",
        "1.0.0.1",
        "0.0.4294967296",
        "1.0.0-beta",
    ] {
        assert!(version(s).is_err());
        fs::write(&file, SOURCE.replace("1.2.3", s)).unwrap();
        assert!(pack(&file, &SEED, no_fetch).is_err());
    }
    for bad in [
        "@min_host 01.2.3",
        "@source http://example.org",
        "@license Invalid-SPDX",
        "@tags ",
    ] {
        fs::write(&file, SOURCE.replace("@api 1", &format!("@api 1\n{bad}"))).unwrap();
        assert!(pack(&file, &SEED, no_fetch).is_err());
        assert_eq!(discover(&f.dir).unwrap().rejected[0].line, Some(6));
    }
}

#[test]
fn rejects_unsigned_substitutions_and_never_overwrites_the_callers_files() {
    let f = Fixture::new();
    let file = f.dir.join("demo.lua");
    fs::write(&file, SOURCE).unwrap();
    fs::create_dir(f.dir.join("demo.store")).unwrap();
    fs::write(f.dir.join("demo.store/README.md"), "original").unwrap();
    let bytes = pack(&file, &SEED, no_fetch).unwrap();
    let v = verify_package(&bytes).unwrap();
    let xml = String::from_utf8(member(&bytes, "demo.nuspec")).unwrap();
    let pi = format!("<?island-release {}?>", v.token);
    for changed in [
        xml.replace("IslandPlugin", "Dependency"),
        xml.replace("<id>demo", "<id>other"),
        xml.replace("1.2.3</version>", "1.2.4</version>"),
        xml.replace("<id>demo", "<id>demo</id><id>demo"),
        xml.replace(&pi, ""),
        xml.replace(&pi, &pi.repeat(2)),
        xml.replace(&pi, "")
            .replace("<metadata>", &format!("<metadata>{pi}")),
        xml.replace(&v.token, &format!("X{}", &v.token[1..])),
    ] {
        assert!(verify_manifest(changed.as_bytes()).is_err());
    }
    let (input, _) = v.token.rsplit_once('.').unwrap();
    assert!(verify_token(&format!("{input}.{}", B64.encode([0u8; 64]))).is_err());
    assert!(verify_token(&format!("{}=", v.token)).is_err());
    let inner = member(&bytes, PLUGIN);
    let wrong_readme = zip(&[
        ("demo.nuspec", xml.as_bytes()),
        (PLUGIN, &inner),
        ("store/README.md", b"tampered"),
    ]);
    assert!(verify_package(&wrong_readme).is_err());
    assert!(read_store(&wrong_readme, &v, "store/README.md").is_err());
    let mut changed = inner;
    changed[0] ^= 1;
    let wrong_zip = zip(&[
        ("demo.nuspec", xml.as_bytes()),
        (PLUGIN, &changed),
        ("store/README.md", b"original"),
    ]);
    assert!(
        verify_package(&wrong_zip)
            .unwrap_err()
            .to_string()
            .contains("摘要")
    );
    let dest = f.dir.join("dest");
    assert!(extract(&bytes, &v, &dest).is_err());
    assert!(!dest.exists());
    fs::create_dir(&dest).unwrap();
    let other = pack(&file, &[0; 32], no_fetch).unwrap();
    assert!(extract(&other, &v, &dest).is_err());
    assert!(read_store(&other, &v, "store/README.md").is_err());
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
    fs::write(dest.join("marker"), "keep").unwrap();
    assert!(extract(&bytes, &v, &dest).is_err());
    assert_eq!(fs::read_to_string(dest.join("marker")).unwrap(), "keep");
    assert!(!dest.join("init.lua").exists());
}

#[test]
fn rejects_local_or_invalid_screenshots_before_publication() {
    let f = Fixture::new();
    let file = f.dir.join("demo.lua");
    fs::write(&file, SOURCE).unwrap();
    fs::create_dir(f.dir.join("demo.store")).unwrap();
    let shots = f.dir.join("demo.store/screenshots.json");
    for url in [
        "http://img.example.org/1.png",
        "https://user:pass@img.example.org/",
        "https://img.example.org/1.png?v=2#preview",
        "https://img.example.org:0/1.png",
        "https://localhost./",
        "https://127.1/",
        "https://0x7f000001/",
        "https://10.1.2.3/",
        "https://169.254.1.1/",
        "https://[::1]/",
        "https://[::ffff:192.168.1.1]/",
        "https://server.local/",
    ] {
        fs::write(&shots, json!([{"url":url, "alt":"示例"}]).to_string()).unwrap();
        assert!(pack(&file, &SEED, no_fetch).is_err(), "{url}");
    }
    fs::write(
        &shots,
        r#"[{"url":"https://img.example.org/1","alt":" " }]"#,
    )
    .unwrap();
    assert!(pack(&file, &SEED, no_fetch).is_err());
    fs::write(
        &shots,
        r#"[{"url":"https://img.example.org/1","alt":"示例"}]"#,
    )
    .unwrap();
    assert!(matches!(
        pack(&file, &SEED, |_| Err("offline".into())),
        Err(Error::Fetch(_))
    ));
    assert!(pack(&file, &SEED, |_| Ok(b"<html>".to_vec())).is_err());
    assert!(pack(&file, &SEED, |_| Ok(vec![0; 8 * 1024 * 1024 + 1])).is_err());
}

fn claims(inner: &[u8]) -> Value {
    json!({
        "schema":1, "role":"plugin", "id":"demo", "version":"1.2.3", "api":1,
        "name":"示例", "size":inner.len(), "sha256":sha256(inner),
        "future_display_field":true
    })
}

// 用独立构造的 JWS 覆盖新展示字段、缺省 store，以及合法签名下的不合法声明。
fn token(alg: &str, claims: &Value) -> String {
    let key = Ed25519KeyPair::from_seed_unchecked(&SEED).unwrap();
    let protected = json!({"alg":alg,"jwk":{"kty":"OKP","crv":"Ed25519","x":public_key(&SEED)}});
    let input = format!(
        "{}.{}",
        B64.encode(protected.to_string()),
        B64.encode(claims.to_string())
    );
    format!("{input}.{}", B64.encode(key.sign(input.as_bytes())))
}

fn signed(inner: &[u8]) -> (Vec<u8>, Verified) {
    let token = token("EdDSA", &claims(inner));
    let xml = format!(
        r#"<?xml version="1.0"?>
<?island-release {token}?>
<package><metadata><id>demo</id><version>1.2.3</version>
<packageTypes><packageType name="IslandPlugin" /></packageTypes>
</metadata></package>"#
    );
    let verified = verify_manifest(xml.as_bytes()).unwrap();
    (
        zip(&[("demo.nuspec", xml.as_bytes()), (PLUGIN, inner)]),
        verified,
    )
}

#[test]
fn valid_signature_alone_does_not_authorize_invalid_claims_or_different_header() {
    let inner = zip(&[("init.lua", SOURCE.as_bytes())]);
    let (bytes, selected) = signed(&inner);
    assert_eq!(verify_package(&bytes).unwrap(), selected);
    assert_eq!(selected.release.store, Store::default());
    assert_eq!(
        sha256(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert!(verify_token(&token("none", &claims(&inner))).is_err());
    for (field, value) in [
        ("role", json!("app")),
        ("schema", json!(2)),
        ("id", json!("host")),
        ("api", json!(0)),
        ("min_host", json!("1.0")),
        ("size", json!(u64::MAX)),
        ("sha256", json!("abc")),
        ("store", json!({"release_notes":"x".repeat(16 * 1024 + 1)})),
        (
            "store",
            json!({"icon":{"path":"../icon.png","size":1,"sha256":sha256(&[0])}}),
        ),
        (
            "store",
            json!({"screenshots":[{"url":"https://[::1]","alt":"x","size":1,"sha256":sha256(&[0])}]}),
        ),
    ] {
        let mut payload = claims(&inner);
        payload[field] = value;
        assert!(verify_token(&token("EdDSA", &payload)).is_err(), "{field}");
    }
    for changed in [
        SOURCE.replace("示例", "别名"),
        SOURCE.replace("demo", "other"),
        SOURCE.replace("@api 1", "@api 1\n@license MIT"),
        SOURCE.replace(
            "==/IslandPlugin==",
            "==/IslandPlugin==\n==Settings==\nbroken =\n==/Settings==",
        ),
    ] {
        let (bytes, _) = signed(&zip(&[("init.lua", changed.as_bytes())]));
        assert!(
            verify_package(&bytes)
                .unwrap_err()
                .to_string()
                .contains("Header")
        );
    }
}

#[test]
fn signed_unsafe_windows_paths_fail_before_any_write() {
    let f = Fixture::new();
    let dest = f.dir.join("plugins");
    for name in [
        "../outside",
        "x/../../outside",
        "x/./y",
        "x//y",
        "C:/bad",
        "/absolute",
        r"\\host\share",
        r"a\..\outside",
        "file:stream",
        "nul.txt",
        "cOn .lua",
        "LPT²",
        "com9.log",
        "conout$",
        "alias.",
        "alias ",
        "LONGFI~1.TXT",
        "init.LUA",
        "init.lua/child",
        "assets/b",
    ] {
        let inner = zip(&[
            ("init.lua", SOURCE.as_bytes()),
            ("Assets/a", b"a"),
            (name, b"x"),
        ]);
        let (bytes, v) = signed(&inner);
        assert!(verify_package(&bytes).is_err(), "{name}");
        assert!(extract(&bytes, &v, &dest).is_err(), "{name}");
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
    }
    assert!(!f.dir.join("outside").exists());
}

#[test]
fn rejects_links_duplicate_names_zip_header_disagreement_and_expansion_limits() {
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    out.start_file("init.lua", SimpleFileOptions::default())
        .unwrap();
    out.write_all(SOURCE.as_bytes()).unwrap();
    out.add_symlink("link", "../outside", SimpleFileOptions::default())
        .unwrap();
    let link = out.finish().unwrap().into_inner();
    assert!(verify_package(&signed(&link).0).is_err());

    let original = zip(&[("init.lua", SOURCE.as_bytes()), ("evil.lua", b"x")]);
    let mut different = original.clone();
    let mut reader = ZipArchive::new(Cursor::new(&original)).unwrap();
    let entry = reader.by_name("evil.lua").unwrap();
    let local = entry.header_start() as usize;
    let central = entry.central_header_start() as usize;
    drop(entry);
    // ZIP 固定头中本地文件名从 30、中央目录文件名从 46 开始。
    different[local + 30..local + 34].copy_from_slice(b"init");
    assert!(verify_package(&signed(&different).0).is_err());
    different[central + 46..central + 50].copy_from_slice(b"init");
    assert!(verify_package(&signed(&different).0).is_err());
    let mut reparse = original.clone();
    reparse[central + 39] |= 0x04;
    assert!(verify_package(&signed(&reparse).0).is_err());
    let mut huge = original;
    huge[local + 22..local + 26].copy_from_slice(&u32::MAX.to_le_bytes());
    huge[central + 24..central + 28].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(verify_package(&signed(&huge).0).is_err());
    let mut source = SOURCE.to_owned();
    source.push_str(&" ".repeat(4 * 1024 * 1024));
    let bomb = zip(&[("init.lua", source.as_bytes())]);
    assert!(
        verify_package(&signed(&bomb).0)
            .unwrap_err()
            .to_string()
            .contains("超限")
    );
    assert!(verify_package(b"not a zip").is_err());
    assert!(verify_manifest(&vec![b'x'; 256 * 1024 + 1]).is_err());
    let mut many = ZipWriter::new(Cursor::new(Vec::new()));
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    many.start_file("init.lua", stored).unwrap();
    many.write_all(SOURCE.as_bytes()).unwrap();
    for i in 0..2048 {
        many.start_file(i, stored).unwrap();
    }
    let inner = many.finish().unwrap().into_inner();
    assert!(
        verify_package(&signed(&inner).0)
            .unwrap_err()
            .to_string()
            .contains("条目过多")
    );
}

#[test]
fn extracts_through_a_directory_link_at_or_above_the_install_directory() {
    let f = Fixture::new();
    let result = std::process::Command::new("cmd.exe")
        .current_dir(&f.dir)
        .args(["/d", "/c", "mklink", "/j", "junction", "plugins"])
        .output()
        .unwrap();
    assert!(result.status.success());
    let (bytes, v) = signed(&zip(&[("init.lua", SOURCE.as_bytes())]));
    let link = f.dir.join("junction");
    let real = f.dir.join("plugins");
    extract(&bytes, &v, &link).unwrap();
    assert_eq!(fs::read_to_string(real.join("init.lua")).unwrap(), SOURCE);
    assert!(extract(&bytes, &v, &link).is_err());

    let staging = link.join("staging");
    fs::create_dir(&staging).unwrap();
    extract(&bytes, &v, &staging).unwrap();
    let init = real.join("staging/init.lua");
    assert_eq!(fs::read_to_string(init).unwrap(), SOURCE);
}
