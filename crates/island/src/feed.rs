//! NuShelf v0.2.0 的同步客户端。所有网络操作由调用方在后台线程执行。

mod catalog;
mod portal;
#[cfg(test)]
mod tests;
mod transport;

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, de::DeserializeOwned};
use ureq::{
    Agent, Body,
    http::{HeaderValue, Method, Response, StatusCode},
};
use url::Position;

pub use catalog::Cursor;
pub use portal::{Portal, Submission};
use transport::{Network, address, bytes};
pub use transport::{public_download, public_file, screenshot};

const INDEX: &str = "/v3/index.json";
const SEARCH: &str = "/v3/search";
const REGISTRATION: &str = "/v3/registration";
const FLAT: &str = "/v3/flatcontainer";
const PUBLISH: &str = "/api/v2/package";
const ASSETS: &str = "/api/packages";
const MIB: u64 = 1024 * 1024;
const PACKAGE_LIMIT: u64 = 64 * MIB;

#[derive(Clone)]
pub struct Feed {
    base: String,
    agent: Agent,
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
    listed: bool,
    pub version: String,
    #[serde(default, deserialize_with = "published")]
    pub published: Option<String>,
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
    Ok(format!("{}{prefix}{INDEX}", &url[..Position::BeforePath]))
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

fn json<T: DeserializeOwned>(response: Response<Body>) -> Result<T> {
    Ok(serde_json::from_slice(&bytes(response, 4 * MIB)?)?)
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
        let index = normalize(index)?;
        let agent = Network::Feed.agent();
        let service: Index = json(agent.get(&index).call()?)?;
        ensure!(service.version == "3.0.0", "不支持的服务索引版本");
        let base = index.strip_suffix(INDEX).expect("已规范化索引");
        // 同站点的不同命名源也有独立归属。逐项核对固定端点，绝不直接请求索引给出的链接。
        for (kind, path) in [
            ("SearchQueryService", SEARCH),
            ("RegistrationsBaseUrl", REGISTRATION),
            ("PackageBaseAddress", FLAT),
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
            agent,
        })
    }

    pub fn search(&self, query: &str, skip: usize, take: usize) -> Result<Page> {
        ensure!(
            query.len() <= 256 && skip <= 100_000 && take <= 100,
            "超出 NuShelf 搜索参数限制"
        );
        let response = self
            .agent
            .get(format!("{}{SEARCH}", self.base))
            .query("q", query)
            .query("skip", skip.to_string())
            .query("take", take.to_string())
            .call()?;
        let page: Page = json(response)?;
        ensure!(
            page.items.len() <= take && page.items.len() <= page.total,
            "搜索结果超出分页范围"
        );
        Ok(page)
    }

    pub fn versions(&self, id: &str) -> Result<Vec<Release>> {
        #[derive(Deserialize)]
        struct Items<T> {
            items: Vec<T>,
        }
        #[derive(Deserialize)]
        struct Leaf {
            #[serde(rename = "catalogEntry")]
            entry: Release,
        }

        let id = segment(id)?;
        let response = self
            .agent
            .get(format!("{}{REGISTRATION}/{id}/index.json", self.base))
            .call()?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(Vec::new());
        }
        // NuShelf 每 64 版内嵌一页；页 @id 是 #page/... 锚点，不是要再请求的 URL。
        let index: Items<Items<Leaf>> = json(response)?;
        Ok(index
            .items
            .into_iter()
            .flat_map(|page| page.items)
            .filter(|leaf| leaf.entry.listed)
            .map(|leaf| leaf.entry)
            .collect())
    }

    pub fn manifest(&self, id: &str, version: &str) -> Result<Vec<u8>> {
        let (id, version) = (segment(id)?, segment(version)?);
        let url = format!("{}{FLAT}/{id}/{version}/{id}.nuspec", self.base);
        bytes(self.agent.get(url).call()?, 256 * 1024)
    }

    pub fn download(&self, id: &str, version: &str) -> Result<Vec<u8>> {
        let (id, version) = (segment(id)?, segment(version)?);
        let url = format!("{}{FLAT}/{id}/{version}/{id}.{version}.nupkg", self.base);
        bytes(self.agent.get(url).call()?, PACKAGE_LIMIT)
    }

    pub fn icon(&self, id: &str, version: &str) -> Result<Vec<u8>> {
        let (id, version) = (segment(id)?, segment(version)?);
        let url = format!("{}{ASSETS}/{id}/{version}/icon", self.base);
        bytes(self.agent.get(url).call()?, MIB)
    }

    pub fn readme(&self, id: &str, version: &str) -> Result<Option<String>> {
        #[derive(Deserialize)]
        struct Assets {
            #[serde(rename = "readmeHtml")]
            readme: Option<String>,
        }
        let (id, version) = (segment(id)?, segment(version)?);
        let url = format!("{}{ASSETS}/{id}/{version}/assets", self.base);
        let assets: Assets = json(self.agent.get(url).call()?)?;
        Ok(assets.readme)
    }

    /// 新发布或该版本已经存在时均返回成功；调用方须回读并核对发行包。
    pub fn publish(&self, data: &[u8], api_key: &str) -> Result<()> {
        ensure!(
            !data.is_empty() && data.len() as u64 <= PACKAGE_LIMIT,
            "插件包为空或过大"
        );
        let response = self
            .agent
            .put(format!("{}{PUBLISH}", self.base))
            .header("X-NuGet-ApiKey", key(api_key)?)
            .header("Content-Type", "application/octet-stream")
            .send(data)?;
        write_result(Method::PUT, response)
    }

    pub fn unlist(&self, id: &str, version: &str, api_key: &str) -> Result<()> {
        let (id, version) = (segment(id)?, segment(version)?);
        let response = self
            .agent
            .delete(format!("{}{PUBLISH}/{id}/{version}", self.base))
            .header("X-NuGet-ApiKey", key(api_key)?)
            .call()?;
        write_result(Method::DELETE, response)
    }
}

fn key(api_key: &str) -> Result<HeaderValue> {
    ensure!(
        !api_key.is_empty() && api_key.bytes().all(|c| c.is_ascii_graphic()),
        "无效的 API 密钥"
    );
    let mut value = HeaderValue::from_str(api_key)?;
    value.set_sensitive(true);
    Ok(value)
}

fn write_result(method: Method, response: Response<Body>) -> Result<()> {
    let status = response.status();
    match status {
        s if s.is_success() => return Ok(()),
        StatusCode::UNAUTHORIZED => bail!("HTTP 401：API 密钥无效"),
        StatusCode::FORBIDDEN | StatusCode::CONFLICT => {}
        _ => bail!("请求失败：HTTP {status}"),
    }
    // 409 还可能是配额耗尽或上游锁定。只识别已知错误，避免把可能回显密钥的响应带进日志。
    #[derive(Deserialize)]
    struct Failure {
        error: String,
    }
    let failure = response
        .into_body()
        .into_with_config()
        .limit(4096)
        .read_to_vec()
        .ok()
        .and_then(|data| serde_json::from_slice::<Failure>(&data).ok());
    match (status, failure.as_ref().map(|f| f.error.as_str())) {
        (
            StatusCode::CONFLICT,
            Some("This package version already exists; versions are immutable"),
        ) if method == Method::PUT => Ok(()),
        (StatusCode::CONFLICT, Some("Publication quota exceeded")) => {
            bail!("HTTP 409：发布配额已用尽")
        }
        (StatusCode::FORBIDDEN, Some("Package belongs to another profile")) => {
            bail!("HTTP 403：此包 ID 已归其他发布者所有")
        }
        (StatusCode::FORBIDDEN, _) => bail!("HTTP 403：没有此源或此包的操作权限"),
        _ => bail!("请求失败：HTTP {status}"),
    }
}
