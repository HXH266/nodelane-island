# Windows 系统通知

`@api 1` · `@min_host 0.4.1`。`island.notifications.watch(filter, fn)` 订阅 Windows 通知中心的变化，返回可 `:cancel()` 的句柄。插件自行解析、聚合和发布 [Activity 或 Alert](publication.md)，用户通过 Channel 调整展示方式。

## 选择接收范围

每次 `watch` 只选一种范围。宿主按下表从上到下分配，每个应用的通知只交给一个订阅。插件可以按 `item.source` 分组，自己决定哪些消息值得显示。

| `filter` | 接收范围 |
| --- | --- |
| `{source="Example.Mail"}` | 专属适配。精确匹配一个应用标识（AUMID），区分大小写，不接受通配符。可多次订阅 |
| `{fallback=true}` | 用户为该插件逐项指定、且没有生效专属适配的应用 |
| `{all=true}`（自 `0.4.7` 起） | 所有剩余应用，包括之后第一次发来通知的应用。无需预先列出 AUMID |

同级按配置键字典序，再按插件内注册顺序。多个全应用订阅中只有一个生效。过滤以**生效的订阅**为准，不等待专属插件的回调结果；即使它没有发布 Alert，也不会再转交通用插件。取消、停用、卸载或换代时重新分配，交接的来源只建基线，不重放历史。

### 直接处理所有应用（`@min_host 0.4.7`）

```lua
-- 未保存过选择时默认开启。用户可以在插件设置里关闭。
local live = {}
island.notifications.watch({all=true, default_enabled=true}, function(batch)
  for _, id in ipairs(batch.removed) do live[id] = nil end
  for _, changes in ipairs({batch.added, batch.updated}) do
    for _, item in ipairs(changes) do
      -- 这里可以按来源或内容筛选。替换时覆盖同一条记录。
      live[item.id] = {source=item.source, name=item.app_name or item.source, texts=item.texts}
    end
  end
end)
```

`batch.sources["*"]` 表示全应用订阅本身的状态，即使通知中心为空也能判断是否就绪。其余键只列出当前由本订阅接收、在通知中心发现的应用。`item.source` 始终是实际 AUMID；`item.app_name` 是可选的 Windows 显示名，可能重复或随系统语言变化，不能用作身份键。

## 启用来源

Windows 后端为[实验性实现](../adr/0016-system-notifications.md)，对应应用需要使用 Windows 通知中心。用户可在「插件 → 已安装」的插件设置里切换「接收 … 的系统通知」或「接收所有应用的系统通知」。同一插件单独订阅了某个应用时，以该应用的开关为准，关闭后不会从本插件的全应用订阅收到它。

专属适配（自 `0.4.2` 起）和全应用订阅均可用 `default_enabled=true` 声明默认接收。省略时默认关闭。`default_enabled` 仅接受布尔值，不能用于 `fallback`。首次修改开关时保存该插件所选的全部来源；之后以用户的列表为准，更新插件也不会重新开启已关闭的来源。

也可以在 `%APPDATA%\Island\config.toml` 中配置。`"*"` 只开启 `all`，不会扩大 `source` 或 `fallback` 的范围。`"*-应用ID"` 从 `all` 中排除一个应用，例如 `["*", "*-Example.Calendar"]`。开启全应用时，宿主会把已关闭的单列来源保存为例外。要恢复接收，仍有单列开关时重新打开该开关；插件已取消该订阅时，从列表中删除对应例外。

用插件的 `island.notifications.key` 完整值替换下面的示例键。开发时可临时调用 `island.log.warn(island.notifications.key)`，在插件诊断中复制。可用 PowerShell `Get-StartApps` 查看已注册应用的 `AppID`。

```toml
[notification_sources]
"mail@Island-key-示例摘要" = ["Example.Mail"]
"general@Island-file-示例摘要" = ["Example.Mail", "Example.Chat"]
"inbox@Island-key-示例摘要" = ["*"]
```

假设三者依次订阅了 `source="Example.Mail"`、`fallback=true`、`all=true`，则 `mail` 接收邮件，`general` 只接收 `Example.Chat`，`inbox` 接收其余应用。

配置保存后生效。将插件的来源设为 `[]` 即全部关闭，删除该插件的键则恢复其默认值。配置不可读时停止分发；列表中的无效项会被忽略，「关于 → 诊断与文件」显示首个错误的行号。键绑定插件 ID 和签名公钥指纹，开发插件绑定入口路径。卸载保留配置，同 ID、同签名重装后沿用；换签或移动开发入口使用独立的设置。此设置只控制宿主分发，插件本身仍是[受信任的进程内代码](../adr/0003-trusted-in-process-plugins.md)。

## 回调

回调在插件线程执行。首次报告来源状态；以后仅在状态或可见内容变化时调用。每个批次有四个字段：

| 字段 | 内容 |
| --- | --- |
| `sources` | 当前匹配的 `{[AUMID] = 状态}`，全应用订阅另含 `"*"`，未开启时为空表。`starting` 建立基线，`ready` 已就绪，`standby` 由其他订阅处理，`denied` Windows 未授权，`unavailable` 监听或读取失败 |
| `added` | 新增项数组。每项含 `id`、`source`、`group`、`tag`、`texts`、`has_inline_image` 和可选的 `app_name`、`avatar`、`activation`、`activate`。`group` 和 `tag` 缺失时为空串，`texts` 为按原顺序排列的字符串数组，可能为空 |
| `updated` | 原位替换后的完整项数组。同来源、同组、同非空标签的 `id` 稳定。无标签通知按内容与重数区分，内容变化表现为撤回、再新增 |
| `removed` | 已离开本订阅的 `id` 数组。包括系统移除、来源交接或失去访问权。用它清理插件持有的状态 |

当 `removed` 中的 `id` 与本插件已发布提醒的 `id` 相同时，宿主自动撤回对应提醒并清除其待阅副本；成功调用 `item.activate()` 打开原通知时也执行相同处理。插件无需在订阅回调里按超时状态自行清理待阅，只需维护自己的列表和状态。

`id` 是不透明字符串。按上次交给插件的状态计算差异；忙碌期间多次替换合并到末值，新增后立即撤回可能完全不可见。首次成功读取以及出错后恢复时只建立基线。系统唤醒或有效路由变化时复核访问权，发现 Windows 拒绝访问就清空所有来源的待发内容。单个应用读取失败只影响该来源；监听初始化失败时，更改有效来源或重新启用接收插件可重试。取消订阅不再回调，插件自行清理已有发布；已进入的回调会执行完毕。普通回调错误只报告摘要，不重试该批次。

### 图片与分类标记（`@min_host 0.4.2`）

- `avatar` 是可直接传给 `ui.image({bytes=item.avatar}, opts)` 的图片字节。只尝试读取通知指定的本机头像，最大 1 MiB，不下载远程图片。缺失或解码失败时应显示占位图标。通知未附头像时不会用应用图标填充。
- `has_inline_image` 表示通知含未指定 `placement` 的非头像正文图片，只判断结构，不读取图片内容。
- 专属适配可用 `watch({source="Example.Mail", activation_keys={"messageType"}}, fn)` 请求分类标记。仅 `activationType="protocol"` 且协议 URI 查询串有匹配项时返回 `activation`。例如 `?messageType=News&other=42` 只产生 `item.activation.messagetype == "News"`。键名转小写，值保留大小写；键和值均限 1–64 个 ASCII 字母、数字、`_` 或 `-`。按 `&` 或 `;` 分隔，不解码转义，重复键取最后一个有效值。标记只用于分类，不作为启动命令。

### 点击原通知（`@min_host 0.4.2`）

仅具体来源可以用 `activation_origins = {"example-mail://open"}` 声明应用协议入口。格式为 `scheme://host`，不含路径、端口、凭据或查询串。只匹配根 `<toast activationType="protocol" launch="…">` 的协议和主机名，忽略大小写，路径须为空或 `/`。不匹配或指定了目标应用包时没有 `item.activate`，附属按钮的 `arguments` 不会成为整条通知的点击目标。

```lua
local function show(item)
  local label = island.ui.text("收到新邮件")
  return island.alert {
    id = item.id, on_click = item.activate,
    view = {compact = {leading = label}, expanded = {center = label}},
  }
end
```

`item.activate()` 无参数，在岛上控件或提醒本体的操作回调内把原 URI 交给 Windows 注册的处理程序。Windows 接受请求返回 `true`，失效或启动失败返回 `nil`。与 `island.open_settings()` 共用每次用户操作一次的额度。替换时用新项重建提醒，撤回或失去来源后旧动作失效。只改点击目标也会触发更新。宿主不向插件提供原 URI，也不代替应用清除通知或标记已读。

## 示例：用一个 Activity 汇总新消息

将 `Example.Mail` 替换为实际 AUMID。例子只展示数量，不展示消息正文。

```lua
--[[
==IslandPlugin==
@id mail
@name 邮件提醒
@version 0.1.0
@api 1
@min_host 0.4.1
==/IslandPlugin==
]]
local live, activity = {}, nil
island.notifications.watch({source="Example.Mail"}, function(batch)
  for _, id in ipairs(batch.removed) do live[id] = nil end
  for _, item in ipairs(batch.added) do live[item.id] = true end
  -- 替换沿用同一 id，不增加计数。
  local count = 0
  for _ in pairs(live) do count = count + 1 end
  if activity and activity.state.count == count then return end
  if count == 0 then
    if activity then activity:finish(); activity = nil end
  elseif activity then
    activity:set {count = count}
  else
    activity = island.activity {
      state = {count = count},
      view = function(s)
        return {compact = {leading = island.ui.text("新邮件 " .. s.count)}}
      end,
    }
  end
end)
```

宿主不拦截系统横幅，也不转交原始 XML。Windows 未必向普通桌面进程公开指定应用的历史，`ready` 仅表示读取成功。插件避免记录正文或把敏感信息留在[待阅](publication.md#打扰等级)。扩展时保留现有字段含义，插件忽略不认识的字段。

[API 目录](index.md) · [加载与事件](runtime.md)
