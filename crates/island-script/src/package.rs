//! 插件发行包：同一份 `.nuspec` 用于发现和安装，`.island` 与 `.nupkg` 字节相同。

mod archive;
mod files;
mod manifest;
mod store;

pub use archive::read_distribution;
pub(crate) use files::read_file as read_limited;
pub use files::{lock_destination, lock_directory, lock_file, move_new, read_locked, replace_file};
pub use manifest::{verify_manifest, verify_token};
pub use store::public_https_url;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use island_core::{activity::HOST_ALERT_CHANNEL, prefs::PluginIcon};
pub use island_http::sha256;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs::File, io::Read, path::Path};
use url::Url;

type Files = BTreeMap<String, Vec<u8>>;

const MIB: u64 = 1024 * 1024;
/// 完整 `.island` / `.nupkg` 的字节上限，供下载和本地导入在读入前限流。
pub const MAX_PACKAGE: u64 = 64 * MIB;
const MAX_MANIFEST: u64 = 256 * 1024;
const MAX_ENTRIES: usize = 2048;
const MAX_EXPANDED: u64 = 128 * MIB;
const MAX_SCRIPT: u64 = 4 * MIB;
const PLUGIN_ZIP: &str = "content/plugin.zip";
const ENTRY: &str = "init.lua";
const ICON: &str = "store/icon.png";
const README: &str = "store/README.md";

/// 本地导入、随包初装和 CLI 共用同一读取上限，读取期间文件变大也不能越界。
pub fn read_file(path: &Path) -> Result<Vec<u8>, Error> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("island"))
    {
        return Err(Error::Invalid("请选择 .island 文件"));
    }
    let file = File::open(path)?;
    if file.metadata()?.len() > MAX_PACKAGE {
        return Err(Error::Invalid("插件包过大"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_PACKAGE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_PACKAGE {
        return Err(Error::Invalid("插件包过大"));
    }
    Ok(bytes)
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("插件包路径无效或冲突：{0:?}")]
    Path(String),
    #[error("插件包 I/O 失败：{0}")]
    Io(#[from] std::io::Error),
    #[error("插件 ZIP 无效：{0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("插件清单 XML 无效：{0}")]
    Xml(#[from] roxmltree::Error),
    #[error("插件清单 JSON 无效：{0}")]
    Json(#[from] serde_json::Error),
    #[error("插件 Header 无效：{0}")]
    Header(#[from] crate::DiscoveryError),
    #[error("获取截图失败：{0}")]
    Fetch(String),
    #[error("商店图片无效：{0}")]
    Image(#[from] image::ImageError),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verified {
    pub release: Release,
    /// Ed25519 公钥，base64url 无填充，用于隔离凭据。
    pub key: String,
    /// 原始 JWS Compact，锁定选中的发行包。
    pub token: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub id: String,
    pub version: String,
    pub name: String,
    pub api: u32,
    /// `content/plugin.zip` 原始字节数和摘要。
    pub size: u64,
    pub sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default)]
    pub store: Store,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Store {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<Asset>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub readme: Option<Asset>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub screenshots: Vec<Screenshot>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Screenshot {
    pub url: String,
    pub alt: String,
    pub size: u64,
    pub sha256: String,
}

/// 发布、下架和受管安装共用短 ID 规则。
pub fn validate_id(id: &str) -> Result<(), Error> {
    if id == HOST_ALERT_CHANNEL
        || id.len() > 64
        || id.split('-').any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
    {
        return Err(Error::Invalid("插件发布 ID 无效"));
    }
    // ID 也会作为 Windows 安装目录名和 .nuspec 主文件名。
    files::validate_path(id)
}

/// 仅接受规范十进制三段版本，比较时按数字排序。
pub fn version(s: &str) -> Result<[u32; 3], Error> {
    let invalid = || Error::Invalid("版本须为规范十进制三段整数");
    let mut parts = s.split('.');
    let mut numbers = [0; 3];
    for number in &mut numbers {
        let part = parts.next().ok_or_else(invalid)?;
        if part.starts_with('+') || (part.starts_with('0') && part.len() > 1) {
            return Err(invalid());
        }
        *number = part.parse().map_err(|_| invalid())?;
    }
    if parts.next().is_some() {
        return Err(invalid());
    }
    Ok(numbers)
}

/// 在线清单、本地包和实际加载共用宿主兼容性判定，避免降级后启动过新的插件。
pub fn incompatibility(api: u32, min_host: Option<&str>) -> Option<String> {
    if api != 1 {
        return Some(format!("需要插件 API {api}，当前为 1"));
    }
    let required = min_host?;
    let host = version(env!("CARGO_PKG_VERSION")).expect("工作区使用三段版本");
    (!version(required).is_ok_and(|v| v <= host))
        .then(|| format!("需要 NodeLane Island {required} 或更高版本"))
}

fn key_pair(seed: &[u8; 32]) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(seed).expect("Ed25519 accepts every 32-byte seed")
}

pub fn public_key(seed: &[u8; 32]) -> String {
    URL_SAFE_NO_PAD.encode(key_pair(seed).public_key())
}

fn text(bytes: &[u8]) -> Result<&str, Error> {
    str::from_utf8(bytes).map_err(|_| Error::Invalid("插件文本必须使用 UTF-8"))
}

fn https(value: &str) -> Option<Url> {
    // URL 解析器会自动修复反斜杠、空白及缺失的斜杠，传给回调的原文也须无歧义。
    let (scheme, rest) = value.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if !scheme.eq_ignore_ascii_case("https")
        || authority.is_empty()
        || authority.contains('@')
        || value.contains(['\\', '#'])
        || value.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    Url::parse(value)
        .ok()
        .filter(|url| url.has_host() && url.port() != Some(0))
}

pub(crate) fn validate_field(key: &str, value: &str) -> Result<(), Error> {
    match key {
        "@min_host" if version(value).is_err() => Err(Error::Invalid("@min_host 须为三段版本")),
        "@source" if https(value).is_none() => Err(Error::Invalid("@source 须为 HTTPS 仓库链接")),
        "@license" if spdx::Expression::parse(value).is_err() => {
            Err(Error::Invalid("@license 须为 SPDX 许可表达式"))
        }
        _ => Ok(()),
    }
}

fn check_digest(size: u64, hash: &str, max: u64) -> Result<(), Error> {
    if !(1..=max).contains(&size)
        || hash.len() != 64
        || !hash
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err(Error::Invalid("文件大小或 SHA-256 摘要无效"));
    }
    Ok(())
}

impl Release {
    fn from_header(plugin: &Files, size: u64, sha256: String, store: Store) -> Result<Self, Error> {
        let entry = plugin
            .get(ENTRY)
            .ok_or(Error::Invalid("插件包缺少 init.lua"))?;
        let spec = crate::discovery::package_header(text(entry)?)?;
        Ok(Self {
            id: spec.id,
            version: spec.version,
            name: spec.name,
            api: spec.api,
            author: spec.author,
            description: spec.description,
            icon: spec.icon_text,
            min_host: spec.min_host,
            license: spec.license,
            source: spec.source_url,
            tags: spec.tags,
            size,
            sha256,
            store,
        })
    }

    fn validate(&self) -> Result<(), Error> {
        validate_id(&self.id)?;
        version(&self.version)?;
        if self.api == 0 || self.name.trim().is_empty() {
            return Err(Error::Invalid("插件名称或 API 主版本无效"));
        }
        for (key, value) in [
            ("@license", &self.license),
            ("@source", &self.source),
            ("@min_host", &self.min_host),
        ] {
            if let Some(value) = value {
                validate_field(key, value)?;
            }
        }
        if self
            .tags
            .iter()
            .any(|tag| tag.is_empty() || tag.contains(char::is_whitespace))
        {
            return Err(Error::Invalid("@tags 须为空格分隔的标签"));
        }
        if let Some(icon) = &self.icon {
            match PluginIcon::parse(icon) {
                None => return Err(Error::Invalid("插件 @icon 无效")),
                Some(PluginIcon::Asset(_)) => files::validate_path(&icon.replace('\\', "/"))?,
                Some(PluginIcon::Symbol(_)) => {}
            }
        }
        check_digest(self.size, &self.sha256, MAX_PACKAGE)?;
        self.store.validate()
    }
}

fn envelope(bytes: &[u8], expected: Option<&Verified>) -> Result<(Verified, Files), Error> {
    let package = archive::read_package(bytes)?;
    let mut manifests = package.iter().filter(|(name, _)| name.ends_with(".nuspec"));
    let (Some((name, xml)), None) = (manifests.next(), manifests.next()) else {
        return Err(Error::Invalid("插件包必须包含唯一的 .nuspec"));
    };
    let verified = verify_manifest(xml)?;
    let release = &verified.release;
    if *name != format!("{}.nuspec", release.id) || expected.is_some_and(|v| v != &verified) {
        return Err(Error::Invalid("插件包与选中的签名清单不符"));
    }
    release.store.verify_files(&package)?;
    let zip = package
        .get(PLUGIN_ZIP)
        .ok_or(Error::Invalid("缺少 content/plugin.zip"))?;
    // 先核对原始 ZIP 再展开；不能只核对入口而漏掉 DLL、资源和其他 Lua 文件。
    if zip.len() as u64 != release.size || sha256(zip) != release.sha256 {
        return Err(Error::Invalid("插件 ZIP 大小或摘要不符"));
    }
    Ok((verified, package))
}

/// 只返回签名清单中声明的包内商店资料，不展开插件 ZIP。
pub fn read_store(bytes: &[u8], verified: &Verified, path: &str) -> Result<Vec<u8>, Error> {
    if !matches!(path, ICON | README) {
        return Err(Error::Path(path.into()));
    }
    let (_, mut package) = envelope(bytes, Some(verified))?;
    package
        .remove(path)
        .ok_or(Error::Invalid("插件包未提供该商店资料"))
}

fn unpack_plugin(verified: &Verified, package: &Files) -> Result<Files, Error> {
    let release = &verified.release;
    let plugin = archive::read_plugin(&package[PLUGIN_ZIP])?;
    let header = Release::from_header(
        &plugin,
        release.size,
        release.sha256.clone(),
        release.store.clone(),
    )?;
    if header != *release {
        return Err(Error::Invalid("init.lua Header 与签名清单不符"));
    }
    Ok(plugin)
}

fn unpack(bytes: &[u8], expected: Option<&Verified>) -> Result<(Verified, Files), Error> {
    let (verified, package) = envelope(bytes, expected)?;
    let plugin = unpack_plugin(&verified, &package)?;
    Ok((verified, plugin))
}

/// 插件以 `<id>.store/icon.png` 读取随包商店图标；ZIP 未携带该文件时用已验签的
/// `store/icon.png` 补齐，其他缺失资源和插件自带文件都不受影响。
fn mirror_store_icon(release: &Release, package: &Files, plugin: &mut Files) {
    let Some(PluginIcon::Asset(icon)) = release.icon.as_deref().and_then(PluginIcon::parse) else {
        return;
    };
    let dir = format!("{}.store", release.id);
    if !icon
        .replace('\\', "/")
        .eq_ignore_ascii_case(&format!("{dir}/icon.png"))
    {
        return;
    }
    let Some(bytes) = package.get(ICON) else {
        return;
    };
    // 插件自带的同名文件优先；普通文件占用目录名时也不改名制造歧义。
    let mut folder = None;
    for name in plugin.keys() {
        let Some((head, rest)) = name.split_once('/') else {
            if name.eq_ignore_ascii_case(&dir) {
                return;
            }
            continue;
        };
        if !head.eq_ignore_ascii_case(&dir) {
            continue;
        }
        // 同名文件、显式目录条目和 `icon.png/...` 后代都算插件自己占用：ZIP 可省略
        // 目录条目，只看精确名字会漏掉隐式目录，补出同名文件后解包即失败。
        if rest.eq_ignore_ascii_case("icon.png")
            || rest
                .split_once('/')
                .is_some_and(|(leaf, _)| leaf.eq_ignore_ascii_case("icon.png"))
        {
            return;
        }
        folder.get_or_insert_with(|| format!("{head}/"));
    }
    let folder = folder.unwrap_or_else(|| format!("{dir}/"));
    plugin.insert(format!("{folder}icon.png"), bytes.clone());
}

pub fn verify_package(bytes: &[u8]) -> Result<Verified, Error> {
    unpack(bytes, None).map(|(verified, _)| verified)
}

/// 调用方创建并独占空的安装目录，失败时由调用方清理。
pub fn extract(bytes: &[u8], expected: &Verified, dest: &Path) -> Result<(), Error> {
    let (verified, package) = envelope(bytes, Some(expected))?;
    let mut plugin = unpack_plugin(&verified, &package)?;
    mirror_store_icon(&verified.release, &package, &mut plugin);
    files::install(plugin, dest)
}

/// `fetch` 负责匿名 HTTPS 请求、禁用跳转和下载限额。
pub fn pack(
    input: &Path,
    seed: &[u8; 32],
    fetch: impl FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<Vec<u8>, Error> {
    let (plugin, sidecar) = files::collect(input)?;
    // 即使误把原始签名种子换了文件名放到插件目录，也不能随包发布。
    if plugin.values().any(|bytes| bytes == seed) {
        return Err(Error::Invalid("请将签名种子移出插件目录"));
    }
    let zip = archive::encode(&plugin)?;
    let mut release =
        Release::from_header(&plugin, zip.len() as u64, sha256(&zip), Store::default())?;
    drop(plugin);
    release.validate()?;
    let mut package = Files::new();
    package.insert(PLUGIN_ZIP.into(), zip);
    release.store = store::collect(&sidecar, &mut package, fetch)?;
    manifest::add(&mut package, release, seed)?;
    archive::encode(&package)
}
