//! 宿主与 ZIP 更新程序分别验证同一份签名清单。偏好进程不能指定来源或目标路径。
pub mod zip;

use anyhow::{Context, Result, ensure};
use island_core::prefs::window::{AppUpdate, Installer, UpdateStage};
use island_script::package;
use island_win::{named_objects::Event, registry::CurrentUserKey};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;
use std::{
    fs,
    io::Write,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const PUBLIC_KEY: &str = include_str!("../update-key.hex");
pub const ZONE: &[u8] = b"[ZoneTransfer]\r\nZoneId=3\r\n";
pub const MAX_INDEX: u64 = 64 << 10;

pub fn host_dir(exe: &Path) -> Result<&Path> {
    ensure!(
        exe.file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("island.exe")),
        "无效的宿主"
    );
    exe.parent().context("找不到程序目录")
}

/// 随包初装和 ZIP 更新只接受 plugins/ 直属的规范包名。
pub fn bundled_plugin(path: &str) -> Result<Option<(&str, &str)>> {
    let Some(name) = path
        .strip_prefix("plugins/")
        .and_then(|s| s.strip_suffix(".island"))
    else {
        return Ok(None);
    };
    let (id, version) = name
        .rsplit_once('-')
        .context("发行清单中的插件文件名无效")?;
    package::validate_id(id)?;
    package::version(version)?;
    Ok(Some((id, version)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Setup,
    Zip,
}

impl Kind {
    pub fn filename(self, version: &str) -> String {
        let suffix = match self {
            Self::Setup => "-setup.exe",
            Self::Zip => ".zip",
        };
        format!("Island-{version}-windows-x64{suffix}")
    }

    pub fn parse(
        self,
        bytes: &[u8],
        current: &str,
        key: &str,
    ) -> Result<(AppUpdate, Option<String>)> {
        let manifest: Manifest = serde_json::from_slice(bytes).context("更新清单格式无效")?;
        ensure!(
            manifest.schema == 1 && manifest.channel == "stable",
            "不支持的更新协议或渠道"
        );
        let Some(release) = manifest.latest else {
            return Ok((AppUpdate::Unpublished, None));
        };
        // 旧清单只有安装包。ZIP 版绝不能回退到安装程序，也不能套用另一目标的签名。
        let (target, value) = match self {
            Self::Setup => (
                "windows-x64",
                release.targets.setup.context("缺少安装版更新目标")?,
            ),
            Self::Zip => match release.targets.zip {
                Some(zip) => ("windows-x64-zip", zip),
                None => return Ok((AppUpdate::Unpublished, None)),
            },
        };
        // 只解释当前发行类型；另一目标的字段变化不影响本版验签。
        let Target::Valid(package) = value else {
            anyhow::bail!("更新目标格式无效");
        };
        let version = release.version;
        let number = package::version(&version)?;
        ensure!(
            release
                .published_at
                .parse::<toml::value::Datetime>()
                .is_ok_and(|d| d.offset.is_some()),
            "发布时间无效"
        );
        ensure!(
            number.iter().all(|&n| n <= u16::MAX.into()) && (1..=128 << 20).contains(&package.size),
            "更新包版本或大小无效"
        );
        hex::<32>(&package.sha256)?;
        // 与 scripts/update-manifest.py 共用紧凑 UTF-8 JSON 数组，签名不依赖对象键顺序。
        let message = serde_json::to_vec(&(
            "app",
            1,
            "stable",
            &version,
            release.published_at,
            &release.notes,
            target,
            &package.url,
            package.size,
            &package.sha256,
        ))?;
        verify_signature(key, &message, &package.signature).context("更新清单签名无效")?;
        if number <= package::version(current)? {
            return Ok((AppUpdate::Current, None));
        }
        // 分流只改变取包位置；签名原文、目标、大小和摘要不变，旧宿主仍用 url。
        let url = package.download_url.unwrap_or(package.url);
        let installer = Installer {
            version,
            size: package.size,
            sha256: package.sha256,
        };
        Ok((
            AppUpdate::Available(installer, release.notes.into(), UpdateStage::Offered),
            Some(url),
        ))
    }
}

#[derive(Deserialize)]
struct Manifest {
    schema: u32,
    channel: String,
    // 只有显式的 null 表示尚未首发，缺字段是无效响应。
    #[serde(deserialize_with = "Option::deserialize")]
    latest: Option<Release>,
}

#[derive(Deserialize)]
struct Release {
    version: String,
    published_at: String,
    notes: String,
    targets: Targets,
}

#[derive(Deserialize)]
struct Targets {
    #[serde(rename = "windows-x64")]
    setup: Option<Target>,
    #[serde(rename = "windows-x64-zip")]
    zip: Option<Target>,
}

// 保留对签名字段重复的拒收，避免中转 JSON 对象时后值悄悄覆盖前值。
#[derive(Deserialize)]
#[serde(untagged)]
enum Target {
    Valid(Package),
    Invalid(serde::de::IgnoredAny),
}

#[derive(Deserialize)]
struct Package {
    url: String,
    #[serde(rename = "downloadUrl")]
    download_url: Option<String>,
    size: u64,
    sha256: String,
    signature: String,
}

fn verify_signature(key: &str, message: &[u8], signature: &str) -> Result<()> {
    UnparsedPublicKey::new(&ED25519, hex::<32>(key.trim())?)
        .verify(message, &hex::<64>(signature)?)
        .map_err(|_| anyhow::anyhow!("Ed25519 验签失败"))
}

fn hex<const N: usize>(text: &str) -> Result<[u8; N]> {
    ensure!(
        text.len() == 2 * N && text.bytes().all(|b| b.is_ascii_hexdigit()),
        "更新清单中的十六进制字段无效"
    );
    Ok(std::array::from_fn(|i| {
        u8::from_str_radix(&text[2 * i..2 * i + 2], 16).expect("已验证十六进制字节")
    }))
}

pub fn folder(publishing: bool) -> Result<(PathBuf, [fs::File; 2])> {
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA missing")?);
    ensure!(base.is_absolute(), "本地数据目录不可用");
    // Shell 会再次按路径打开文件，故从本机数据根逐层锁到更新程序接手。
    let root = base.join("Island");
    fs::create_dir_all(&root)?;
    let island = package::lock_directory(&root, false)?;
    let dir = root.join("updates");
    fs::create_dir_all(&dir)?;
    let updates = package::lock_directory(&dir, publishing)?;
    Ok((dir, [island, updates]))
}

pub fn registered(dir: &Path) -> Result<bool> {
    let key = CurrentUserKey::new(
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\NodeLane.Island_is1",
    )?;
    Ok(key.string_eq_ignore_case("Inno Setup: App Path", dir.as_os_str())?)
}

pub fn attempt() -> Result<(String, Event)> {
    // 每次交接独占事件，上一轮超时后的迟到信号不能让宿主退出。
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let id = format!("{}.{stamp}", std::process::id());
    let ready = Event::auto_reset(Some(&format!(r"Local\Island.Update.{id}")))?;
    Ok((id, ready))
}

pub fn verify(installer: &Installer, bytes: &[u8]) -> Result<()> {
    ensure!(bytes.len() as u64 == installer.size, "更新包大小不符");
    ensure!(
        package::sha256(bytes).eq_ignore_ascii_case(&installer.sha256),
        "更新包 SHA-256 不符"
    );
    Ok(())
}

pub fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = fs::File::options()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(path)?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    Ok(result?)
}

pub fn publish(path: &Path, bytes: &[u8], internet: bool) -> Result<()> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let temp = path.with_file_name(format!(".island-{}-{stamp}.part", std::process::id()));
    write_new(&temp, bytes)?;
    (|| -> Result<()> {
        if internet {
            fs::write(temp.with_extension("part:Zone.Identifier"), ZONE)?;
        }
        fs::rename(&temp, path)?;
        Ok(())
    })()
    .inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
}

pub fn verified_file(path: &Path, installer: &Installer) -> Result<([fs::File; 2], Vec<u8>)> {
    let (file, bytes) = package::read_locked(path, installer.size)?.context("更新包路径无效")?;
    verify(installer, &bytes)?;
    // 来源标记是独立数据流，需要单独锁到 Shell 完成检查。
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    let (zone, tag) =
        package::read_locked(Path::new(&stream), ZONE.len() as u64)?.context("来源标记无效")?;
    ensure!(tag == ZONE, "更新包来源标记已改变");
    Ok(([file, zone], bytes))
}
