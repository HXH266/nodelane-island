//! 宿主、偏好进程和插件共用静态 libcurl 与 Windows 代理路由。
#![forbid(unsafe_code)]

mod client;
pub use client::{Cancellation, MAX_CONNECTIONS, Network, Request, batch};
pub use curl;
use curl::{
    easy::{Easy2, Handler, WriteError},
    multi::{Easy2Handle, Multi},
};
use std::{collections::VecDeque, ops::ControlFlow};
use windows::{Foundation::Uri, Networking::Connectivity::NetworkInformation, core::HSTRING};

/// 发行包与偏好进程按相同的摘要校验缓存和下载内容。
pub fn sha256(bytes: &[u8]) -> String {
    use ring::digest::{SHA256, digest};
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for byte in digest(&SHA256, bytes).as_ref() {
        write!(hex, "{byte:02x}").expect("writing to a String cannot fail");
    }
    hex
}

/// Windows 按目标地址处理系统例外和自动配置脚本。返回取消函数，调用时不能持有回调所需的锁。
pub fn resolve_proxy(
    url: &str,
    ready: impl FnOnce(VecDeque<String>) + Send + 'static,
) -> windows::core::Result<Box<dyn Fn()>> {
    let uri = Uri::CreateUri(&HSTRING::from(url))?;
    let query = NetworkInformation::GetProxyConfigurationAsync(&uri)?;
    query.when(move |config| {
        let routes = config.and_then(|config| {
            let proxies = config.ProxyUris()?;
            let mut routes = VecDeque::new();
            for index in 0..proxies.Size()? {
                routes.push_back(proxies.GetAt(index)?.RawUri()?.to_string_lossy());
            }
            if config.CanConnectDirectly()? {
                routes.push_back(String::new());
            }
            Ok(routes)
        });
        // 空列表表示查询失败或系统禁止连接；只有明确的空字符串才允许直连。
        ready(routes.unwrap_or_default());
    })?;
    Ok(Box::new(move || {
        let _ = query.Cancel();
    }))
}

#[derive(Default)]
pub struct Response {
    pub status: u32,
    headers: Vec<u8>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn headers(&self) -> impl Iterator<Item = (&[u8], &[u8])> {
        self.headers.split(|&b| b == b'\n').filter_map(|line| {
            let colon = line.iter().position(|&b| b == b':')?;
            Some((&line[..colon], line[colon + 1..].trim_ascii()))
        })
    }

    pub fn bytes(self) -> Result<Vec<u8>, Error> {
        match self.status {
            200 => Ok(self.body),
            code => Err(Error::Status(code)),
        }
    }
}

impl Handler for Response {
    fn header(&mut self, data: &[u8]) -> bool {
        // CONNECT、1xx 和重定向都可能带来多段响应，只交付最后一段。
        if data.starts_with(b"HTTP/") {
            self.headers.clear();
            self.body.clear();
        } else {
            self.headers.extend_from_slice(data);
        }
        true
    }

    fn write(&mut self, data: &[u8]) -> Result<usize, WriteError> {
        self.body.extend_from_slice(data);
        Ok(data.len())
    }
}

pub fn request(url: &str, no_proxy: &str) -> Result<Easy2<Response>, curl::Error> {
    let mut easy = Easy2::new(Response::default());
    easy.url(url)?;
    // 即使指定了代理，libcurl 仍会读取 NO_PROXY，必须显式覆盖。
    easy.noproxy(no_proxy)?;
    Ok(easy)
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("请求失败：HTTP {0}")]
    Status(u32),
    #[error("系统代理没有可用连接")]
    NoRoute,
    #[error("请求超时")]
    Timeout,
    #[error("请求已取消")]
    Cancelled,
    #[error(transparent)]
    Proxy(#[from] windows::core::Error),
    #[error(transparent)]
    Curl(#[from] curl::Error),
    #[error(transparent)]
    Multi(#[from] curl::MultiError),
}

pub struct Transfer {
    handle: Easy2Handle<Response>,
    routes: VecDeque<String>,
}

impl Transfer {
    pub fn start(
        multi: &Multi,
        id: usize,
        mut easy: Easy2<Response>,
        mut routes: VecDeque<String>,
    ) -> Result<Self, Error> {
        easy.proxy(&routes.pop_front().ok_or(Error::NoRoute)?)?;
        let mut handle = multi.add2(easy)?;
        handle.set_token(id)?;
        Ok(Self { handle, routes })
    }

    pub fn received(&self) -> u64 {
        self.handle.get_ref().body.len() as u64
    }

    pub fn finish(
        self,
        multi: &Multi,
        id: usize,
        result: Result<(), curl::Error>,
    ) -> Result<ControlFlow<Response, Self>, Error> {
        let Self { mut handle, routes } = self;
        // 仅在代理解析或建连失败且尚未发出请求时换路，避免重发 POST 或重放跳转。
        if !routes.is_empty()
            && result
                .as_ref()
                .is_err_and(|e| e.is_couldnt_resolve_proxy() || e.is_couldnt_connect())
            && handle.request_size()? == 0
            && handle.redirect_count()? == 0
        {
            return Self::start(multi, id, multi.remove2(handle)?, routes)
                .map(ControlFlow::Continue);
        }
        result?;
        let mut response = std::mem::take(handle.get_mut());
        response.status = handle.response_code()?;
        Ok(ControlFlow::Break(response))
    }
}
