//! NuShelf v0.2.0 的同步客户端。所有网络操作由调用方在后台线程执行。

mod catalog;
mod portal;
#[cfg(test)]
mod tests;
mod transport;

use anyhow::{Context, Result, bail, ensure};
use island_core::prefs::store::Sort;
use island_script::package::MAX_PACKAGE;
use serde::{Deserialize, de::DeserializeOwned};
use url::Position;

pub use catalog::Cursor;
use island_http::{Network, Response};
pub use portal::{Portal, Submission};
use transport::{address, authorized};

const INDEX: &str = "/v3/index.json";
const SEARCH: &str = "/v3/search";
const REGISTRATION: &str = "/v3/registration";
const FLAT: &str = "/v3/flatcontainer";
const PUBLISH: &str = "/api/v2/package";
const ASSETS: &str = "/api/packages";
const JSON_LIMIT: u64 = 4 << 20;

#[derive(Clone)]
pub struct Feed {
    base: String,
    flat: String,
    network: Network,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Page {
    #[serde(rename = "totalHits")]
    pub total: usize,
    #[serde(rename = "data")]
    pub items: Vec<Hit>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Hit {
    pub id: String,
    pub version: String,
    /// 仅此源内该 ID 的所有版本累计下载量。
    #[serde(rename = "totalDownloads")]
    pub downloads: Option<u64>,
}

#[derive(Deserialize)]
pub struct Release {
    #[serde(rename = "catalogEntry")]
    pub entry: Entry,
    #[serde(rename = "packageContent")]
    package_content: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    listed: bool,
    pub version: String,
    package_content: Option<String>,
    icon_url: Option<String>,
    screenshot_urls: Option<Vec<Option<String>>>,
    #[serde(default, deserialize_with = "published")]
    pub published: Option<String>,
}

impl Release {
    pub fn screenshot_url(&self, index: usize) -> Option<String> {
        let urls = self.entry.screenshot_urls.as_ref()?;
        urls.get(index)?.clone().filter(|url| !url.is_empty())
    }
}

fn published<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    // 展示字段异常不能阻断验签、选版或同源其他版本的更新。
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::String(s) if s.len() <= 40 => Some(s),
        _ => None,
    })
}

/// 根站、命名源和完整索引地址统一用完整的服务索引 URL 标识。
pub fn normalize(input: &str) -> Result<String> {
    Ok(service_index(input)?.0)
}

fn service_index(input: &str) -> Result<(String, Network)> {
    let input = input.trim();
    let url = address(input)?;
    let path = url.path().strip_suffix('/').unwrap_or(url.path());
    let prefix = path.strip_suffix(INDEX).unwrap_or(path);
    // 禁止 URL 解析器把上级目录或编码后的路径折叠成另一个源。
    ensure!(
        !input.contains('%') && !input.split('/').any(|s| matches!(s, "." | "..")),
        "源地址不能包含路径别名"
    );
    ensure!(
        prefix.is_empty()
            || prefix.strip_prefix("/feeds/").is_some_and(|name| {
                name.len() <= 40
                    && name.starts_with(|c: char| c.is_ascii_lowercase())
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            }),
        "请输入 NuShelf 根站或命名源的服务索引地址"
    );
    Ok((
        format!("{}{prefix}{INDEX}", &url[..Position::BeforePath]),
        Network::feed(&url),
    ))
}

#[derive(Deserialize)]
struct Index {
    version: String,
    resources: Vec<Resource>,
}

#[derive(Deserialize)]
struct Resource {
    #[serde(rename = "@type")]
    kind: String,
    #[serde(rename = "@id")]
    url: String,
}

fn json<T: DeserializeOwned>(response: Response) -> Result<T> {
    Ok(serde_json::from_slice(&response.bytes()?)?)
}

fn query_value(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

// 只约束路径段，版本语义由包校验层判定。命名源会二次分派请求，不能接受转义分隔符。
fn segment(value: &str) -> Result<String> {
    ensure!(
        value.len() <= 128
            && !matches!(value, "" | "." | "..")
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_' | b'+')),
        "无效的包 ID 或版本路径"
    );
    Ok(value.to_ascii_lowercase())
}

impl Feed {
    pub fn connect(index: &str) -> Result<Self> {
        let (index, network) = service_index(index)?;
        Self::open(&index, network)
    }

    /// CLI 发布和下架的索引读取、回读确认也走直连。
    pub fn publisher(index: &str) -> Result<Self> {
        Self::open(&normalize(index)?, Network::Direct)
    }

    fn open(index: &str, network: Network) -> Result<Self> {
        let service: Index = json(network.get(index, JSON_LIMIT)?)?;
        ensure!(service.version == "3.0.0", "不支持的服务索引版本");
        let base = index.strip_suffix(INDEX).expect("已规范化索引");
        // 文件服务可独立部署。查询、归属和携带密钥的发布操作仍留在所选源。
        let flat = service
            .resources
            .iter()
            .find(|r| r.kind.split('/').next() == Some("PackageBaseAddress"))
            .context("服务索引缺少 PackageBaseAddress")?;
        for (kind, path) in [
            ("SearchQueryService", SEARCH),
            ("RegistrationsBaseUrl", REGISTRATION),
            ("PackagePublish", PUBLISH),
        ] {
            let mut found = false;
            for resource in &service.resources {
                if resource.kind.split('/').next() == Some(kind) {
                    let endpoint = address(&resource.url)?;
                    ensure!(
                        endpoint.as_str().trim_end_matches('/') == format!("{base}{path}"),
                        "{kind} 不属于所选源的标准端点"
                    );
                    found = true;
                }
            }
            ensure!(found, "服务索引缺少 {kind}");
        }
        Ok(Self {
            base: base.to_owned(),
            flat: flat.url.clone(),
            network,
        })
    }

    pub fn search(&self, query: &str, skip: usize, take: usize, sort: Sort) -> Result<Page> {
        ensure!(
            query.len() <= 256 && skip <= 100_000 && take <= 100,
            "超出 NuShelf 搜索参数限制"
        );
        // 必须先在源内排序再分页；NuShelf 的 name 按包 ID 排列。
        let sort = match sort {
            Sort::Recent => "recent",
            Sort::Relevance => "relevance",
            Sort::Downloads => "downloads",
            Sort::Name => "name",
        };
        let url = format!(
            "{}{SEARCH}?q={}&skip={skip}&take={take}&sort={sort}",
            self.base,
            query_value(query)
        );
        let page: Page = json(self.network.get(&url, JSON_LIMIT)?)?;
        ensure!(
            page.items.len() <= take && page.items.len() <= page.total,
            "搜索结果超出分页范围"
        );
        Ok(page)
    }

    pub fn versions(&self, id: &str) -> Result<Vec<Release>> {
        self.versions_batch([id])?.next().expect("单个注册页")
    }

    pub fn versions_batch<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> Result<impl Iterator<Item = Result<Vec<Release>>>> {
        let requests = ids.into_iter().map(|id| -> Result<_> {
            let id = segment(id)?;
            let url = format!("{}{REGISTRATION}/{id}/index.json", self.base);
            Ok(self.network.prepare(&url, JSON_LIMIT)?)
        });
        Ok(island_http::batch(requests, None)?
            .into_iter()
            .map(|response| response.and_then(Self::releases)))
    }

    fn releases(response: Response) -> Result<Vec<Release>> {
        #[derive(Deserialize)]
        struct Items<T> {
            items: Vec<T>,
        }
        if response.status == 404 {
            return Ok(Vec::new());
        }
        // NuShelf 每 64 版内嵌一页；页 @id 是 #page/... 锚点，不是要再请求的 URL。
        let index: Items<Items<Release>> = json(response)?;
        Ok(index
            .items
            .into_iter()
            .flat_map(|page| page.items)
            .filter(|leaf| leaf.entry.listed)
            .collect())
    }

    pub fn manifest(&self, id: &str, version: &str) -> Result<Vec<u8>> {
        self.manifests_batch([(id, version)], None)?
            .pop()
            .expect("单份清单")
    }

    fn package_url(&self, path: &str) -> String {
        // 在目录的查询参数和片段之前追加文件路径，保留原始签名参数。
        let (dir, suffix) = self
            .flat
            .split_at(self.flat.find(['?', '#']).unwrap_or(self.flat.len()));
        format!("{}{path}{suffix}", dir.trim_end_matches('/'))
    }

    pub fn manifests_batch<'a>(
        &self,
        releases: impl IntoIterator<Item = (&'a str, &'a str)>,
        cancel: Option<&island_http::Cancellation>,
    ) -> Result<Vec<Result<Vec<u8>>>> {
        let requests = releases.into_iter().map(|(id, version)| -> Result<_> {
            let (id, version) = (segment(id)?, segment(version)?);
            let url = self.package_url(&format!("/{id}/{version}/{id}.nuspec"));
            Ok(self.network.prepare(&url, 256 * 1024)?)
        });
        Ok(island_http::batch(requests, cancel)?
            .into_iter()
            .map(|response| Ok(response?.bytes()?))
            .collect())
    }

    pub fn download(&self, id: &str, release: &Release) -> Result<Vec<u8>> {
        let (id, version) = (segment(id)?, segment(&release.entry.version)?);
        let path = format!("/{id}/{version}/{id}.{version}.nupkg");
        // NuShelf 在两层重复原站地址，不能让它覆盖另一层的镜像或独立包目录。
        let original = format!("{}{FLAT}{path}", self.base);
        let url = [&release.package_content, &release.entry.package_content]
            .into_iter()
            .flatten()
            .find(|&url| !url.is_empty() && url != &original)
            .cloned()
            .unwrap_or_else(|| self.package_url(&path));
        Ok(self.network.bytes(&url, MAX_PACKAGE)?)
    }

    pub fn icon_url(&self, id: &str, version: &str, release: Option<&Release>) -> Result<String> {
        let link = release.and_then(|r| r.entry.icon_url.as_ref());
        if let Some(url) = link.filter(|url| !url.is_empty()) {
            return Ok(url.clone());
        }
        let (id, version) = (segment(id)?, segment(version)?);
        Ok(format!("{}{ASSETS}/{id}/{version}/icon", self.base))
    }

    pub fn readme(&self, id: &str, version: &str) -> Result<Option<String>> {
        #[derive(Deserialize)]
        struct Assets {
            #[serde(rename = "readmeHtml")]
            readme: Option<String>,
        }
        let (id, version) = (segment(id)?, segment(version)?);
        let url = format!("{}{ASSETS}/{id}/{version}/assets", self.base);
        let assets: Assets = json(self.network.get(&url, JSON_LIMIT)?)?;
        Ok(assets.readme)
    }

    /// 新发布或该版本已经存在时均返回成功；调用方须回读并核对发行包。
    pub fn publish(&self, data: &[u8], api_key: &str) -> Result<()> {
        ensure!(
            !data.is_empty() && data.len() as u64 <= MAX_PACKAGE,
            "插件包为空或过大"
        );
        write(&format!("{}{PUBLISH}", self.base), api_key, Some(data))
    }

    pub fn unlist(&self, id: &str, version: &str, api_key: &str) -> Result<()> {
        let (id, version) = (segment(id)?, segment(version)?);
        write(
            &format!("{}{PUBLISH}/{id}/{version}", self.base),
            api_key,
            None,
        )
    }
}

fn write(url: &str, api_key: &str, data: Option<&[u8]>) -> Result<()> {
    ensure!(
        !api_key.is_empty() && api_key.bytes().all(|c| c.is_ascii_graphic()),
        "无效的 API 密钥"
    );
    let response = authorized(
        url,
        if data.is_some() { "PUT" } else { "DELETE" },
        &format!("X-NuGet-ApiKey: {api_key}"),
        data.map(|bytes| ("application/octet-stream", bytes)),
        4096,
    )?;
    let status = response.status;
    match status {
        200..=299 => return Ok(()),
        401 => bail!("HTTP 401：API 密钥无效"),
        403 | 409 => {}
        _ => bail!("请求失败：HTTP {status}"),
    }
    // 409 还可能是配额耗尽或上游锁定。只识别已知错误，避免把可能回显密钥的响应带进日志。
    #[derive(Deserialize)]
    struct Failure {
        error: String,
    }
    let failure = serde_json::from_slice::<Failure>(&response.body).ok();
    match (status, failure.as_ref().map(|f| f.error.as_str())) {
        (409, Some("This package version already exists; versions are immutable"))
            if data.is_some() =>
        {
            Ok(())
        }
        (409, Some("Publication quota exceeded")) => {
            bail!("HTTP 409：发布配额已用尽")
        }
        (403, Some("Package belongs to another profile")) => {
            bail!("HTTP 403：此包 ID 已归其他发布者所有")
        }
        (403, _) => bail!("HTTP 403：没有此源或此包的操作权限"),
        _ => bail!("请求失败：HTTP {status}"),
    }
}
