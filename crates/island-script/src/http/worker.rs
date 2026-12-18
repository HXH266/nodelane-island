//! 所有代次共用一个按需启动的线程。只有它持有 curl 句柄；撤销方只删任务并唤醒。
use super::{Outcome, Request, Response};
use crate::{GenerationState, PluginEvent, mailbox::wait_ms, pump::Apartment};
use curl::{
    easy::{Easy2, Handler, List, WriteError},
    multi::{Easy2Handle, Multi, MultiWaker},
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, Weak},
    thread,
    time::{Duration, Instant},
};
use windows::{Foundation::Uri, Networking::Connectivity::NetworkInformation, core::HSTRING};

const FAILED: &str = "HTTP request failed";
const STOPPED: &str = "plugin stopped";
const TIMEOUT: &str = "timeout";
static QUEUE: LazyLock<Mutex<Queue>> = LazyLock::new(Mutex::default);
static WORK: Condvar = Condvar::new();
static REPLIES: Condvar = Condvar::new();

#[derive(Default)]
struct Queue {
    started: bool,
    wake: Option<MultiWaker>,
    cancelled: bool,
    next: usize,
    jobs: BTreeMap<usize, Job>,
    resolved: Vec<(usize, VecDeque<String>)>,
}

enum Transfer {
    Resolving(Box<Request>, Box<dyn Fn()>),
    Sending(Easy2Handle<Response>, VecDeque<String>),
}

impl Transfer {
    fn cancel_lookup(&self) {
        if let Self::Resolving(_, cancel) = self {
            cancel();
        }
    }
}

struct Job {
    generation: u64,
    notify: Option<Weak<GenerationState>>,
    pending: Option<Request>,
    result: Option<Outcome>,
}

fn queue() -> MutexGuard<'static, Queue> {
    QUEUE.lock().expect("HTTP queue")
}

impl Queue {
    fn wake(&self) {
        if let Some(wake) = &self.wake {
            let _ = wake.wakeup();
        } else {
            WORK.notify_one();
        }
    }
}

pub(super) fn submit(
    state: &Arc<GenerationState>,
    request: Request,
    asynchronous: bool,
) -> Result<usize, &'static str> {
    let mut q = queue();
    // 与退役共用锁，防止 stop 清空任务后，卸载回调或迟到的提交再次入队。
    if !state.is_active() {
        return Err(STOPPED);
    }
    if !q.started {
        thread::Builder::new()
            .name("island-http".into())
            .spawn(worker)
            .map_err(|_| FAILED)?;
        q.started = true;
    }
    // 请求号终身不复用，旧取消函数不能命中后来的请求。
    let id = q.next;
    q.next = id.checked_add(1).ok_or(FAILED)?;
    q.jobs.insert(
        id,
        Job {
            generation: state.handle,
            notify: asynchronous.then(|| Arc::downgrade(state)),
            pending: Some(request),
            result: None,
        },
    );
    q.wake();
    Ok(id)
}

pub(super) fn request(state: &Arc<GenerationState>, request: Request) -> Outcome {
    state.waiting_for_space(|| {
        let deadline = request.deadline;
        let id = submit(state, request, false)?;
        let waiting = |q: &mut Queue| q.jobs.get(&id).is_some_and(|j| j.result.is_none());
        let mut q = match deadline {
            Some(at) => {
                REPLIES
                    .wait_timeout_while(
                        queue(),
                        at.saturating_duration_since(Instant::now()),
                        waiting,
                    )
                    .expect("HTTP queue")
                    .0
            }
            None => REPLIES.wait_while(queue(), waiting).expect("HTTP queue"),
        };
        let job = q.jobs.remove(&id).ok_or(STOPPED)?;
        job.result.unwrap_or_else(|| {
            q.cancelled = true;
            q.wake();
            Err(TIMEOUT)
        })
    })
}

pub(super) fn ready(generation: u64) -> Vec<usize> {
    queue()
        .jobs
        .iter()
        .filter_map(|(&id, job)| {
            (job.generation == generation && job.result.is_some()).then_some(id)
        })
        .collect()
}

pub(super) fn take(id: usize) -> Option<Outcome> {
    queue().jobs.remove(&id)?.result
}

pub(super) fn cancel(id: usize) {
    let mut q = queue();
    if let Some(job) = q.jobs.remove(&id)
        && job.result.is_none()
    {
        q.cancelled = true;
        q.wake();
    }
}

pub(crate) fn retire(generation: u64) {
    let mut q = queue();
    let count = q.jobs.len();
    q.jobs.retain(|_, job| job.generation != generation);
    if q.jobs.len() != count {
        REPLIES.notify_all();
        q.cancelled = true;
        q.wake();
    }
}

fn complete(id: usize, outcome: Outcome) {
    let mut q = queue();
    let Some(job) = q.jobs.get_mut(&id) else {
        return;
    };
    job.result = Some(outcome);
    let notify = job.notify.clone();
    drop(q);
    match notify {
        Some(state) => {
            if let Some(state) = state.upgrade() {
                state.inbox.push(PluginEvent::HttpReady);
            }
        }
        None => REPLIES.notify_all(),
    }
}

fn worker() {
    // Multi 析构可能等待系统 DNS。即使初始化或传输异常，也先在锁内撤下唤醒器，
    // 使最后一个句柄引用只能在本线程释放，插件退役与进程退出均不等待它。
    let mut multi = None;
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run(multi.insert(Multi::new()))
    }));
    let mut q = queue();
    q.wake = None;
    q.started = false;
    let failed: Vec<_> = q
        .jobs
        .iter_mut()
        .filter_map(|(&id, job)| {
            // 先撤下待发请求，后续线程不能重发尚未报告失败的请求。
            job.pending = None;
            job.result.is_none().then_some(id)
        })
        .collect();
    drop(q);
    for id in failed {
        complete(id, Err(FAILED));
    }
}

fn run(multi: &Multi) -> Result<(), curl::MultiError> {
    let _com = Apartment::new();
    let mut active = BTreeMap::new();
    let mut next = 0;
    loop {
        let mut q = queue();
        // 空闲时无限等新任务；在途时由代理查询、socket、截止时间或显式撤销唤醒。
        if active.is_empty() {
            q.wake = None;
            q = WORK
                .wait_while(q, |q| q.next == next && q.resolved.is_empty())
                .expect("HTTP queue");
            q.wake = Some(multi.waker());
        }
        // 只取上次唤醒以后提交的任务，网络活动不反复扫描积压的回执。
        let mut new: Vec<_> = q
            .jobs
            .range_mut(next..)
            .filter_map(|(&id, j)| Some((id, j.pending.take()?, None)))
            .collect();
        let resolved = std::mem::take(&mut q.resolved);
        next = q.next;
        drop(q);
        for (id, routes) in resolved {
            // 取消、超时或卸载已移除原请求，迟到的系统代理结果不能重新发起传输。
            if let Some((_, Transfer::Resolving(request, _))) = active.remove(&id) {
                new.push((id, *request, Some(routes)));
            }
        }
        for (id, request, routes) in new {
            let deadline = request.deadline;
            match start(multi, id, request, routes) {
                Ok(transfer) => {
                    active.insert(id, (deadline, transfer));
                }
                Err(reason) => complete(id, Err(reason)),
            }
        }
        let mut q = queue();
        // 在首次 perform 前也检查取消；取消查询可能同步触发回调，和关闭连接一样必须放到锁外。
        let removed: Vec<_> = if std::mem::take(&mut q.cancelled) {
            active
                .extract_if(.., |id, _| !q.jobs.contains_key(id))
                .collect()
        } else {
            Vec::new()
        };
        drop(q);
        for (_, (_, transfer)) in removed {
            transfer.cancel_lookup();
        }
        // curl 从首次 perform 才开始计时。用提交时的截止时间，连同批其他请求的准备也计入。
        let now = Instant::now();
        active.retain(|&id, (deadline, transfer)| {
            if deadline.is_some_and(|at| at <= now) {
                complete(id, Err(TIMEOUT));
                transfer.cancel_lookup();
                return false;
            }
            true
        });
        if active.is_empty() {
            continue;
        }
        multi.perform()?;
        multi.messages(|msg| {
            let Some(result) = msg.result() else { return };
            let id = msg.token().expect("每个在途句柄都设置了请求号");
            let Some((deadline, Transfer::Sending(handle, routes))) = active.remove(&id) else {
                return;
            };
            // 仅代理解析或建连失败且未发出请求时尝试下一项，避免重发 POST 或重放跳转。
            if !routes.is_empty()
                && result
                    .as_ref()
                    .is_err_and(|e| e.is_couldnt_resolve_proxy() || e.is_couldnt_connect())
                && handle.request_size().ok() == Some(0)
                && handle.redirect_count().ok() == Some(0)
            {
                let retry = multi
                    .remove2(handle)
                    .map_err(|_| FAILED)
                    .and_then(|easy| send(multi, id, easy, routes));
                match retry {
                    Ok(transfer) => {
                        active.insert(id, (deadline, transfer));
                    }
                    Err(reason) => complete(id, Err(reason)),
                }
            } else {
                complete(id, finish(handle, deadline, result));
            }
        });
        if !active.is_empty() {
            // curl_multi_poll 的单次等待参数是有符号毫秒数，唤醒后仍按原截止时间判断。
            let next = active.values().filter_map(|(at, _)| *at).min();
            let wait = next.map_or(Duration::MAX, |at| {
                at.saturating_duration_since(Instant::now())
            });
            let ms = wait_ms(wait).min(i32::MAX as u32);
            multi.poll(&mut [], Duration::from_millis(ms.into()))?;
        }
    }
}

fn start(
    multi: &Multi,
    id: usize,
    mut request: Request,
    resolved: Option<VecDeque<String>>,
) -> Result<Transfer, &'static str> {
    if request.deadline.is_some_and(|at| at <= Instant::now()) {
        return Err(TIMEOUT);
    }
    let routes = match resolved {
        Some(routes) => routes,
        None if request.proxy.is_none() && request.no_proxy.as_deref() != Some("*") => {
            let cancel = resolve_proxy(id, request.url.as_str()).map_err(|_| FAILED)?;
            return Ok(Transfer::Resolving(Box::new(request), cancel));
        }
        None => VecDeque::from([request.proxy.take().unwrap_or_default()]),
    };
    send(multi, id, easy(request).map_err(|_| FAILED)?, routes)
}

fn send(
    multi: &Multi,
    id: usize,
    mut easy: Easy2<Response>,
    mut routes: VecDeque<String>,
) -> Result<Transfer, &'static str> {
    // 空列表表示查询失败或系统禁止连接；只有明确的空字符串才允许直连。
    easy.proxy(&routes.pop_front().ok_or(FAILED)?)
        .map_err(|_| FAILED)?;
    let mut handle = multi.add2(easy).map_err(|_| FAILED)?;
    handle.set_token(id).map_err(|_| FAILED)?;
    Ok(Transfer::Sending(handle, routes))
}

fn resolve_proxy(id: usize, url: &str) -> windows::core::Result<Box<dyn Fn()>> {
    // Windows 按目标地址处理系统例外和自动配置脚本。异步查询，避免阻塞其他插件的传输。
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
        let mut q = queue();
        if q.jobs.get(&id).is_some_and(|job| job.result.is_none()) {
            q.resolved.push((id, routes.unwrap_or_default()));
            q.wake();
        }
    })?;
    Ok(Box::new(move || {
        let _ = query.Cancel();
    }))
}

fn easy(mut request: Request) -> Result<Easy2<Response>, curl::Error> {
    let mut easy = Easy2::new(Response::default());
    easy.url(request.url.as_str())?;
    // 即使指定了代理，libcurl 仍会读取 NO_PROXY，必须显式覆盖。
    easy.noproxy(request.no_proxy.as_deref().unwrap_or_default())?;
    if let Some(user) = request.proxy_username {
        easy.proxy_username(&user)?;
    }
    if let Some(password) = request.proxy_password {
        easy.proxy_password(&password)?;
    }
    if let Some(tunnel) = request.proxy_tunnel {
        easy.http_proxy_tunnel(tunnel)?;
    }
    if let Some(timeout) = request.connect_timeout {
        easy.connect_timeout(timeout)?;
    }
    if let Some(encoding) = request.accept_encoding {
        easy.accept_encoding(&encoding)?;
    }
    if let Some(follow) = request.follow_redirects {
        // 当前构建未启用 FTP，curl 的默认跳转协议中只有 HTTP(S) 可用。
        easy.follow_location(follow)?;
    }
    if let Some(max) = request.max_redirects {
        easy.max_redirections(max)?;
    }
    // 每次独立握手，授权头、Cookie 和 TLS 会话不跨请求。
    easy.forbid_reuse(true)?;
    easy.ssl_sessionid_cache(false)?;
    easy.useragent(
        request
            .headers
            .remove("user-agent")
            .as_deref()
            .unwrap_or("NodeLane Island"),
    )?;
    let mut fields = List::new();
    for (key, value) in request.headers {
        // libcurl 将 "Name:" 解释为移除字段，"Name;" 才会发送空值。
        if value.trim_ascii().is_empty() {
            fields.append(&format!("{key};"))?;
        } else {
            fields.append(&format!("{key}: {value}"))?;
        }
    }
    easy.http_headers(fields)?;
    if request.method.eq_ignore_ascii_case("HEAD") {
        easy.nobody(true)?;
    } else {
        // post_fields_copy 已选择 POST；再指定自定义方法会阻止 301/302/303 改用 GET。
        let post = request.method.eq_ignore_ascii_case("POST");
        let get = request.method.eq_ignore_ascii_case("GET") && request.body.is_empty();
        if post || !request.body.is_empty() {
            easy.post_fields_copy(&request.body)?;
        }
        if !post && !get {
            easy.custom_request(&request.method)?;
        }
    }
    Ok(easy)
}

fn finish(
    mut handle: Easy2Handle<Response>,
    deadline: Option<Instant>,
    result: Result<(), curl::Error>,
) -> Outcome {
    // curl 的详细错误可能含地址和凭据，Lua 只接收固定摘要。
    if deadline.is_some_and(|at| at <= Instant::now())
        || result
            .as_ref()
            .is_err_and(curl::Error::is_operation_timedout)
    {
        return Err(TIMEOUT);
    }
    result.map_err(|_| FAILED)?;
    let status = handle.response_code().map_err(|_| FAILED)?;
    let mut response = std::mem::take(handle.get_mut());
    response.status = status;
    Ok(response)
}

impl Handler for Response {
    fn header(&mut self, data: &[u8]) -> bool {
        if data.starts_with(b"HTTP/") {
            // CONNECT、1xx 和重定向都可能带来多段响应，只交付最后一段。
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
