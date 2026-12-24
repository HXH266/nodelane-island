use super::{Feed, JSON_LIMIT, address, json};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Deserializer, de::Error};
use toml::value::Datetime;

#[derive(Clone)]
pub struct Cursor {
    etag: String,
    time: Datetime,
}

#[derive(Deserialize)]
struct Batch<T> {
    #[serde(rename = "commitTimeStamp", deserialize_with = "utc")]
    time: Datetime,
    count: usize,
    items: Vec<T>,
}

#[derive(Deserialize)]
struct Page {
    #[serde(rename = "commitTimeStamp", deserialize_with = "utc")]
    time: Datetime,
    #[serde(rename = "@id")]
    url: String,
}

#[derive(Deserialize)]
struct Event {
    #[serde(rename = "commitTimeStamp", deserialize_with = "utc")]
    time: Datetime,
    #[serde(rename = "nuget:id")]
    id: String,
}

// NuShelf 的提交时间严格递增。只比较 UTC，不能按字符串比较位数不同的小数秒。
fn utc<'de, D: Deserializer<'de>>(d: D) -> Result<Datetime, D::Error> {
    let value = String::deserialize(d)?;
    let time = value.parse::<Datetime>().map_err(D::Error::custom)?;
    if !value.ends_with('Z') || time.time.is_none() {
        return Err(D::Error::custom("无效的 Catalog 时间"));
    }
    Ok(time)
}

impl Feed {
    /// 首次只取基线。逐页撤销旧确认，即使下一页失败也不能凭旧票据下载下架包。
    pub fn catalog(
        &self,
        since: Option<&Cursor>,
        keep: impl Fn() -> bool,
        mut invalidate: impl FnMut(&str),
    ) -> Result<Cursor> {
        let root = format!("{}/v3/catalog", self.base);
        let mut request = self
            .network
            .prepare(&format!("{root}/index.json"), JSON_LIMIT)?;
        if let Some(old) = since {
            request = request.if_none_match(&old.etag)?;
        }
        let response = request.send(None)?;
        if response.status == 304 {
            return since.cloned().context("首次读取 Catalog 返回 304");
        }
        let etag = response
            .headers()
            .find(|(name, _)| name.eq_ignore_ascii_case(b"etag"))
            .map(|(_, value)| str::from_utf8(value).map(str::to_owned))
            .transpose()?;
        let index: Batch<Page> = json(response)?;
        let etag = etag.context("Catalog 缺少 ETag")?;
        let tag = etag.strip_prefix("W/").unwrap_or(&etag);
        ensure!(
            tag.strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .is_some_and(|s| s.bytes().all(|b| b.is_ascii_graphic() && b != b'"')),
            "无效的 Catalog ETag"
        );
        let time = index.time;
        // 空源以 Unix 纪元为起点。摘要缺页时不能用索引时间跳过未读提交。
        let last = index
            .items
            .last()
            .map_or("1970-01-01T00:00:00Z".parse()?, |p| p.time);
        ensure!(
            index.items.len() == index.count
                && last == time
                && since.is_none_or(|old| time >= old.time),
            "Catalog 索引异常"
        );
        let prefix = format!("{root}/pages/");
        for page in index.items {
            let end = page.time;
            ensure!(end <= time, "Catalog 页超出索引");
            let Some(old) = since.filter(|old| old.time < end) else {
                continue;
            };
            // 与服务索引统一主机大小写和默认端口，只请求本命名源的数字页码。
            let url = address(&page.url)?;
            let number = url
                .as_str()
                .strip_prefix(&prefix)
                .and_then(|s| s.strip_suffix(".json"));
            ensure!(
                number.is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())),
                "无效的 Catalog 页地址"
            );
            ensure!(keep(), "检查已中断");
            let batch: Batch<Event> = json(self.network.get(url.as_str(), JSON_LIMIT)?)?;
            // 读页时可能又有追加。必须读到摘要对应的提交，只处理本次索引覆盖的范围。
            ensure!(
                batch.items.len() == batch.count
                    && batch.count <= 500
                    && batch.time >= end
                    && batch.items.iter().any(|event| event.time == end),
                "Catalog 页不完整"
            );
            for mut event in batch.items {
                if old.time < event.time && event.time <= end {
                    event.id.make_ascii_lowercase();
                    invalidate(&event.id);
                }
            }
        }
        Ok(Cursor { etag, time })
    }
}
