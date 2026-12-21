use super::{ENTRY, Error, Files, MAX_ENTRIES, MAX_EXPANDED, MAX_SCRIPT};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    fs::{self, File},
    io::{self, Read, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf, absolute},
};
use windows::Win32::{
    Foundation::{ERROR_UNABLE_TO_MOVE_REPLACEMENT_2, HANDLE},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
        GetFileInformationByHandle, MOVEFILE_WRITE_THROUGH, MoveFileExW, ReplaceFileW,
    },
};
use windows::core::HSTRING;

fn invalid_component(s: &str) -> bool {
    if s.is_empty()
        || s.ends_with([' ', '.'])
        || s.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
        || s.chars().any(char::is_control)
        || s.encode_utf16().count() > 255
    {
        return true;
    }
    // Win32 对带扩展名的设备名、上标数字和短文件名也会做特殊解析。
    let stem = s
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "CONIN$" | "CONOUT$" | "NUL" | "AUX" | "PRN" | "CLOCK$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(n, "¹" | "²" | "³") || (n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
        })
        || stem
            .rsplit_once('~')
            .is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

pub(super) fn validate_path(name: &str) -> Result<(), Error> {
    // 在 Path 归一化前逐段检查，拒绝空段、点段、盘符、UNC 和 NTFS 数据流。
    if name.len() > 1024 || name.split('/').count() > 32 || name.split('/').any(invalid_component) {
        return Err(Error::Path(name.into()));
    }
    Ok(())
}

pub(super) fn check_aliases(files: &Files) -> Result<(), Error> {
    // 连隐式父目录一并判重：A/x 与 a/y、a 与 a/b 在 Windows 上都存在歧义。
    let mut seen = BTreeMap::new();
    for name in files.keys() {
        let path = name.strip_suffix('/').unwrap_or(name);
        for end in path.match_indices('/').map(|(i, _)| i).chain([path.len()]) {
            let prefix = &path[..end];
            let value = (prefix, end < name.len());
            if seen
                .insert(prefix.to_uppercase(), value)
                .is_some_and(|old| old != value)
            {
                return Err(Error::Path(name.clone()));
            }
            if seen.len() > MAX_ENTRIES {
                return Err(Error::Invalid("插件包文件与目录过多"));
            }
        }
    }
    Ok(())
}

fn reparse(meta: &fs::Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
}

pub(super) fn directory(path: &Path) -> Result<File, Error> {
    lock_directory(path, false)
}

/// 不跟随重解析点，禁止改名和替换；仅向目录内原子发布文件时允许共享写入。
pub fn lock_directory(path: &Path, publishing: bool) -> Result<File, Error> {
    let share = if publishing {
        FILE_SHARE_READ | FILE_SHARE_WRITE
    } else {
        FILE_SHARE_READ
    };
    let file = File::options()
        .read(true)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .share_mode(share.0)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_dir() || reparse(&meta) {
        return Err(Error::Invalid("目录无效或包含重解析点"));
    }
    Ok(file)
}

/// ZIP 版更新会替换现有程序文件，程序路径的任何一级都不能是目录联接。
pub fn lock_destination(dest: &Path, publishing: bool) -> Result<File, Error> {
    for parent in dest.ancestors().skip(1) {
        if reparse(&fs::symlink_metadata(parent)?) {
            return Err(Error::Invalid("安装目录路径包含重解析点"));
        }
    }
    lock_directory(dest, publishing)
}

/// 打包和应用更新共用只读锁；按句柄验证，路径上的链接不能冒充普通文件。
pub fn lock_file(path: &Path) -> Result<Option<(File, u64)>, Error> {
    let file = File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .share_mode(FILE_SHARE_READ.0)
        .open(path)?;
    let meta = file.metadata()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: 查询已打开文件的硬链接数，句柄和输出结构在调用期间有效。
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(io::Error::from)?;
    if reparse(&meta) || !meta.is_file() || info.nNumberOfLinks != 1 {
        return Ok(None);
    }
    Ok(Some((file, meta.len())))
}

fn wide_path(path: &Path) -> io::Result<HSTRING> {
    let path = HSTRING::from(path);
    if path.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(path)
}

/// 同卷原子移动，不覆盖检查后才出现的文件。标准库 rename 在 Windows 上会覆盖目标。
pub fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    let from = wide_path(from)?;
    let to = wide_path(to)?;
    // SAFETY: 两条路径在调用期间有效且以 NUL 结尾，不允许跨卷复制或替换现有目标。
    unsafe { MoveFileExW(&from, &to, MOVEFILE_WRITE_THROUGH) }.map_err(io::Error::from)
}

/// 保留系统实际替换掉的文件，避免丢失预检后其它进程写入的内容。
pub fn replace_file(path: &Path, staged: &Path, backup: &Path) -> io::Result<()> {
    let target = wide_path(path)?;
    let source = wide_path(staged)?;
    let saved = wide_path(backup)?;
    // SAFETY: 三条路径在调用期间有效且以 NUL 结尾，两个保留参数必须为空。
    let result = unsafe { ReplaceFileW(&target, &source, &saved, Default::default(), None, None) };
    if let Err(error) = &result
        && error.code() == ERROR_UNABLE_TO_MOVE_REPLACEMENT_2.to_hresult()
    {
        // 1177：旧文件已移入备份，目标路径为空。宿主自身也可能在回退中，不能等下次启动再修。
        if move_new(staged, path).is_ok() {
            return Ok(());
        }
        move_new(backup, path)?;
    }
    result.map_err(io::Error::from)
}

/// 返回实际读过的句柄，交接前仍能阻止替换。链接等非独立文件返回 None。
pub fn read_locked(path: &Path, limit: u64) -> Result<Option<(File, Vec<u8>)>, Error> {
    let Some((file, size)) = lock_file(path)? else {
        return Ok(None);
    };
    if size > limit {
        return Err(Error::Invalid("文件超过大小限制"));
    }
    let mut bytes = Vec::new();
    (&file)
        .take(size.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 != size {
        return Err(Error::Invalid("读取期间文件大小变化"));
    }
    Ok(Some((file, bytes)))
}

pub(crate) fn read_file(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, Error> {
    Ok(read_locked(path, limit)?.map(|(_, bytes)| bytes))
}

fn excluded(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    // 排除版本库、隐藏配置、常见私钥与已有发行包，避免把签名材料或旧包再次发布。
    lower.starts_with('.')
        || matches!(
            lower.as_str(),
            "id_rsa" | "id_dsa" | "id_ed25519" | "id_ecdsa" | "secrets.json"
        )
        || lower.rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(
                ext,
                "pem"
                    | "key"
                    | "p12"
                    | "pfx"
                    | "p8"
                    | "pkcs8"
                    | "seed"
                    | "snk"
                    | "jks"
                    | "island"
                    | "nupkg"
            )
        })
}

fn walk(dir: &Path, prefix: &str, files: &mut Files, budget: &mut u64) -> Result<(), Error> {
    let _guard = directory(dir)?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let component = entry
            .file_name()
            .into_string()
            .map_err(|_| Error::Invalid("插件文件名不是有效 Unicode"))?;
        if excluded(&component) {
            continue;
        }
        let meta = entry.metadata()?;
        if reparse(&meta) {
            continue;
        }
        if files.len() >= MAX_ENTRIES {
            return Err(Error::Invalid("插件包条目过多"));
        }
        let name = format!("{prefix}{component}");
        validate_path(&name)?;
        if meta.is_dir() {
            let prefix = format!("{name}/");
            files.insert(prefix.clone(), Vec::new());
            walk(&entry.path(), &prefix, files, budget)?;
        } else {
            let max = if name == ENTRY {
                MAX_SCRIPT.min(*budget)
            } else {
                *budget
            };
            if let Some(bytes) = read_file(&entry.path(), max)? {
                *budget -= bytes.len() as u64;
                files.insert(name, bytes);
            }
        }
    }
    Ok(())
}

pub(super) fn collect(input: &Path) -> Result<(Files, PathBuf), Error> {
    let input = absolute(input)?;
    let mut files = Files::new();
    let meta = fs::symlink_metadata(&input)?;
    if reparse(&meta) {
        return Err(Error::Invalid("插件入口不能是重解析点"));
    }
    let sidecar = if meta.is_dir() {
        let mut budget = MAX_EXPANDED;
        walk(&input, "", &mut files, &mut budget)?;
        input.with_added_extension("store")
    } else if meta.is_file()
        && input
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lua"))
    {
        let bytes = read_file(&input, MAX_SCRIPT)?.ok_or(Error::Invalid("插件入口不能是链接"))?;
        files.insert(ENTRY.into(), bytes);
        input.with_extension("store")
    } else {
        return Err(Error::Invalid("请选择 .lua 文件或包含 init.lua 的插件目录"));
    };
    check_aliases(&files)?;
    Ok((files, sidecar))
}

pub(super) fn install(files: Files, dest: &Path) -> Result<(), Error> {
    // 用户可通过目录联接或符号链接迁移插件。只解析一次，后续写入都使用锁定的实际目录。
    let dest = dest.canonicalize()?;
    let _root = directory(&dest)?;
    if fs::read_dir(&dest)?.next().transpose()?.is_some() {
        return Err(Error::Invalid("安装目录必须为空"));
    }
    // 仅复用本次创建并持有句柄的目录，碰到非预期现存文件或目录一律失败。
    let mut dirs = BTreeMap::new();
    for (name, data) in files {
        let mut path = dest.clone();
        let mut components = name.split('/');
        let leaf = components
            .next_back()
            .expect("split always yields at least one component");
        for part in components {
            path.push(part);
            if let Entry::Vacant(slot) = dirs.entry(path.clone()) {
                fs::create_dir(&path)?;
                slot.insert(directory(&path)?);
            }
        }
        if !leaf.is_empty() {
            path.push(leaf);
            File::create_new(path)?.write_all(&data)?;
        }
    }
    Ok(())
}
