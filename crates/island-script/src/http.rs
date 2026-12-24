//! 同一代次的模块实例共用回调表，Lua 对象始终留在插件线程。
mod worker;

use crate::{GenerationState, pump::native_exception};
use island_http::Response;
use mlua::{BorrowedStr, Error, Function, Lua, Table, Value};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use url::Url;
pub(crate) use worker::retire;

struct Request {
    url: Url,
    method: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
    deadline: Option<Instant>,
    proxy: Option<String>,
    no_proxy: Option<String>,
    proxy_username: Option<String>,
    proxy_password: Option<String>,
    proxy_tunnel: Option<bool>,
    connect_timeout: Option<Duration>,
    accept_encoding: Option<String>,
    follow_redirects: Option<bool>,
    max_redirects: Option<u32>,
}

type Outcome = Result<Response, &'static str>;
type Reply = (Option<Table>, Option<&'static str>);

// mlua 的字符串参数默认也接受数字；HTTP 字段只接受真正的字符串。
fn text(value: Value) -> mlua::Result<BorrowedStr> {
    value
        .as_string()
        .ok_or_else(|| Error::runtime("expected HTTP text"))?
        .to_str()
}

fn token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

// accept_encoding 也会直接写入请求头，和 headers 一样禁止注入新行。
fn header_value(value: Value) -> mlua::Result<String> {
    let value = text(value)?;
    if value.bytes().any(|b| b.is_ascii_control() && b != b'\t') {
        return Err(Error::runtime("invalid HTTP header"));
    }
    Ok(value.to_string())
}

fn url(raw: &str) -> mlua::Result<Url> {
    // URL 解析器会修复缺失的斜杠、反斜杠和空白，也会抹掉空的 userinfo。
    if let Some((scheme, rest)) = raw.split_once("://")
        && (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && let Some(authority) = rest.split(['/', '?', '#']).next()
        && !authority.is_empty()
        && !authority.contains('@')
        && !raw.contains('\\')
        && !raw.chars().any(|c| c.is_whitespace() || c.is_control())
        && let Ok(url) = Url::parse(raw)
        && url.has_host()
        && url.port() != Some(0)
    {
        return Ok(url);
    }
    Err(Error::runtime("invalid HTTP URL"))
}

impl Request {
    fn options(opts: Table) -> mlua::Result<Self> {
        let method = opts
            .raw_get::<Option<Value>>("method")?
            .map(text)
            .transpose()?;
        Self::new(
            opts.raw_get("url")?,
            method.as_deref().unwrap_or("GET"),
            opts.raw_get("body")?,
            Some(opts),
        )
    }

    fn new(url_value: Value, method: &str, body: Value, opts: Option<Table>) -> mlua::Result<Self> {
        let url = url(&text(url_value)?)?;
        if !token(method) {
            return Err(Error::runtime("invalid HTTP method"));
        }
        let field = |key| match &opts {
            Some(t) => t.raw_get::<Option<Value>>(key),
            None => Ok(None),
        };
        let string = |key| match field(key)? {
            Some(v) => text(v).map(|s| Some(s.to_string())),
            None => Ok(None),
        };
        let flag = |key| opts.as_ref().map_or(Ok(None), |t| crate::ui::flag(t, key));
        let integer = |key| match field(key)? {
            None => Ok(None),
            Some(v) => v
                .as_u64()
                .map(Some)
                .ok_or_else(|| Error::runtime(format!("{key} must be a nonnegative integer"))),
        };
        // 绑定将 u32 转为 Windows 的有符号 long，防止回绕成 -1（无限跳转）。
        let max_redirects = integer("max_redirects")?;
        if max_redirects.is_some_and(|n| n > i32::MAX as u64) {
            return Err(Error::runtime("max_redirects is out of range"));
        }
        let mut headers = BTreeMap::new();
        if let Some(t) = &opts
            && let Some(fields) = t.raw_get::<Option<Table>>("headers")?
        {
            fields.for_each(|name, value| {
                let name = text(name)?;
                // 同名字段不能借大小写混发。
                if !token(&name)
                    || headers
                        .insert(name.to_ascii_lowercase(), header_value(value)?)
                        .is_some()
                {
                    return Err(Error::runtime("invalid HTTP header"));
                }
                Ok(())
            })?;
        }
        let body = match body {
            Value::Nil => Vec::new(),
            Value::String(s) => s.as_bytes().to_vec(),
            _ => return Err(Error::runtime("expected HTTP body string")),
        };
        let deadline = match integer("timeout_ms")?.unwrap_or(10_000) {
            0 => None,
            ms => Some(
                Instant::now()
                    .checked_add(Duration::from_millis(ms))
                    .ok_or_else(|| Error::runtime("HTTP deadline is out of range"))?,
            ),
        };
        Ok(Self {
            url,
            method: method.to_owned(),
            headers,
            body,
            deadline,
            proxy: string("proxy")?,
            no_proxy: string("no_proxy")?,
            proxy_username: string("proxy_username")?,
            proxy_password: string("proxy_password")?,
            proxy_tunnel: flag("proxy_tunnel")?,
            connect_timeout: integer("connect_timeout_ms")?.map(Duration::from_millis),
            accept_encoding: field("accept_encoding")?.map(header_value).transpose()?,
            follow_redirects: flag("follow_redirects")?,
            max_redirects: max_redirects.map(|n| n as u32),
        })
    }
}

fn reply(lua: &Lua, outcome: Outcome) -> mlua::Result<Reply> {
    let response = match outcome {
        Ok(response) => response,
        Err(message) => return Ok((None, Some(message))),
    };
    let headers = lua.create_table()?;
    let cookies = lua.create_table()?;
    for (name, value) in response.headers() {
        let name = name.to_ascii_lowercase();
        let value = lua.create_string(value)?;
        // 普通头保留末值；Set-Cookie 不能按逗号拆分或折叠。
        if name == b"set-cookie" {
            cookies.raw_push(&value)?;
        }
        headers.raw_set(lua.create_string(name)?, value)?;
    }
    let table = lua.create_table()?;
    table.raw_set("status", response.status)?;
    table.raw_set("body", lua.create_string(response.body)?)?;
    table.raw_set("headers", headers)?;
    table.raw_set("set_cookies", cookies)?;
    Ok((Some(table), None))
}

pub(crate) struct Http {
    state: Arc<GenerationState>,
    callbacks: RefCell<BTreeMap<usize, Function>>,
}

impl Http {
    pub fn install(
        lua: &Lua,
        preload: &Table,
        state: Arc<GenerationState>,
    ) -> mlua::Result<Rc<Self>> {
        let http = Rc::new(Self {
            state,
            callbacks: RefCell::default(),
        });
        let loader = http.clone();
        preload.set(
            "island.http",
            lua.create_function(move |lua, ()| loader.module(lua))?,
        )?;
        Ok(http)
    }

    fn module(self: &Rc<Self>, lua: &Lua) -> mlua::Result<Table> {
        let module = lua.create_table()?;
        let state = self.state.clone();
        module.set(
            "get",
            lua.create_function(move |lua, (url, opts)| {
                let request = Request::new(url, "GET", Value::Nil, opts)?;
                reply(lua, worker::request(&state, request))
            })?,
        )?;
        let state = self.state.clone();
        module.set(
            "post",
            lua.create_function(move |lua, (url, body, opts)| {
                let request = Request::new(url, "POST", body, opts)?;
                reply(lua, worker::request(&state, request))
            })?,
        )?;
        let state = self.state.clone();
        module.set(
            "request",
            lua.create_function(move |lua, opts| {
                reply(lua, worker::request(&state, Request::options(opts)?))
            })?,
        )?;
        let http = self.clone();
        module.set(
            "request_async",
            lua.create_function(move |lua, (opts, callback): (Table, Function)| {
                let id = match worker::submit(&http.state, Request::options(opts)?, true) {
                    Ok(id) => id,
                    Err(error) => return Ok((None, Some(error))),
                };
                let weak = Rc::downgrade(&http);
                let cancel = lua
                    .create_function(move |_, ()| {
                        if let Some(http) = weak.upgrade()
                            && http.callbacks.borrow_mut().remove(&id).is_some()
                        {
                            worker::cancel(id);
                        }
                        Ok(())
                    })
                    .inspect_err(|_| worker::cancel(id))?;
                http.callbacks.borrow_mut().insert(id, callback);
                Ok((Some(cancel), None))
            })?,
        )?;
        Ok(module)
    }

    pub fn ready(&self) -> Vec<usize> {
        worker::ready(self.state.handle)
    }

    pub fn dispatch(&self, lua: &Lua, id: usize) -> mlua::Result<()> {
        // 只快照编号。前一个回调可能取消同批回执，也可能立即发起新请求。
        let callback = self.callbacks.borrow_mut().remove(&id);
        if let Some(callback) = callback
            && let Some(outcome) = worker::take(id)
        {
            let args = reply(lua, outcome)?;
            if self.state.is_active() {
                return match callback.call(args) {
                    Err(e) if !native_exception(&e) => Err(Error::runtime("HTTP 回调失败")),
                    result => result,
                };
            }
        }
        Ok(())
    }
}
