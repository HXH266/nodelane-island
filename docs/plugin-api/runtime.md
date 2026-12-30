# 加载与事件

一个插件代次独占一条插件线程和一个 LuaJIT VM。加载入口时即可读取 `island.settings` 和[插件数据 `island.storage`](storage.md)。
插件是受信任的进程内代码，可使用 `ffi`、`io`、`os`、`debug` 和 Lua C 模块。

## 开发目录

用 Debug 或启用 `dev-tools` 的宿主运行 `island --dev-plugins DIR`。`DIR` 是入口的父目录：

```text
DIR/
  quota.lua
  cpu-meter/
    init.lua
    meter.dll
    icon.png
```

- 仅本次启动监听 `DIR`。保存触发热重载。忽略以 `.` 开头的文件和目录。
- 单文件用 `.lua`；带资源、辅助 Lua 或 DLL 的插件用目录和 `init.lua`。两者都要写 [Header](header.md)。
- 正式模式按安装记录加载。同 ID 的已安装插件优先。程序旁的 `plugins/` 仅供初装。
- LuaLS 选择 `LuaJIT`，将宿主 `sdk/lua` 加入 `workspace.library`。LuaJIT 没有 `//` 和内置 `utf8`，64 位整数可用 `ffi.new("int64_t", value)`。

## 订阅事件

在入口顶层订阅。`island.on`、计时器和句柄等待都返回可 `:cancel()` 的句柄。

```lua
local low = island.settings.low
island.on("settings", function(settings)
  low = settings.low
end)
local check = island.every(60000, function()
  island.log.debug("当前阈值", low)
end)
island.on("unload", function() check:cancel() end)
```

| 调用 | 何时使用 |
| --- | --- |
| `island.on("settings", fn)` | 收到新的生效值；没有监听器时，设置变更会重载插件。Channel 策略变更由宿主直接处理 |
| `island.on("presentation", fn)` | 按 [Activity 可见性](publication.md) 启停耗时任务 |
| `island.on(event, fn)` | 接收插件自带模块的[自定义事件](native.md) |
| `island.after(ms, fn)` / `island.every(ms, fn)` | 延迟一次或周期执行。动效由宿主驱动 |
| [`island.clock {position_ms, rate?}`](views/progress.md#时钟快照与进度绑定) | 0.4.7 起，创建不可变时钟快照；`clock:at(target_ms, fn)` 订阅一次时间节点 |
| `island.wait_once(handle, fn)` | 首次触发后，在调用 `fn()` 前自动取消订阅。适合等待进程或线程退出 |
| `island.wait(handle, fn)` | 确认是进程句柄时仅在退出后调用一次 `fn()`，其他句柄持续等待直到取消订阅或插件卸载 |
| `island.notifications.watch(filter, fn)` | 订阅[指定或所有应用的 Windows 系统通知](notifications.md)，接收状态和合并后的变化 |
| `island.log.debug/info/warn/error(...)` | 写带插件 ID 的宿主日志。`print` 等同 `info` |

### 等待 Win32 句柄

仅需一次通知时用 `island.wait_once`，例如等待线程退出或手动复位事件首次触发。宿主在调用 Lua 前释放等待槽位，即使回调报错也不会再次触发。

```lua
-- thread 是插件已获得的线程句柄（不是线程 ID）
local ticket = island.wait_once(thread, function()
    island.log.info("子线程已退出")
end)
-- 如果提前放弃等待，在取消或超时路径调用 ticket:cancel()
```

两种等待都返回可取消的订阅。宿主注册时复制句柄，取消订阅只释放宿主的副本。插件负责关闭原句柄，关闭原句柄不会取消订阅。

需要反复接收信号时可用 `island.wait`，例如监听自动重置事件。使用手动重置事件时，插件须按事件协议及时复位或取消订阅。仅从回调返回不会复位事件。

### 等待进程退出

`island.wait` 注册时复制句柄。宿主确认是进程句柄后，每次订阅仅通知一次退出，进入回调前已解除该订阅。即使进程在注册前已经退出，回调也在消息泵中执行。不同订阅互不影响，仍可提前 `:cancel()`。

```lua
-- process 是调用方持有的可等待进程句柄。注册成功后即可关闭原句柄。
island.wait(process, function()
  island.log.info("进程已退出")
end)
```

事件等其他句柄和无法确认类型的句柄沿用重复等待语义。手动复位事件只要保持有信号就会重复唤醒；需要单次通知时用 `island.wait_once`。

排查高频唤醒时，在「关于 → 诊断与文件」开启「统计插件消息泵唤醒次数」。进入插件的「渠道与诊断」可查看或复制当前代次的线程号和累计值。进程退出、其他句柄、收件箱、Windows 消息和超时按等待返回来源计数。定时器按实际回调次数另计，一轮可触发多个。统计不测 CPU 耗时，重新进入诊断可读取新值。关闭后暂停累计，重载插件从零开始，重启宿主后开关恢复关闭。

## 卸载与交接

在 `island.on("unload", fn)` 中取消请求、停止并回收自建线程。不要沿用旧代句柄。

- 同批旧代共享 1 秒退出期限，退出即交接，超时放弃旧线程。
- 热重载时，仍活跃的 Activity 从首次失去发布者起保留 1 秒。新代用同一 `id` 接管；连续重载不续期。`act:finish()` 立即结束。
- 停用或删除插件会结束其所有发布。换代时[临时岛](publication.md#transient)直接关闭。
- 受管插件启动时检查更新，默认开启[同签自动更新](../design/updates-and-store.md#插件安装与更新)，支持逐项或批量手动更新。安装记录原子替换前失败，旧版继续运行；替换后立即重载，保留停用和 Safe Mode 状态。新版初始化失败仍保留新版。

## 失败后如何恢复

**入口失败**：编译或顶层执行（含 `require`）失败时，本代停用，仍执行已注册的 `unload`。修复后从插件详情点「重载插件」或保存开发入口。仅改 Settings 不会重启。

**回调失败**：普通 Lua 错误只终止本次回调，首次通过 `host` Channel 报告。预览、系统通知回调和凭据错误使用固定摘要。传到宿主的[原生异常](native.md)会停代，首次致命错误有独立的诊断 Alert。

**线程繁忙**：连续 2 秒未返回消息泵时，看门狗通过 `host` 发出一次 banner，撤销该代持有的[主题](theme.md)。超时的这批回调不能重新提交主题，返回消息泵后可在下一批回调中重新申请。宿主等待通道和写配置时暂停计时；原生阻塞等待使用 `busy_begin` / `busy_end`。

**Safe Mode**：下次启动根据原生崩溃记录或初始化标记，隔离可归因的插件并提示 ID。点「解除隔离并重试」时先复验入口、启用状态和最新 Settings，准备成功才解除隔离。启动和重试均在健康运行 5 秒后清除初始化标记。

[API 目录](index.md) · [原生模块](native.md)
