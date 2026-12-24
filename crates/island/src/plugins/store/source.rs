use super::release::Candidate;
use crate::config_writer::{ConfigEdit, ConfigWriter};
use anyhow::{Context, Result, ensure};
use island::feed::{self, Feed};
use island_core::prefs::store::{DEFAULT_AUTO_UPDATE, Source};
use island_script::package::{self, version};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use toml::Value;

const INDEX: &str = "https://island.nodelane.net/v3/index.json";
const SOURCES: &str = "plugin_sources";
pub(super) const AUTO_UPDATE: &str = "plugin_auto_update";
const PAGE: usize = 20;

pub(super) fn configured(value: Option<&Value>) -> Result<Vec<Source>> {
    let Some(value) = value else {
        return Ok(vec![Source {
            name: "官方源".into(),
            url: INDEX.into(),
            enabled: true,
        }]);
    };
    let mut seen = BTreeSet::new();
    value
        .as_array()
        .context("plugin_sources 应为数组")?
        .iter()
        .map(|v| {
            let name = v
                .get("name")
                .and_then(Value::as_str)
                .context("缺少插件源名称")?
                .trim();
            let url = feed::normalize(
                v.get("url")
                    .and_then(Value::as_str)
                    .context("缺少插件源地址")?,
            )?;
            let enabled = v
                .get("enabled")
                .map(|b| b.as_bool().context("enabled 应为布尔值"))
                .transpose()?
                .unwrap_or(true);
            ensure!(
                !name.is_empty() && !name.contains(char::is_control),
                "请输入有效的源名称"
            );
            ensure!(seen.insert(url.clone()), "该插件源已存在");
            Ok(Source {
                name: name.to_owned(),
                url,
                enabled,
            })
        })
        .collect()
}

pub(super) fn load(config: &ConfigWriter) -> Result<(Vec<Source>, Option<bool>)> {
    let values = config.overrides()?;
    // 仅缺省时采用默认值；类型错误时停用自动更新，但仍允许手动管理。
    let auto_update = values
        .get(AUTO_UPDATE)
        .map_or(Some(DEFAULT_AUTO_UPDATE), Value::as_bool);
    Ok((configured(values.get(SOURCES))?, auto_update))
}

pub(super) fn edit(
    config: &ConfigWriter,
    change: impl FnOnce(&mut Vec<Source>) -> Result<()>,
) -> Result<Vec<Source>> {
    let original = config.overrides()?.remove(SOURCES);
    let mut sources = configured(original.as_ref())?;
    change(&mut sources)?;
    let next = Value::Array(
        sources
            .iter()
            .map(|s| {
                Value::Table(
                    [
                        ("name".into(), Value::from(s.name.clone())),
                        ("url".into(), Value::from(s.url.clone())),
                        ("enabled".into(), Value::from(s.enabled)),
                    ]
                    .into_iter()
                    .collect(),
                )
            })
            .collect(),
    );
    let sources = configured(Some(&next))?;
    // 连通性测试期间可能有手写配置变化，交给现有写入器在受理点核对原值。
    config.submit_if_current(ConfigEdit::new(&[SOURCES], None, Some(&next)), original)?;
    config.flush()?;
    Ok(sources)
}

#[derive(Default)]
pub(super) struct Search {
    pub visible: BTreeSet<String>,
    /// 只记录本页新命中，等所有源返回后按配置顺序合并。
    pub page: Vec<String>,
    pub total_hits: Option<usize>,
    pub more: bool,
    pub error: Option<String>,
    skip: usize,
}

#[derive(Default)]
pub(super) struct Origin {
    pub items: BTreeMap<String, Vec<Candidate>>,
    pub search: Search,
    // 只有在线查过、此后未见变更的 ID 才能免复查；签名缓存本身不授予自动更新资格。
    pub checked: BTreeSet<String>,
    pub feed: Option<Feed>,
    cursor: Option<feed::Cursor>,
    pub error: Option<String>,
    pub lookup_errors: BTreeMap<String, String>,
    cache: PathBuf,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Cached {
    token: String,
    downloads: Option<u64>,
    published: Option<String>,
}

impl Origin {
    pub fn new(cache: &Path, source: &Source) -> Self {
        let mut origin = Self {
            cache: cache.join(package::sha256(source.url.as_bytes())),
            ..Default::default()
        };
        // 缓存只保存已签名清单和源统计；从磁盘恢复仍走同一验签入口。
        if let Ok(bytes) = fs::read(&origin.cache)
            && let Ok(saved) = serde_json::from_slice::<Vec<Cached>>(&bytes)
        {
            for entry in saved {
                if let Ok(package) = package::verify_token(&entry.token)
                    && let Ok(mut candidate) =
                        Candidate::new(package, source.clone(), entry.downloads)
                {
                    candidate.published = entry.published;
                    origin
                        .items
                        .entry(candidate.package.release.id.clone())
                        .or_default()
                        .push(candidate);
                }
            }
        }
        origin
    }

    fn persist(&self) {
        let entries = self
            .items
            .values()
            .flatten()
            .map(|c| Cached {
                token: c.package.token.clone(),
                downloads: c.downloads,
                published: c.published.clone(),
            })
            .collect::<Vec<_>>();
        if let Ok(json) = serde_json::to_vec(&entries) {
            let _ = fs::write(&self.cache, json);
        }
    }

    fn connect(&mut self, source: &Source) -> Result<&Feed> {
        if self.feed.is_none() {
            self.feed = Some(Feed::connect(&source.url).context("无法连接插件源")?);
            self.error = None;
        }
        Ok(self.feed.as_ref().expect("已连接插件源"))
    }

    pub fn discover(&mut self, source: &Source, query: &str, keep: impl Fn() -> bool) {
        let skip = self.search.skip;
        let q = if query.is_empty() { "island" } else { query };
        let page = match self.connect(source).and_then(|f| f.search(q, skip, PAGE)) {
            Ok(page) => page,
            Err(e) => {
                self.search.error = Some(format!("搜索「{}」失败：{e:#}", source.name));
                // 首页失败显示缓存；翻页失败保留原列表和页码，仍可重试。
                if skip == 0 {
                    self.cached_search(&query.to_lowercase());
                }
                return;
            }
        };
        self.search.error = None;
        self.search.total_hits = Some(page.total);
        self.search.skip += page.items.len();
        self.search.more = !page.items.is_empty() && self.search.skip < page.total;
        let mut hits = Vec::new();
        for hit in page.items {
            let id = hit.id.to_ascii_lowercase();
            if package::validate_id(&id).is_ok() && self.search.visible.insert(id.clone()) {
                hits.push((id, hit.downloads));
            }
        }
        if let Err(e) = self.lookup(source, &hits, false, &keep) {
            self.search.error = Some(format!("搜索「{}」失败：{e:#}", source.name));
        }
        self.search.page.extend(hits.into_iter().map(|(id, _)| id));
        if self.search.skip != skip {
            self.persist();
        }
    }

    fn cached_search(&mut self, query: &str) {
        for (id, candidates) in &self.items {
            let Some(c) = candidates.first() else {
                continue;
            };
            let r = &c.package.release;
            let matches = |s: &String| s.to_lowercase().contains(query);
            if id.contains(query)
                || matches(&r.name)
                || r.author.as_ref().is_some_and(matches)
                || r.tags.iter().any(matches)
            {
                self.search.visible.insert(id.clone());
                self.search.page.push(id.clone());
            }
        }
    }

    pub fn updates(
        &mut self,
        source: &Source,
        installed: &[&str],
        silent: bool,
        keep: impl Fn() -> bool,
    ) -> Result<bool> {
        self.connect(source)?;
        ensure!(keep(), "检查已中断");
        let since = if silent { self.cursor.as_ref() } else { None };
        let feed = self.feed.as_ref().expect("已连接插件源");
        let invalidate = |id: &str| {
            self.checked.remove(id);
        };
        let next = feed
            .catalog(since, &keep, invalidate)
            .context("无法检查插件更新")?;
        if since.is_none() {
            self.checked.clear();
        }
        // 按本机 ID 查一次即可去重。304 也要补查新装和上次失败的项。
        let pending: Vec<_> = installed
            .iter()
            .copied()
            .filter(|id| !self.checked.contains(*id))
            .map(|id| {
                (
                    id.to_owned(),
                    self.items.get(id).and_then(|v| v.first()?.downloads),
                )
            })
            .collect();
        self.lookup(source, &pending, silent, &keep)?;
        let dirty = !pending.is_empty();
        self.cursor = Some(next);
        if dirty {
            self.persist();
        }
        Ok(self.error.take().is_some() || dirty)
    }

    fn lookup(
        &mut self,
        source: &Source,
        hits: &[(String, Option<u64>)],
        silent: bool,
        keep: &impl Fn() -> bool,
    ) -> Result<()> {
        let feed = self.feed.as_ref().expect("已连接插件源");
        // 按商店分页并发读取注册页，批间仍允许前台操作抢占。
        for batch in hits.chunks(PAGE) {
            ensure!(keep(), "检查已中断");
            let versions = feed.versions_batch(batch.iter().map(|(id, _)| id.as_str()))?;
            for ((id, downloads), versions) in batch.iter().zip(versions) {
                let cached = self.items.get(id).map_or(&[][..], Vec::as_slice);
                let result = versions.and_then(|versions| {
                    candidates(feed, source, id, *downloads, cached, versions, keep)
                });
                ensure!(keep(), "检查已中断");
                // 单项失败保留签名缓存，继续检查同源其他插件。只有中断才停止推进游标。
                match result {
                    Ok(candidates) => {
                        self.lookup_errors.remove(id);
                        self.checked.insert(id.to_owned());
                        if candidates.is_empty() {
                            self.items.remove(id);
                        } else {
                            self.items.insert(id.to_owned(), candidates);
                        }
                    }
                    Err(error) => {
                        self.checked.remove(id);
                        if !silent {
                            let message = format!("检查「{}」的 {id} 失败：{error:#}", source.name);
                            self.lookup_errors.insert(id.to_owned(), message);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

fn candidates(
    feed: &Feed,
    source: &Source,
    id: &str,
    downloads: Option<u64>,
    cached: &[Candidate],
    versions: Vec<feed::Release>,
    keep_going: impl Fn() -> bool,
) -> Result<Vec<Candidate>> {
    let mut versions: Vec<_> = versions
        .into_iter()
        .filter_map(|v| Some((version(&v.version).ok()?, v)))
        .collect();
    versions.sort_unstable_by_key(|v| std::cmp::Reverse(v.0));
    let mut candidates = Vec::new();
    for (_, release) in versions {
        ensure!(keep_going(), "商店已关闭");
        let v = release.version;
        // NuShelf 版本不可覆盖，本次注册页列出的已有版本可复用验签结果。
        let mut candidate = if let Some(c) = cached.iter().find(|c| c.package.release.version == v)
        {
            Candidate {
                downloads,
                ..c.clone()
            }
        } else {
            let xml = feed.manifest(id, &v)?;
            let Ok(p) = package::verify_manifest(&xml) else {
                continue;
            };
            if p.release.id != id || p.release.version != v {
                continue;
            }
            Candidate::new(p, source.clone(), downloads)?
        };
        // 搜索命中的最新版未必兼容，只取当前候选版本的发布时间。
        candidate.published = release.published;
        // 降序遍历，首个兼容版本即为本源最高可用版本。
        let found = candidate.incompatible.is_none();
        candidates.push(candidate);
        if found {
            break;
        }
    }
    Ok(candidates)
}
