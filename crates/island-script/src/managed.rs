//! 受管插件安装记录。由调用方统一校验包并选择来源，在后台线程调用。
//! 运行中变更后调用 `Supervisor::refresh_preferences()`；启动前的变更由首次发现读取。
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

// 单实例内串行发布，读取者只会看到原子替换前或替换后的完整记录。
static WRITER: Mutex<()> = Mutex::new(());
pub(crate) const ORIGIN: &str = "Island-key-";

// 唯一安装入口。没有索引即没有安装，不从散落的脚本、版本目录或记录推断身份。
#[derive(Default, Serialize, Deserialize)]
struct Index {
    records: BTreeMap<String, Record>,
}

/// 已校验的发行信息。key 使用一致的公钥编码，source 是实际下载源，manifest 是签名清单原文。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub id: String,
    pub version: String,
    pub key: String,
    pub sha256: String,
    pub source: String,
    pub manifest: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode<'a> {
    /// 随包初装：已有记录（包括已卸载）时跳过。
    Initial,
    /// 用户确认的安装或重试。
    Manual,
    /// 仅从选版时看到的发行包更新，不能把下载期间卸载的插件装回。
    Update(&'a Release),
}

/// 记录自身就是初装标记。卸载后保留 ID，签名公钥只属于具体发行包。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub current: Option<Release>,
    // 即使同版重装，也不能复用仍被卸载回调占用的目录。
    revision: u64,
    // 只回收安装记录明确退役的目录，不按目录名猜测文件归属。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    retired: Vec<(u64, String)>,
}

/// 桌面安装使用的 `%LOCALAPPDATA%\Island\packages`。自定义目录用 `RuntimePaths::packages_dir()`。
pub fn root() -> io::Result<PathBuf> {
    Ok(crate::supervisor::app_dir("LOCALAPPDATA")?.join("packages"))
}

impl crate::RuntimePaths {
    pub fn packages_dir(&self) -> PathBuf {
        self.state_dir.with_file_name("packages")
    }
}

/// 按 ID 升序返回所有记录，包括卸载标记。
pub fn scan(root: &Path) -> io::Result<Vec<Record>> {
    Ok(read(root)?.records.into_values().collect())
}

/// 仅在需要安装时调用 extract；传入尚不存在的目标目录。返回是否替换了安装记录。
/// extract 在安装写锁内同步解包，不能重入安装记录写入接口。
pub fn install(
    root: &Path,
    release: Release,
    mode: Mode,
    extract: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<bool> {
    validate(&release, &release.id)?;
    let _writer = WRITER.lock().expect("managed package writer");
    let mut index = read(root)?;
    let mut record = match index.records.remove(&release.id) {
        Some(_) if mode == Mode::Initial => return Ok(false),
        Some(record) => record,
        None => Record {
            id: release.id.clone(),
            ..Record::default()
        },
    };
    if let Mode::Update(old) = mode
        && record.current.as_ref() != Some(old)
    {
        return Err(io::Error::other("安装记录已变化，请刷新"));
    }
    fs::create_dir_all(folder(root, &release.id))?;
    // 解包完成前记录仍指向旧目录。异常退出遗留的半包绝不复用。
    let mut revision = record.revision;
    let destination = loop {
        revision = revision.checked_add(1).ok_or_else(invalid)?;
        let dest = version_dir(root, &release, revision);
        match fs::symlink_metadata(&dest) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => break dest,
            Err(e) => return Err(e),
            Ok(_) => {}
        }
    };
    // 只有索引原子替换成功才算安装完成；Lua 运行结果只进入诊断。
    (|| {
        extract(&destination)?;
        plain(&destination.join("init.lua"))?;
        record.retire();
        record.revision = revision;
        record.current = Some(release);
        index.records.insert(record.id.clone(), record);
        save(root, &index)
    })()
    .inspect_err(|_| {
        discard(&destination, None);
    })?;
    Ok(true)
}

/// 返回本次实际退役的发行包，卸载清理使用同一把写锁下读到的签名身份。
pub fn uninstall(root: &Path, id: &str) -> io::Result<Option<Release>> {
    check_id(id)?;
    let _writer = WRITER.lock().expect("managed package writer");
    let mut index = read(root)?;
    let Some(release) = index.records.get_mut(id).and_then(Record::retire) else {
        return Ok(None);
    };
    save(root, &index)?;
    Ok(Some(release))
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "无效的受管插件安装记录或目录")
}

fn check_id(id: &str) -> io::Result<()> {
    crate::package::validate_id(id).map_err(|_| invalid())
}

fn safe_version(version: &str) -> bool {
    crate::package::version(version).is_ok()
}

// 只校验落盘路径与记录间的约束；清单、签名、摘要和 ZIP 由统一的包验证器负责。
fn validate(release: &Release, id: &str) -> io::Result<()> {
    check_id(id)?;
    if release.id != id
        || !safe_version(&release.version)
        || release.key.is_empty()
        || release.sha256.is_empty()
        || release.source.is_empty()
        || release.manifest.is_empty()
    {
        return Err(invalid());
    }
    Ok(())
}

pub(crate) fn plain(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(invalid());
    }
    Ok(())
}

pub(crate) fn index_path(root: &Path) -> PathBuf {
    root.join("index.toml")
}

// 固定前缀区分插件目录与安装索引。
fn folder(root: &Path, id: &str) -> PathBuf {
    root.join(format!("p-{id}"))
}

fn version_dir(root: &Path, release: &Release, revision: u64) -> PathBuf {
    folder(root, &release.id).join(format!("v{}-{revision}", release.version))
}

fn read(root: &Path) -> io::Result<Index> {
    let path = index_path(root);
    let text = match plain(&path).and_then(|()| fs::read_to_string(&path)) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Index::default()),
        Err(e) => return Err(e),
    };
    let index: Index = toml::from_str(&text).map_err(|_| invalid())?;
    for (id, record) in &index.records {
        validate_record(id, record)?;
    }
    Ok(index)
}

fn validate_record(id: &str, record: &Record) -> io::Result<()> {
    check_id(id)?;
    // 目录代号从 1 递增，损坏的退役清单不能删除当前安装。
    if record.id != id
        || record.revision == 0
        || record.retired.iter().any(|(rev, version)| {
            *rev == 0
                || *rev > record.revision
                || !safe_version(version)
                || record.current.is_some() && *rev == record.revision
        })
    {
        return Err(invalid());
    }
    if let Some(release) = &record.current {
        validate(release, id)?;
    }
    Ok(())
}

fn save(root: &Path, index: &Index) -> io::Result<()> {
    let text = toml::to_string(index).map_err(io::Error::other)?;
    let path = index_path(root);
    // 只清理本次独占创建的临时文件，崩溃遗留文件和同名链接均不复用。
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (temp, mut file) = loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = root.join(format!(".index-{}-{n}.tmp", std::process::id()));
        match fs::File::create_new(&temp) {
            Ok(file) => break (temp, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    written
        .and_then(|()| crate::fs_retry::transient(|| fs::rename(&temp, &path)))
        .inspect_err(|_| {
            let _ = fs::remove_file(&temp);
        })
}

impl Record {
    fn retire(&mut self) -> Option<Release> {
        let old = self.current.take()?;
        self.retired.push((self.revision, old.version.clone()));
        Some(old)
    }

    pub(crate) fn current_entry(&self, root: &Path) -> Option<(&Release, PathBuf)> {
        let release = self.current.as_ref()?;
        Some((
            release,
            version_dir(root, release, self.revision).join("init.lua"),
        ))
    }
}

pub(crate) fn is_current(root: &Path, spec: &crate::PluginSpec) -> io::Result<bool> {
    Ok(read(root)?
        .records
        .get(&spec.id)
        .and_then(|record| record.current_entry(root))
        .is_some_and(|(_, path)| path == spec.source))
}

fn discard(path: &Path, retirement: Option<(&Path, Instant)>) -> bool {
    let remove = || plain(path).and_then(|()| fs::remove_dir_all(path));
    let result = match retirement {
        // 重试前重新检查父目录，不能沿已改指的链接删除旧版本。
        Some((dir, deadline)) => crate::fs_retry::until(deadline, || {
            plain(dir)?;
            remove()
        }),
        None => remove(),
    };
    if let Err(error) = result
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!(path = %path.display(), %error, "清理受管插件版本失败");
        return false;
    }
    true
}

/// 交接后再删除已退役的版本，unload 回调仍可能需要同目录的 Lua 模块。
pub(crate) fn cleanup(root: &Path, live: &[crate::PluginSpec]) -> io::Result<()> {
    let _writer = WRITER.lock().expect("managed package writer");
    let mut index = read(root)?;
    let mut changed = false;
    // 扫描器可能短暂占用已卸载的文件。整轮共用一次重试预算，超时保留记录供下次清理。
    let deadline = Instant::now() + crate::fs_retry::WINDOW;
    for record in index.records.values_mut() {
        let dir = folder(root, &record.id);
        let count = record.retired.len();
        // 可以安装到用户链接的插件目录，但不沿可能已改指的链接递归删除旧版。
        if count == 0 || plain(&dir).is_err() {
            continue;
        }
        record.retired.retain(|(revision, version)| {
            let path = dir.join(format!("v{version}-{revision}"));
            live.iter().any(|p| p.source.starts_with(&path))
                || !discard(&path, Some((&dir, deadline)))
        });
        changed |= count != record.retired.len();
    }
    if changed {
        save(root, &index)?;
    }
    Ok(())
}
