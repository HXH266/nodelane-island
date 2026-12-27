//! 所有入口共享同一份已验签发行信息。源提供取包位置、下载量和发布时间。
use anyhow::{Result, ensure};
use island::feed;
use island_core::prefs::store::{Item, Source, Status};
use island_script::{
    managed::{self, Mode, Record},
    package::{self, Verified, version},
};
use std::{fs, io, path::Path, sync::Arc};

#[derive(Clone)]
pub(super) struct Candidate {
    pub package: Arc<Verified>,
    pub source: Source,
    pub downloads: Option<u64>,
    pub published: Option<String>,
    /// 同源候选共用本轮注册页的版本索引，不随验签缓存落盘。
    pub versions: Arc<[([u32; 3], feed::Release)]>,
    pub number: [u32; 3],
    pub incompatible: Option<String>,
    pub ticket: String,
}

impl Candidate {
    pub fn new(package: Verified, source: Source, downloads: Option<u64>) -> Result<Self> {
        let r = &package.release;
        let ticket = package::sha256(format!("{}\n{}", source.url, package.token).as_bytes());
        Ok(Self {
            number: version(&r.version)?,
            incompatible: package::incompatibility(r.api, r.min_host.as_deref()),
            package: Arc::new(package),
            source,
            downloads,
            published: None,
            versions: Arc::default(),
            ticket,
        })
    }

    pub fn local(bytes: &[u8], name: &str) -> Result<Self> {
        Self::new(
            package::verify_package(bytes)?,
            Source {
                name: name.into(),
                ..Default::default()
            },
            None,
        )
    }

    pub fn saved(release: &managed::Release) -> Result<Self> {
        let package = package::verify_token(&release.manifest)?;
        ensure!(
            package.release.id == release.id
                && package.key == release.key
                && package.release.version == release.version
                && package.release.sha256 == release.sha256,
            "安装记录与发行信息不一致"
        );
        Self::new(package, Source::default(), None)
    }

    pub fn release(&self) -> managed::Release {
        let p = &self.package;
        managed::Release {
            id: p.release.id.clone(),
            version: p.release.version.clone(),
            sha256: p.release.sha256.clone(),
            key: p.key.clone(),
            manifest: p.token.clone(),
            source: if self.source.url.is_empty() {
                "local".to_owned()
            } else {
                self.source.url.clone()
            },
        }
    }

    pub fn install(&self, root: &Path, bytes: &[u8], mode: Mode) -> Result<bool> {
        ensure!(self.incompatible.is_none(), "插件与当前宿主不兼容");
        Ok(managed::install(root, self.release(), mode, |dest| {
            // 商店只用 Manual 新装或重装。写锁内复核，不能把下载期间出现的版本覆盖掉。
            if mode == Mode::Manual
                && managed::scan(root)?
                    .iter()
                    .any(|r| r.id == self.package.release.id && r.current.is_some())
            {
                return Err(io::Error::other("安装记录已变化，请刷新"));
            }
            fs::create_dir(dest)?;
            package::extract(bytes, &self.package, dest).map_err(io::Error::other)
        })?)
    }

    pub fn can_update(&self, installed: &str) -> bool {
        self.incompatible.is_none() && version(installed).is_ok_and(|n| n < self.number)
    }

    pub fn listing(&self) -> Option<&feed::Release> {
        // 搜索命中可能比实际兼容版本新，只取选中版本的直链。
        self.versions
            .iter()
            .find_map(|(n, r)| (*n == self.number).then_some(r))
    }

    pub fn older(&self) -> &[([u32; 3], feed::Release)] {
        // 回退到兼容版时，更高的版本也不能当成该版的历史。
        &self.versions[self.versions.partition_point(|(n, _)| *n >= self.number)..]
    }

    pub fn item(&self, record: Option<&Record>) -> Item {
        let release = &self.package.release;
        let current = record.and_then(|r| r.current.as_ref());
        let installed = current.map(|r| r.version.clone());
        let status = if self.incompatible.is_some() {
            Status::Incompatible
        } else if let Some(old) = current {
            if self.can_update(&old.version) {
                Status::Update
            } else {
                Status::Installed
            }
        } else {
            Status::Install
        };
        Item {
            id: release.id.clone(),
            name: release.name.clone(),
            author: release.author.clone(),
            description: release.description.clone(),
            icon: release.icon.clone(),
            version: release.version.clone(),
            installed,
            tags: release
                .tags
                .iter()
                .filter(|s| !s.eq_ignore_ascii_case("island"))
                .cloned()
                .collect(),
            license: release.license.clone(),
            repository: release.source.clone(),
            downloads: self.downloads,
            published: self.published.clone(),
            size: release.size,
            source: self.source.name.clone(),
            status,
            error: self.incompatible.clone(),
            ticket: self.ticket.clone(),
            ..Default::default()
        }
    }
}

/// 先选兼容版本，再按数字版本选择。相同清单优先本次查到的源，其次按配置顺序。
pub(super) fn select<'a>(
    candidates: impl Iterator<Item = &'a Candidate>,
    record: Option<&Record>,
    chosen: Option<&str>,
    checked: impl Fn(&Candidate) -> bool,
) -> Option<(&'a Candidate, Item)> {
    let mut entries: Vec<_> = candidates.collect();
    let rank = |c: &Candidate| (c.incompatible.is_none(), c.number);
    let best = entries.iter().map(|c| rank(c)).max()?;
    entries.retain(|c| rank(c) == best);
    let pick = chosen.and_then(|url| entries.iter().find(|c| c.source.url == url).copied());
    let selected = pick.unwrap_or_else(|| {
        entries
            .iter()
            .copied()
            .find(|c| c.package.token == entries[0].package.token && checked(c))
            .unwrap_or(entries[0])
    });
    let mut item = selected.item(record);
    if matches!(item.status, Status::Install | Status::Update)
        && entries
            .iter()
            .any(|other| selected.package.token != other.package.token)
    {
        if let Some(pick) = pick {
            item.selected_url = Some(pick.source.url.clone());
        } else {
            item.status = Status::Conflict;
        }
    }
    item.sources = entries.into_iter().map(|c| c.source.clone()).collect();
    Some((selected, item))
}

pub(super) fn startup(root: &Path, app: &Path, config: &super::ConfigWriter) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Distribution {
        sha256: std::collections::BTreeMap<String, String>,
    }
    let manifest = match fs::read(app.join("manifest.json")) {
        Ok(bytes) => serde_json::from_slice::<Distribution>(&bytes)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    // 只接受发行清单指名的包。卸载标记和已安装版本均优先于随包初装。
    let known = managed::scan(root)?;
    for (path, digest) in manifest.sha256 {
        let Some((id, v)) = island::upgrade::bundled_plugin(&path)? else {
            continue;
        };
        if known.iter().any(|r| r.id == id) {
            continue;
        }
        let bytes = package::read_file(&app.join(&path))?;
        ensure!(
            package::sha256(&bytes).eq_ignore_ascii_case(&digest),
            "随包插件摘要不符：{id}"
        );
        let c = Candidate::local(&bytes, "随包初装")?;
        ensure!(
            c.package.release.id == id && c.package.release.version == v,
            "随包插件 ID 或版本不符：{id}"
        );
        if c.install(root, &bytes, Mode::Initial)? {
            super::enable_new(config, id)?;
        }
    }
    Ok(())
}
