//! 邀请制平台只收待审包，沿用插件源的直连、系统证书、超时和禁跳转策略。
use super::{MIB, Network, address};
use anyhow::{Context, Result, bail, ensure};
use island_script::package;
use serde::{Deserialize, de::DeserializeOwned};
use ureq::{
    Body,
    http::{HeaderValue, Response, StatusCode},
};
use url::Position;

pub struct Portal(String);

#[derive(Deserialize)]
pub struct Submission {
    pub id: u64,
    pub plugin: String,
    pub version: String,
    pub state: String,
    pub reason: Option<String>,
    digest: String,
    #[serde(rename = "sourceDigest")]
    source_digest: Option<String>,
}

fn bearer(token: &str) -> Result<HeaderValue> {
    ensure!(
        token.starts_with("kfr_")
            && token.len() == 44
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)),
        "请输入开发者平台生成的投稿令牌"
    );
    let mut value = HeaderValue::from_str(&format!("Bearer {token}"))?;
    value.set_sensitive(true);
    Ok(value)
}

fn reply<T: DeserializeOwned>(response: Response<Body>, expected: StatusCode) -> Result<T> {
    // 不把可能回显凭据的错误响应写进终端。
    match response.status() {
        s if s == expected => {}
        StatusCode::UNAUTHORIZED => bail!("投稿令牌无效或已撤销，请重新登录"),
        StatusCode::FORBIDDEN => bail!("请使用开发者账号生成带发布权限的 API 令牌，或核对插件归属"),
        StatusCode::CONFLICT => bail!("请核对版本号、签名，或先处理已有的待审版本"),
        StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => {
            bail!("平台拒绝上传，请核对签名包、截图归属及源码 ZIP")
        }
        s => bail!("开发者平台请求失败：HTTP {s}"),
    }
    let bytes = response
        .into_body()
        .into_with_config()
        .limit(4 * MIB)
        .read_to_vec()?;
    serde_json::from_slice(&bytes).context("开发者平台返回的记录格式无效")
}

impl Portal {
    pub const PAGE_SIZE: usize = 100;

    pub fn new(input: &str) -> Result<Self> {
        let input = input.trim();
        let url = address(input)?;
        ensure!(
            url.path() == "/"
                && !input.contains('%')
                && !input.split('/').any(|s| matches!(s, "." | "..")),
            "请指定开发者平台根地址"
        );
        Ok(Self(url[..Position::BeforePath].to_owned()))
    }

    pub fn origin(&self) -> &str {
        &self.0
    }

    pub fn submissions(&self, token: &str, before: Option<u64>) -> Result<Vec<Submission>> {
        let mut request = Network::Feed
            .agent()
            .get(format!("{}/api/submissions", self.0));
        if let Some(id) = before {
            request = request.query("before", id.to_string());
        }
        let response = request.header("Authorization", bearer(token)?).call()?;
        let items: Vec<Submission> = reply(response, StatusCode::OK)?;
        // 拒绝重复页，避免错误的游标导致 status 永远打印同一批记录。
        ensure!(
            items.len() <= Self::PAGE_SIZE
                && items
                    .iter()
                    .all(|item| item.id > 0 && before.is_none_or(|id| item.id < id)),
            "平台返回的提交编号超出分页范围"
        );
        Ok(items)
    }

    pub fn submit(&self, token: &str, data: &[u8], source: Option<&[u8]>) -> Result<Submission> {
        let release = package::verify_package(data)?.release;
        let digest = package::sha256(data);
        let request = Network::Feed
            .agent()
            .post(format!("{}/api/submissions", self.0))
            .header("Authorization", bearer(token)?);
        let mut source_digest = None;
        let response = if let Some(zip) = source {
            ensure!(
                (data.len() + zip.len()) as u64 <= package::MAX_PACKAGE,
                "原包与源码 ZIP 合计不能超过 64 MiB"
            );
            ensure!(zip.starts_with(b"PK\x03\x04"), "请选择非空的源码 ZIP");
            let sha = package::sha256(zip);
            // 两份内容共同决定分隔符，固定文件名避免发送本机路径。
            let boundary = format!("island-{}{}", &digest[..24], &sha[..24]);
            source_digest = Some(sha);
            let body = [
                format!("--{boundary}\r\nContent-Disposition: form-data; name=\"package\"; filename=\"plugin.island\"\r\n\r\n").as_bytes(),
                data,
                format!("\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"sourceArchive\"; filename=\"source.zip\"\r\n\r\n").as_bytes(),
                zip,
                format!("\r\n--{boundary}--\r\n").as_bytes(),
            ].concat();
            request
                .header(
                    "Content-Type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .send(body.as_slice())?
        } else {
            request
                .header("Content-Type", "application/octet-stream")
                .send(data)?
        };
        let item: Submission = reply(response, StatusCode::CREATED)?;
        // 回执绑定整个 .island（包括商店资料），不能用内层 plugin.zip 的摘要代替。
        ensure!(
            item.id > 0
                && item.state == "pending"
                && item.plugin == release.id
                && item.version == release.version
                && item.digest == digest
                && item.source_digest == source_digest,
            "提审回执与本地包或源码附件不符，请登录平台核对"
        );
        Ok(item)
    }

    pub fn screenshot(&self, token: &str, png: &[u8], alt: &str) -> Result<String> {
        let alt = alt.trim();
        ensure!(
            png.starts_with(b"\x89PNG\r\n\x1a\n") && png.len() as u64 <= 8 * MIB,
            "请使用不超过 8 MiB 的 PNG"
        );
        ensure!(
            (1..=160).contains(&alt.chars().count()) && !alt.contains(char::is_control),
            "请输入 1–160 字的截图说明"
        );
        let response = Network::Feed
            .agent()
            .post(format!("{}/api/screenshots", self.0))
            .query("alt", alt)
            .header("Authorization", bearer(token)?)
            .header("Content-Type", "image/png")
            .send(png)?;
        let [link]: [serde_json::Value; 1] = reply(response, StatusCode::CREATED)?;
        // 比较时规范化主机名和默认端口，写清单时保留平台要求逐字匹配的原始直链。
        let url = link["url"].as_str().context("截图回执缺少直链")?;
        let expected = format!("{}/screenshots/{}.png", self.0, package::sha256(png));
        ensure!(
            address(url)?.as_str() == expected && link["alt"] == alt,
            "截图回执与原图不符"
        );
        Ok(serde_json::json!([{"url": url, "alt": alt}]).to_string())
    }
}
