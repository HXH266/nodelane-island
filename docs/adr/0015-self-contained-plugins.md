# 微内核与独立插件包

宿主与插件需要独立构建、测试和发行。不同插件可能依赖同名模块的不同版本，插件包须完整描述自己的运行内容。

## 决策

- 宿主只提供通用机制：Island 外形、弹簧与液态融合，Placement、View 布局与 Transition，Arbiter、Channel 策略与系统上下文，输入、事件、偏好、安装与插件运行时。内核不依赖业务 WinRT 命名空间，不推断业务意图。业务插件用[颜色引用](../plugin-api/views/index.md#颜色与局部底面)声明用途，[主题插件](../plugin-api/theme.md)定义配色规则或接管最终合成，双方无需识别彼此。
- 作者在 Slot 内自由组织 View。[内核 API](../plugin-api/index.md) 按 Header `@api` 版本化；可选的 [island.presentation](../../sdk/lua/island/presentation.lua) 只用公开 `island.ui` 组合普通 View，不参与仲裁。
- [插件数据存储](../plugin-api/storage.md)按插件 ID 和来源分库，使用 `rusqlite` 静态编译 SQLite，统一 Windows 10 和 11 的事务和提交钩子行为。每代在插件线程按需打开一个连接，沿用默认回滚日志。每键独立保存 JSON，批量更新只提交一次；提交钩子会回滚已退役代次的事务。无需额外的存储线程或定时刷盘。
- 宿主 0.4.2（内核 API 1、原生 ABI 2）用 libcurl 为所有插件提供[通用 HTTP 请求](../plugin-api/http.md)，避免各包重复携带网络库。默认异步查询 Windows 系统代理，不读取代理环境变量；插件可按请求直连或指定代理。默认不跟随重定向，插件间不共享 Cookie。
- [商店、应用升级与 CLI](../design/updates-and-store.md#网络与代理) 通过 `island-http` 复用同一份静态 libcurl、Schannel 和系统代理路由，避免维护两套传输和代理策略。宿主、偏好进程的后台线程与插件传输线程分别持有 Multi 连接池，按请求创建 Easy 句柄，复用连接而不共享请求头或 Cookie。回环开发源和发布流程强制直连，发布凭据使用独立连接。
- 插件负责业务协议、授权、事件订阅、数据聚合、状态判断和动作执行。[Windows 系统通知](0016-system-notifications.md)由宿主按来源统一订阅和分发。插件自有的原生模块及其依赖随包交付，保留相对路径。`package.cpath` 只查该插件本代影子目录，`island.native` 返回其中的 DLL 路径。Lua C 模块动态链接[同一份 `lua51.dll`](0002-luajit-dynamic-lua51-dll.md)。
- 所有插件使用相同的[验签、选版与更新规则](../design/updates-and-store.md#客户端插件检查)。签名校验发行内容，公钥指纹隔离凭据。宿主启动时默认自动更新符合条件的同签插件，也支持手动更新。[安装记录](0014-managed-plugin-installations.md)决定生效版本。

## 原生模块契约

在 `luaopen_*` 中从 `island.native_api()` / `island.native_handle()` 取得 `IslandApi*` 和带代次的 `IslandPlugin`。自建线程只通过 `IslandApi::post` 投递事件；图片以字节串交由插件线程用 `ui.image` 解码。插件线程阻塞等待时成对调用 `busy_begin` / `busy_end`。

模块可把线程绑定到 userdata，在 `__gc` 中停止并等待线程退出。正常卸载时插件线程中的 `lua_close` 先触发 `__gc`，再卸载 DLL。详见[原生桥接](../plugin-api/native.md)。

## 取舍

各插件独立携带依赖可能增加包体积，换来模块版本随插件统一验签、安装和热重载。宿主 workspace 与测试夹具自足，默认发行包只含宿主及其运行文件。发行方可显式[附带已签名的本地插件包](../distribution.md#构建输入)。
