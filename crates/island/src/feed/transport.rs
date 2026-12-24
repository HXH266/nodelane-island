use anyhow::{Result, ensure};
use island_http::{
    Network, Response,
    curl::easy::{Easy, Handler, List, ReadError},
};
use island_script::package;
use std::{io::Read, time::Duration};
use url::Url;

pub(super) fn address(input: &str) -> Result<Url> {
    let url = Url::parse(input)?;
    ensure!(
        input.split_once("://").is_some_and(|(scheme, rest)| {
            scheme.eq_ignore_ascii_case(url.scheme())
                && !rest.starts_with('/')
                && !rest.split('/').next().unwrap_or_default().contains('@')
        }) && !input.contains('\\')
            && !input.chars().any(char::is_control)
            && url.query().is_none()
            && url.fragment().is_none(),
        "请使用无凭据、查询参数和片段的绝对地址"
    );
    ensure!(
        url.scheme() == "https"
            || (url.scheme() == "http" && matches!(Network::feed(&url), Network::Direct)),
        "仅支持 HTTPS，回环开发地址可用 HTTP"
    );
    Ok(url)
}

/// 凭据请求独占直连句柄，不进入匿名连接池。
pub(super) fn authorized(
    url: &str,
    method: &str,
    authorization: &str,
    payload: Option<(&str, &[u8])>,
    limit: u64,
) -> Result<Response> {
    let mut easy = Easy::new();
    easy.url(url)?;
    easy.proxy("")?;
    easy.connect_timeout(Duration::from_secs(10))?;
    easy.timeout(Duration::from_secs(60))?;
    easy.max_filesize(limit)?;
    let mut headers = List::new();
    headers.append(authorization)?;
    if let Some((mime, data)) = payload {
        // 禁止大文件上传收到 417 后由 libcurl 自动重发投稿。
        headers.append("Expect:")?;
        headers.append(&format!("Content-Type: {mime}"))?;
        easy.post(true)?;
        easy.post_field_size(data.len() as u64)?;
    }
    easy.http_headers(headers)?;
    easy.custom_request(method)?;
    let mut response = Response::default();
    let mut headers_complete = false;
    let result = {
        let mut transfer = easy.transfer();
        // 直接借用包数据，不为 libcurl 再复制一份最多 64 MiB 的上传体。
        if let Some((_, mut data)) = payload {
            transfer.read_function(move |buf| data.read(buf).map_err(|_| ReadError::Abort))?;
        }
        transfer.header_function(|line| {
            // 只有完整的最终响应头能确认发布结果，不能只凭状态行忽略连接中断。
            if line.starts_with(b"HTTP/") {
                headers_complete = false;
            } else if line.trim_ascii().is_empty() {
                headers_complete = true;
            }
            true
        })?;
        transfer.write_function(|chunk| response.write(chunk))?;
        transfer.perform()
    };
    response.status = easy.response_code()?;
    // 发布和下架以状态码为准。错误正文只作辅助诊断，不能用被截断的内容判定冲突可重试。
    if headers_complete
        && (matches!(method, "PUT" | "DELETE") || response.status >= 400)
        && result.is_err()
    {
        response.body.clear();
    } else {
        result?;
        ensure!(headers_complete, "响应头不完整");
    }
    Ok(response)
}

pub fn public_file(url: &str, limit: u64) -> Result<Vec<u8>> {
    let url = package::public_https_url(url)?;
    Ok(Network::System.bytes(url.as_str(), limit)?)
}

pub fn public_download(
    url: &str,
    limit: u64,
    progress: impl FnMut(u64) -> Result<()>,
) -> Result<Vec<u8>> {
    let url = package::public_https_url(url)?;
    Network::System
        .prepare(url.as_str(), limit)?
        .download(progress)
}

pub fn screenshot(url: &str) -> Result<Vec<u8>> {
    public_file(url, island_core::prefs::store::StoreImage::MAX_SCREENSHOT)
}
