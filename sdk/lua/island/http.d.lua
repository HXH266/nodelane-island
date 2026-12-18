---@meta island.http

---@class IslandHttpOptions
---@field headers? table<string, string> # 可设置 User-Agent（默认 NodeLane Island）、Cookie、Referer 等。
---@field accept_encoding? string # 指定接受的内容编码并由 libcurl 自动解码。"" 表示所有支持的编码。
---@field timeout_ms? integer # 总超时（含排队和读取正文），默认 10000 毫秒。0 不设总超时，取消和卸载仍生效。
---@field connect_timeout_ms? integer # 连接阶段超时（毫秒），0 使用 libcurl 内建连接时限。
---@field follow_redirects? boolean # 只接受布尔值，默认 false。自动跳转可能把自定义头中的密钥发给其他站点。
---@field max_redirects? integer # 跟随重定向时的最大跳转次数，非负整数。
---@field proxy? string # 省略时跟随 Windows 系统代理。"" 强制直连，或指定 HTTP(S)、SOCKS5、SOCKS5H 代理地址。忽略代理环境变量。
---@field no_proxy? string # 本次请求额外绕过代理的目标，逗号分隔。"*" 全部绕过，"" 或省略表示不额外绕过。
---@field proxy_username? string # 本次请求的代理用户名。
---@field proxy_password? string # 本次请求的代理密码。
---@field proxy_tunnel? boolean # true 要求通过 HTTP(S) 代理建立 CONNECT 隧道。

---@class IslandHttpRequest: IslandHttpOptions
---@field url string # 不含用户信息的 HTTP(S) 绝对地址。
---@field method? string # 默认 GET。
---@field body? string # 二进制字节串。

---@class IslandHttpResponse
---@field status integer # 最终响应的 HTTP 状态码。
---@field body string # 二进制字节串。
---@field headers table<string, string> # 名称小写，同名取最后一个值。
---@field set_cookies string[] # 按顺序保留最终响应的各条 Set-Cookie 值，含属性。可能含凭据，不得记录。

---宿主 0.4.2 起内置。同步请求阻塞当前插件线程；4xx、5xx 也返回响应。
---宿主对同步和异步请求均不另设并发数、请求头、请求体大小或响应体大小配额。插件自行管理会话和授权。
---@class IslandHttp
---@field request fun(opts: IslandHttpRequest): IslandHttpResponse?, string?
---@field get fun(url: string, opts?: IslandHttpOptions): IslandHttpResponse?, string?
---@field post fun(url: string, body?: string, opts?: IslandHttpOptions): IslandHttpResponse?, string?
local http = {}

---异步请求，参数与 request 相同。原插件线程回调一次；取消或卸载后不再回调。
---启动失败时不回调。
---@param opts IslandHttpRequest
---@param callback fun(reply: IslandHttpResponse?, err: string?)
---@return (fun())? cancel # 可重复调用；取消后丢弃尚未分发的结果。
---@return string? err # 仅启动失败时返回。
function http.request_async(opts, callback) end

return http
