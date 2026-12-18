# HTTP 请求

在插件 [Header](header.md) 中声明 `@api 1` 和 `@min_host 0.4.2`。单文件和目录插件都可直接 `require "island.http"`。宿主在进程内调用 libcurl，无需额外网络 DLL 或子进程。

## 异步 GET

在插件入口中请求示例页，只记录状态码和正文长度：

```lua
local http = require "island.http"
local cancel = http.request_async({
  url = "https://example.org/", accept_encoding = "",
  follow_redirects = true, max_redirects = 3, connect_timeout_ms = 3000,
}, function(reply)
  if not reply then return island.log.warn("HTTP 请求失败") end
  island.log.info("HTTP", reply.status, "字节数", #reply.body)
end)
if not cancel then island.log.warn("HTTP 请求未启动") end
```

## 请求与响应

- `http.request(opts)` 要求 `url` 为不含用户信息（`userinfo`）的 HTTP(S) 绝对地址。可选 `method`（默认 `GET`）和 `body`。
- `http.get(url, opts?)`、`http.post(url, body?, opts?)` 是同步快捷调用。省略正文但传选项时用 `http.post(url, nil, opts)`。
- `get`、`post`、`request` 和 `request_async` 都可在每次调用的 `opts` 中设置请求头、编码、超时、重定向和[代理](#代理)。
- `headers` 是字符串键值表，可指定 `User-Agent`（默认 `NodeLane Island`）、`Cookie`、`Referer` 等。用字符串 `accept_encoding` 指定接受的内容编码并让 libcurl 自动解码响应，`""` 表示所有支持的编码。
- 两个超时都用非负整数毫秒。`timeout_ms` 默认 10000，包含排队、系统代理查询、连接、传输和读取正文。`0` 不设总超时，取消和卸载仍生效。`connect_timeout_ms` 只控制连接阶段，`0` 使用 libcurl 内建连接时限。
- `follow_redirects` 只接受布尔值，默认 `false`。设为 `true` 时可用非负整数 `max_redirects` 限制跳转次数。自定义头可能随跳转发往其他站点。若含密钥，保持 `false`，核验 `reply.headers.location` 后只向可信来源另发请求。
- 请求和响应正文都是二进制字节串。无论同步还是异步，宿主都不额外限制并发数和正文大小，也不对请求头另设配额。
- 同步调用阻塞当前插件线程。收到最终响应返回 `reply`（含 `status`、`body`、`headers` 和 `set_cookies`），3xx、4xx、5xx 也一样。传输失败返回 `nil, err`，超时为 `"timeout"`。
- `reply.headers` 按小写名称索引，同名取最后一个值。`reply.set_cookies` 只保留最终响应的各条 `Set-Cookie`，按顺序列出完整值（含属性）。`Expires` 可能含逗号，不能按逗号切分或将整条值作为 `Cookie` 发回。
- 会话和授权由插件管理，插件间不共享 Cookie。不要记录凭据或正文。

## 代理

省略 `proxy`（或传 `nil`）时，宿主按请求的初始 URL 查询当前用户的 Windows 系统代理。未配置代理或命中系统绕过规则时直连。所有模式都忽略 `HTTP_PROXY`、`HTTPS_PROXY`、`ALL_PROXY` 和 `NO_PROXY` 等环境变量。

```lua
local http, url = require "island.http", "https://example.org/"
http.get(url) -- 跟随系统代理
http.get(url, { proxy = "" }) -- 强制直连
http.get(url, { proxy = "http://127.0.0.1:8080" }) -- 指定代理
```

- 系统返回多个候选地址时，只有解析代理地址或建连失败、请求尚未发出时才尝试下一项。系统代理查询失败时返回请求错误。
- 显式指定 `proxy` 时跳过系统代理查询。支持 `http://`、`https://`、`socks5://` 和 `socks5h://` 地址。
- `no_proxy` 是本次请求额外绕过代理的目标列表，按 libcurl 规则用逗号分隔，对系统代理和指定代理都生效。`"*"` 全部绕过，`""` 或省略表示不额外绕过。
- `proxy_username` 和 `proxy_password` 指定本次请求的代理凭据。布尔选项 `proxy_tunnel` 设为 `true` 时通过 HTTP(S) 代理建立 CONNECT 隧道。

## 异步与取消

`http.request_async(opts, callback)` 与 `request` 使用相同选项。启动失败时返回 `nil, err`，不回调。

启动成功返回取消函数 `cancel`。完成后在原插件线程调用一次 `callback(reply, nil)` 或 `callback(nil, err)`。`cancel()` 可重复调用；取消或卸载后不再分发结果，不能撤回服务端已收到的操作。

[API 目录](index.md) · [表单异步操作](preferences/forms.md#异步操作) · [LuaLS 声明](../../sdk/lua/island/http.d.lua)
