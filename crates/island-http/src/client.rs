//! 匿名 GET 的共用请求和连接池。调用方在自己的后台执行器中运行。
use crate::{Error, Response, Transfer};
use curl::{
    easy::{Easy2, List},
    multi::{Multi, MultiWaker},
};
use std::{
    collections::{BTreeMap, VecDeque},
    ops::ControlFlow,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use url::{Host, Url};

pub const MAX_CONNECTIONS: usize = 8;

/// 同一连接池内请求的取消信号。只唤醒连接池，句柄仍由发起请求的线程回收。
#[derive(Default)]
pub struct Cancellation {
    stopped: AtomicBool,
    wake: OnceLock<MultiWaker>,
}

impl Cancellation {
    pub fn is_cancelled(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    pub fn cancel(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        if let Some(wake) = self.wake.get() {
            let _ = wake.wakeup();
        }
    }
}

#[derive(Clone, Copy)]
pub enum Network {
    System,
    Direct,
}

impl Network {
    pub fn feed(url: &Url) -> Self {
        // 与 libcurl 内置回环解析一致；源地址的准入仍由宿主校验。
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

    pub fn bytes(self, url: &str, limit: u64) -> Result<Vec<u8>, Error> {
        self.get(url, limit)?.bytes()
    }

    pub fn get(self, url: &str, limit: u64) -> Result<Response, Error> {
        self.prepare(url, limit)?.send(None)
    }

    pub fn prepare(self, url: &str, limit: u64) -> Result<Request, Error> {
        let mut easy = crate::request(url, "")?;
        easy.connect_timeout(Duration::from_secs(10))?;
        // 锁定版 libcurl 对 Content-Length 和分块传输均按实际接收上限中止。
        easy.max_filesize(limit)?;
        Ok(Request {
            easy,
            network: self,
        })
    }
}

pub struct Request {
    easy: Easy2<Response>,
    network: Network,
}

impl Request {
    pub fn user_agent(mut self, name: &str) -> Result<Self, Error> {
        self.easy.useragent(name)?;
        Ok(self)
    }

    pub fn if_none_match(mut self, etag: &str) -> Result<Self, Error> {
        let mut headers = List::new();
        headers.append(&format!("If-None-Match: {etag}"))?;
        self.easy.http_headers(headers)?;
        Ok(self)
    }

    pub fn send(self, cancel: Option<&Cancellation>) -> Result<Response, Error> {
        run([Ok(self)], None, cancel)?.pop().expect("单次请求")
    }

    pub fn download<E: From<Error>>(
        self,
        mut progress: impl FnMut(u64) -> Result<(), E>,
    ) -> Result<Vec<u8>, E> {
        Ok(run([Ok(self)], Some(&mut progress), None)?
            .pop()
            .expect("单次下载")?
            .bytes()?)
    }
}

// 后台线程复用 DNS、连接和 TLS 会话；同页请求限制同站握手数。
thread_local! {
    static POOL: Multi = {
        let mut pool = Multi::new();
        pool.set_max_host_connections(MAX_CONNECTIONS).expect("静态 libcurl 支持单站连接上限");
        pool
    };
}

// 保留调用方在生成请求和报告下载进度时的原始错误。
pub fn batch<E: From<Error>>(
    requests: impl IntoIterator<Item = Result<Request, E>>,
    cancel: Option<&Cancellation>,
) -> Result<Vec<Result<Response, E>>, E> {
    run(requests, None, cancel)
}

fn run<E: From<Error>>(
    requests: impl IntoIterator<Item = Result<Request, E>>,
    mut progress: Option<&mut dyn FnMut(u64) -> Result<(), E>>,
    stop: Option<&Cancellation>,
) -> Result<Vec<Result<Response, E>>, E> {
    // 整批共用截止时间，包含并行的 PAC 查询和备用代理切换。
    let start = Instant::now();
    let deadline = start + Duration::from_secs(if progress.is_some() { 600 } else { 60 });
    POOL.with(|multi| {
        if let Some(stop) = stop {
            let _ = stop.wake.set(multi.waker());
        }
        let (tx, routes) = mpsc::channel();
        let mut pending = BTreeMap::new();
        let mut active = BTreeMap::new();
        let mut results = Vec::new();
        let mut enqueue = |id, r: Request| -> Result<(), Error> {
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
                    let cancel = crate::resolve_proxy(url, move |addresses| {
                        let _ = tx.send((id, addresses));
                        let _ = wake.wakeup();
                    })?;
                    pending.insert(id, (r.easy, cancel));
                }
            }
            Ok(())
        };
        for (id, request) in requests.into_iter().enumerate() {
            let result = request.and_then(|r| enqueue(id, r).map_err(E::from));
            results.push(result.err().map(Err));
        }
        let mut last = 0;
        let mut wake = if progress.is_some() {
            start + Duration::from_secs(15)
        } else {
            deadline
        };
        let mut status = Ok(());
        while (!pending.is_empty() || !active.is_empty()) && Instant::now() < wake {
            if stop.is_some_and(Cancellation::is_cancelled) {
                status = Err(Error::Cancelled.into());
                break;
            }
            for (id, addresses) in routes.try_iter() {
                let (easy, _) = pending.remove(&id).expect("代理查询在途");
                match Transfer::start(multi, id, easy, addresses) {
                    Ok(transfer) => {
                        active.insert(id, transfer);
                    }
                    Err(e) => results[id] = Some(Err(e.into())),
                }
            }
            multi.perform().map_err(Error::from)?;
            if let Some(callback) = &mut progress {
                // 仅单个宿主安装包报告进度，连续 15 秒无数据时中止。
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
                multi
                    .poll(&mut [], wake.saturating_duration_since(Instant::now()))
                    .map_err(Error::from)?;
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
