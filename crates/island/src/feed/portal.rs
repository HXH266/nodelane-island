//! 邀请制平台只收待审包，携带令牌的请求始终直连且禁止跳转。
use super::{JSON_LIMIT, Response, address, authorized, query_value};
use anyhow::{Context, Result, bail, ensure};
use island_script::package;
use serde::{Deserialize, de::DeserializeOwned};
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

fn bearer(token: &str) -> Result<String> {
    ensure!(
        token.starts_with("kfr_")
            && token.len() == 44
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)),
        "请输入开发者平台生成的投稿令牌"
    );
    Ok(format!("Authorization: Bearer {token}"))
}

fn reply<T: DeserializeOwned>(response: Response, expected: u32) -> Result<T> {
    // 不把可能回显凭据的错误响应写进终端。
    match response.status {
        s if s == expected => {}
        401 => bail!("投稿令牌无效或已撤销，请重新登录"),
        403 => bail!("请使用开发者账号生成带发布权限的 API 令牌，或核对插件归属"),
        409 => bail!("请核对版本号、签名，或先处理已有的待审版本"),
        400 | 422 => {
            bail!("平台拒绝上传，请核对签名包、截图归属及源码 ZIP")
        }
        s => bail!("开发者平台请求失败：HTTP {s}"),
    }
    serde_json::from_slice(&response.body).context("开发者平台返回的记录格式无效")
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
        let mut url = format!("{}/api/submissions", self.0);
        if let Some(id) = before {
            url.push_str(&format!("?before={id}"));
        }
        let response = authorized(&url, "GET", &bearer(token)?, None, JSON_LIMIT)?;
        let items: Vec<Submission> = reply(response, 200)?;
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
        let url = format!("{}/api/submissions", self.0);
        let authorization = bearer(token)?;
        let send = |mime: &str, body: &[u8]| {
            authorized(&url, "POST", &authorization, Some((mime, body)), JSON_LIMIT)
        };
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
            send(&format!("multipart/form-data; boundary={boundary}"), &body)?
        } else {
            send("application/octet-stream", data)?
        };
        let item: Submission = reply(response, 201)?;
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
            png.starts_with(b"\x89PNG\r\n\x1a\n")
                && png.len() as u64 <= island_core::prefs::store::StoreImage::MAX_SCREENSHOT,
            "请使用不超过 8 MiB 的 PNG"
        );
        ensure!(
            (1..=160).contains(&alt.chars().count()) && !alt.contains(char::is_control),
            "请输入 1–160 字的截图说明"
        );
        let url = format!("{}/api/screenshots?alt={}", self.0, query_value(alt));
        let response = authorized(
            &url,
            "POST",
            &bearer(token)?,
            Some(("image/png", png)),
            JSON_LIMIT,
        )?;
        let [link]: [serde_json::Value; 1] = reply(response, 201)?;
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
