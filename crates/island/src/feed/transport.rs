use super::MIB;
use anyhow::{Result, ensure};
use island_http::{
    Error, Response, Transfer,
    curl::{
        easy::{Easy, Easy2, Handler, List, ReadError},
        multi::Multi,
    },
};
use island_script::package;
use std::{
    collections::{BTreeMap, VecDeque},
    io::Read,
    ops::ControlFlow,
    sync::mpsc,
    time::{Duration, Instant},
};
use url::{Host, Url};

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

#[derive(Clone, Copy)]
pub(super) enum Network {
    System,
    Direct,
}

impl Network {
    pub fn feed(url: &Url) -> Self {
        // 与 libcurl 内置回环解析一致。明文开发源的准入范围仍由 address 限定。
        let local = match url.host() {
            Some(Host::Domain("localhost")) => true,
            Some(Host::Domain(name)) if url.scheme() == "https" => {
                let name = name.trim_end_matches('.');
                name == "localhost" || name.ends_with(".localhost")
            }
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.to_canonical().is_loopback(),
            _ => false,
        };
        if local { Self::Direct } else { Self::System }
    }

    pub fn bytes(self, url: &str, limit: u64) -> Result<Vec<u8>> {
        Ok(self.get(url, limit)?.bytes()?)
    }

    pub fn get(self, url: &str, limit: u64) -> Result<Response> {
        self.prepare(url, limit)?.send(None)
    }

    pub fn prepare(self, url: &str, limit: u64) -> Result<Request> {
        let mut easy = island_http::request(url, "")?;
        easy.connect_timeout(Duration::from_secs(10))?;
        // 锁定版 libcurl 对 Content-Length 和分块传输均按实际接收上限中止。
        easy.max_filesize(limit)?;
        Ok(Request {
            easy,
            network: self,
        })
    }
}

pub(super) struct Request {
    easy: Easy2<Response>,
    network: Network,
}

impl Request {
    pub fn if_none_match(mut self, etag: &str) -> Result<Self> {
        let mut headers = List::new();
        headers.append(&format!("If-None-Match: {etag}"))?;
        self.easy.http_headers(headers)?;
        Ok(self)
    }

    pub fn send(self, progress: Option<&mut dyn FnMut(u64) -> Result<()>>) -> Result<Response> {
        batch([Ok(self)], progress)?.pop().expect("单次请求")
    }
}

// 每个后台线程复用 Multi 的 DNS、连接和 TLS 会话缓存；Easy 只持有单次请求的选项。
thread_local! { static POOL: Multi = Multi::new(); }

pub(super) fn batch(
    requests: impl IntoIterator<Item = Result<Request>>,
    mut progress: Option<&mut dyn FnMut(u64) -> Result<()>>,
) -> Result<Vec<Result<Response>>> {
    // 整批共用截止时间，包含并行的 PAC 查询和备用代理切换。
    let start = Instant::now();
    let deadline = start + Duration::from_secs(if progress.is_some() { 600 } else { 60 });
    POOL.with(|multi| {
        let (tx, routes) = mpsc::channel();
        let mut pending = BTreeMap::new();
        let mut active = BTreeMap::new();
        let mut results = Vec::new();
        for (id, request) in requests.into_iter().enumerate() {
            let result = request.and_then(|r| {
                match r.network {
                    Network::Direct => {
                        active.insert(
                            id,
                            Transfer::start(multi, id, r.easy, VecDeque::from([String::new()]))?,
                        );
                    }
                    Network::System => {
                        // PAC 返回即唤醒 Multi，单个慢查询不阻塞同页其他请求。
                        let tx = tx.clone();
                        let wake = multi.waker();
                        let url = r.easy.effective_url()?.expect("请求已设置 URL");
                        let cancel = island_http::resolve_proxy(url, move |addresses| {
                            let _ = tx.send((id, addresses));
                            let _ = wake.wakeup();
                        })?;
                        pending.insert(id, (r.easy, cancel));
                    }
                }
                Ok(())
            });
            results.push(result.err().map(Err));
        }
        let mut last = 0;
        let mut status = Ok(());
        let mut wake = if progress.is_some() {
            start + Duration::from_secs(15)
        } else {
            deadline
        };
        while (!pending.is_empty() || !active.is_empty()) && Instant::now() < wake {
            for (id, addresses) in routes.try_iter() {
                let (easy, _) = pending.remove(&id).expect("代理查询在途");
                match Transfer::start(multi, id, easy, addresses) {
                    Ok(transfer) => {
                        active.insert(id, transfer);
                    }
                    Err(e) => results[id] = Some(Err(e.into())),
                }
            }
            multi.perform()?;
            if let Some(callback) = &mut progress {
                // 仅单个宿主安装包报告进度；无数据时最多等待原有的 15 秒读取时限。
                let received = active.get(&0).map_or(0, Transfer::received);
                status = callback(received);
                if status.is_err() {
                    break;
                }
                if received != last {
                    last = received;
                    wake = deadline.min(Instant::now() + Duration::from_secs(15));
                }
            }
            multi.messages(|msg| {
                let Some(result) = msg.result() else { return };
                let id = msg.token().expect("已设置请求号");
                let transfer = active.remove(&id).expect("请求在途");
                results[id] = match transfer.finish(multi, id, result) {
                    Ok(ControlFlow::Continue(next)) => {
                        active.insert(id, next);
                        None
                    }
                    Ok(ControlFlow::Break(response)) => Some(Ok(response)),
                    Err(e) => Some(Err(e.into())),
                };
            });
            if !pending.is_empty() || !active.is_empty() {
                multi.poll(&mut [], wake.saturating_duration_since(Instant::now()))?;
            }
        }
        for (_, cancel) in pending.into_values() {
            cancel();
        }
        status?;
        Ok(results
            .into_iter()
            .map(|r| r.unwrap_or_else(|| Err(Error::Timeout.into())))
            .collect())
    })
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
    Network::System.bytes(url.as_str(), limit)
}

pub fn public_download(
    url: &str,
    limit: u64,
    mut progress: impl FnMut(u64) -> Result<()>,
) -> Result<Vec<u8>> {
    let url = package::public_https_url(url)?;
    let request = Network::System.prepare(url.as_str(), limit)?;
    Ok(request.send(Some(&mut progress))?.bytes()?)
}

pub fn screenshot(url: &str) -> Result<Vec<u8>> {
    public_file(url, 8 * MIB)
}
