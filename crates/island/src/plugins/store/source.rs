use super::release::Candidate;
use crate::config_writer::{ConfigEdit, ConfigWriter};
use anyhow::{Context, Result, ensure};
use island::feed::{self, Feed};
use island_core::prefs::store::{DEFAULT_AUTO_UPDATE, Sort, Source};
use island_script::package::{self, version};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use toml::{
    Value,
    value::{Datetime, Offset},
};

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
    pub lookup_errors: BTreeMap<String, String>,
    skip: usize,
}

#[derive(Default)]
pub(super) struct Origin {
    pub items: BTreeMap<String, Vec<Candidate>>,
    pub search: Search,
    // 只有在线查过、此后未见变更的 ID 才能免复查；签名缓存本身不授予自动更新资格。
    pub checked: BTreeSet<String>,
    // 只在更新在途时分别记录两侧已完成的 ID，合并时识别同源的交叠查询。
    refreshed: Option<BTreeSet<String>>,
    // 增量 Catalog 明确撤销的 ID 可能未安装，也可能是搜索期间首次出现的 ID。
    invalidated: BTreeSet<String>,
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

// 缓存里的发布时间可能带不同时区和小数位；离线排序按 UTC 比较，缺失或无效时间排末尾。
fn published_key(value: &str) -> Option<(i64, u8, u32)> {
    let stamp = value.parse::<Datetime>().ok()?;
    let (date, time) = (stamp.date?, stamp.time?);
    let offset = match stamp.offset? {
        Offset::Z => 0,
        Offset::Custom { minutes } => i64::from(minutes),
    };
    // 以三月为年首，闰日放到年末；只需相对日序，不必换算 Unix 纪元。
    let year = i64::from(date.year) - i64::from(date.month <= 2);
    let month = (i64::from(date.month) + 9) % 12;
    let leaps = year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
    let days = year * 365 + leaps + (153 * month + 2) / 5 + i64::from(date.day);
    let minutes = (days * 24 + i64::from(time.hour)) * 60 + i64::from(time.minute) - offset;
    Some((minutes, time.second, time.nanosecond))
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
        }
        Ok(self.feed.as_ref().expect("已连接插件源"))
    }

    pub fn discover(&mut self, source: &Source, query: &str, sort: Sort, keep: impl Fn() -> bool) {
        let skip = self.search.skip;
        let q = if query.is_empty() { "island" } else { query };
        let page = match self
            .connect(source)
            .and_then(|f| f.search(q, skip, PAGE, sort))
        {
            Ok(page) => page,
            Err(e) => {
                self.search.error = Some(format!("搜索「{}」失败：{e:#}", source.name));
                // 首页失败显示缓存；翻页失败保留原列表和页码，仍可重试。
                if skip == 0 {
                    self.cached_search(&query.to_lowercase(), sort);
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
        if let Err(e) = self.lookup(source, &hits, true, &keep) {
            self.search.error = Some(format!("搜索「{}」失败：{e:#}", source.name));
        }
        self.search.page.extend(hits.into_iter().map(|(id, _)| id));
        if self.search.skip != skip {
            self.persist();
        }
    }

    fn cached_search(&mut self, query: &str, sort: Sort) {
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
        // 缓存按 ID 遍历；离线没有相关度分数，沿用原有顺序。
        match sort {
            Sort::Recent => self.search.page.sort_by_cached_key(|id| {
                let candidate = self.items[id]
                    .iter()
                    .find(|c| c.incompatible.is_none())
                    .unwrap_or(&self.items[id][0]);
                Reverse(candidate.published.as_deref().and_then(published_key))
            }),
            Sort::Downloads => self
                .search
                .page
                .sort_by_key(|id| Reverse(self.items[id][0].downloads)),
            Sort::Name | Sort::Relevance => {}
        }
    }

    // 更新检查只借用已安装项的验签缓存。搜索词、分页和磁盘缓存仍归商店线程。
    pub fn for_updates(&mut self, installed: &[String]) -> Self {
        self.refreshed = Some(BTreeSet::new());
        Self {
            refreshed: Some(BTreeSet::new()),
            items: installed
                .iter()
                .filter_map(|id| Some((id.clone(), self.items.get(id)?.clone())))
                .collect(),
            checked: self.checked.clone(),
            feed: self.feed.clone(),
            cursor: self.cursor.clone(),
            error: self.error.clone(),
            ..Default::default()
        }
    }

    fn tickets(&self, id: &str) -> impl Iterator<Item = &str> {
        self.items
            .get(id)
            .into_iter()
            .flatten()
            .map(|c| c.ticket.as_str())
    }

    pub fn merge_updates(
        &mut self,
        mut update: Self,
        installed: &[String],
        silent: bool,
        disputed: &mut BTreeSet<String>,
    ) -> bool {
        let Some(searched) = self.refreshed.take() else {
            // 期间停用又启用同一 URL，旧源的在途结果不再有效。
            self.checked.clear();
            return false;
        };
        let refreshed = update.refreshed.take().unwrap_or_default();
        let dirty = !refreshed.is_empty();
        let changed = dirty || self.error != update.error;
        // 检查只复查已安装项；其间新搜到的未安装项仍以在线源优先。
        // 即使 Catalog 跨页失败，也不能恢复它明确撤销的确认。
        self.checked.retain(|id| {
            update.checked.contains(id)
                || searched.contains(id)
                    && !update.invalidated.contains(id)
                    && installed.binary_search(id).is_err()
        });
        // 新搜索可能在另一源隐藏了同版冲突，不能仅撤销当前源的确认。
        for id in &searched {
            if (refreshed.contains(id) || update.items.contains_key(id))
                && !self.tickets(id).eq(update.tickets(id))
            {
                disputed.insert(id.clone());
            }
        }
        if self.feed.is_none() {
            self.feed = update.feed;
        }
        self.error = update.error;
        self.cursor = update.cursor;
        for id in refreshed {
            if !update.checked.contains(&id) {
                continue;
            }
            self.lookup_errors.remove(&id);
            if searched.contains(&id) {
                // 晚发搜索已看到下架或换版时不回滚。
                continue;
            }
            self.checked.insert(id.clone());
            if let Some(entries) = update.items.remove(&id) {
                self.items.insert(id, entries);
            } else {
                self.items.remove(&id);
            }
        }
        if !silent {
            self.lookup_errors.extend(update.lookup_errors);
        }
        if dirty {
            self.persist();
        }
        changed
    }

    pub fn updates(
        &mut self,
        source: &Source,
        installed: &[String],
        silent: bool,
        keep: impl Fn() -> bool,
    ) -> Result<()> {
        self.connect(source)?;
        ensure!(keep(), "检查已中断");
        let since = if silent { self.cursor.as_ref() } else { None };
        let feed = self.feed.as_ref().expect("已连接插件源");
        let invalidate = |id: &str| {
            self.checked.remove(id);
            self.invalidated.insert(id.to_owned());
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
            .filter(|id| !self.checked.contains(*id))
            // 注册页没有下载量，沿用原值；并发搜索命中时合并阶段保留搜索结果。
            .map(|id| {
                (
                    id.clone(),
                    self.items.get(id).and_then(|v| v.first()?.downloads),
                )
            })
            .collect();
        self.lookup(source, &pending, false, &keep)?;
        self.cursor = Some(next);
        self.error = None;
        Ok(())
    }

    fn lookup(
        &mut self,
        source: &Source,
        hits: &[(String, Option<u64>)],
        discovery: bool,
        keep: &impl Fn() -> bool,
    ) -> Result<()> {
        let feed = self.feed.as_ref().expect("已连接插件源");
        // 同一 ID 的搜索和更新可同时完成，失败或重试只改各自页面的提示。
        let errors = if discovery {
            &mut self.search.lookup_errors
        } else {
            &mut self.lookup_errors
        };
        // 按商店分页并发读取注册页，批间仍允许前台操作抢占。
        for batch in hits.chunks(PAGE) {
            ensure!(keep(), "检查已中断");
            let results = candidates(feed, source, batch, &self.items, keep)?;
            for ((id, _), result) in batch.iter().zip(results) {
                ensure!(keep(), "检查已中断");
                // 每项的候选和确认一起交付；下一项中断也不能让旧包沿用新确认。
                if let Some(refreshed) = &mut self.refreshed {
                    refreshed.insert(id.clone());
                }
                // 单项失败保留签名缓存，继续检查同源其他插件。只有中断才停止推进游标。
                match result {
                    Ok(candidates) => {
                        errors.remove(id);
                        self.checked.insert(id.to_owned());
                        if candidates.is_empty() {
                            self.items.remove(id);
                        } else {
                            self.items.insert(id.to_owned(), candidates);
                        }
                    }
                    Err(error) => {
                        self.checked.remove(id);
                        let message = format!("检查「{}」的 {id} 失败：{error:#}", source.name);
                        errors.insert(id.to_owned(), message);
                    }
                }
            }
        }
        Ok(())
    }
}

// 候选和历史更新都要核对签名正文与注册页请求的身份。
pub(super) fn verified(xml: &[u8], id: &str, version: &str) -> Option<package::Verified> {
    package::verify_manifest(xml)
        .ok()
        .filter(|p| p.release.id == id && p.release.version == version)
}

fn candidates(
    feed: &Feed,
    source: &Source,
    batch: &[(String, Option<u64>)],
    cache: &BTreeMap<String, Vec<Candidate>>,
    keep: &impl Fn() -> bool,
) -> Result<Vec<Result<Vec<Candidate>>>> {
    let pages = feed.versions_batch(batch.iter().map(|(id, _)| id.as_str()))?;
    let mut results = Vec::with_capacity(batch.len());
    let mut versions = Vec::with_capacity(batch.len());
    for page in pages {
        let mut listed = Vec::new();
        results.push(page.map(|releases| {
            listed.extend(
                releases
                    .into_iter()
                    .filter_map(|r| Some((version(&r.version).ok()?, r))),
            );
            listed.sort_unstable_by_key(|v| Reverse(v.0));
            listed.dedup_by_key(|v| v.0);
            Vec::<Candidate>::new()
        }));
        versions.push(Arc::<[_]>::from(listed));
    }
    let mut remaining: Vec<_> = versions.iter().map(|v| v.iter()).collect();
    // 每轮每个 ID 最多查一个版本；只有验签不通过或不兼容才回退，避免预取全部历史清单。
    loop {
        ensure!(keep(), "检查已中断");
        let mut pending = Vec::new();
        for (i, result) in results.iter_mut().enumerate() {
            let Ok(found) = result else { continue };
            let (id, downloads) = &batch[i];
            while found.last().is_none_or(|c| c.incompatible.is_some()) {
                let Some((_, release)) = remaining[i].next() else {
                    break;
                };
                // NuShelf 版本不可覆盖，只有注册页仍列出的版本才可复用验签结果。
                let cached = cache
                    .get(id)
                    .into_iter()
                    .flatten()
                    .find(|c| c.package.release.version == release.version);
                let Some(c) = cached else {
                    pending.push((i, release));
                    break;
                };
                found.push(Candidate {
                    downloads: *downloads,
                    published: release.published.clone(),
                    versions: versions[i].clone(),
                    ..c.clone()
                });
            }
        }
        if pending.is_empty() {
            return Ok(results);
        }
        let requests = pending
            .iter()
            .map(|(i, r)| (batch[*i].0.as_str(), r.version.as_str()));
        let manifests = feed.manifests_batch(requests, None)?;
        for ((i, release), xml) in pending.into_iter().zip(manifests) {
            let (id, downloads) = &batch[i];
            let candidate = xml.and_then(|xml| {
                verified(&xml, id, &release.version)
                    .map(|p| Candidate::new(p, source.clone(), *downloads))
                    .transpose()
            });
            match candidate {
                Ok(Some(mut c)) => {
                    c.published = release.published.clone();
                    c.versions = versions[i].clone();
                    results[i].as_mut().expect("已读取注册页").push(c);
                }
                Ok(None) => {}
                Err(e) => results[i] = Err(e),
            }
        }
    }
}
