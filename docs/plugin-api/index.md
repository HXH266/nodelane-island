# NodeLane Island 插件 API

Windows 11 / Windows 10 22H2 x64 · LuaJIT 2.1（Lua 5.1 语义）· 内核 API 1 · 原生 ABI 2

插件声明内容和动作，用户选择显示策略，宿主负责布局和动效。

## 开始

- [写一个可运行的插件](header.md) — Header、Settings、Channel 和[提醒声音](header.md#提醒声音)。
- [快捷命令](commands.md) — 自动切换 Activity 的入口、声明自定义操作、查询快捷键和请求展开。
- [加载与事件](runtime.md) — 开发目录、热重载、计时器、[一次性等待与持续等待](runtime.md#等待-win32-句柄)、[等待进程退出与唤醒统计](runtime.md#等待进程退出)、[时钟快照与进度绑定](views/progress.md#时钟快照与进度绑定)、诊断和恢复。
- [HTTP 请求](http.md) — 同步请求、异步回调和取消。
- [插件数据存储](storage.md) — `island.storage` 键值读写、按前缀列举、批量提交和卸载清理。
- [Windows 系统通知](notifications.md) — 订阅指定或所有应用、专属适配优先、替换与撤回。
- [常驻胶囊临时定位](positioning.md) — 按屏幕和交互状态协调 Dock 与多个 Detached Blob。
- [发布与预览](publication.md) — [Activity 活跃状态与按需显示](publication.md#activity)、[活动进行时保持显示](publication.md#活动进行时保持显示)、一次提醒、[临时岛的定位与伸缩支点](publication.md#首发与定位)、[单根 View](publication.md#展开布局)和[单行输入试验](views/content.md#临时岛单行输入试验)。

## 组织界面

- [Island 主题与自定义 HLSL](theme.md) — [色板与适配规则](theme.md#色板与适配规则)、[可调半透明主题示例](theme-example.md)、[选择和切换](theme-management.md)、实时参数、纹理、后处理、桌面取样、命中轮廓、布局、字体、自绘控件与动效。
- [桌面 View](views/index.md) — Slot、[颜色与局部底面](views/index.md#颜色与局部底面)、[自定义展开体尺寸](views/index.md#自定义展开体尺寸)、[展开体顶行高度](views/index.md#展开体顶行高度)、布局、控件、[采样图](views/progress.md#采样图)、[滚动正文](views/content.md#滚动正文)、[正文编辑框](views/content.md#正文编辑框)和 `island.presentation`。
- [按钮和受控输入](views/controls.md) — [整框按钮](views/controls.md#整框按钮)与[对应的主题外观](theme-controls.md#整框按钮外观)、开关、滑块、步进器和分段选择。
- [分页与短列表](views/navigation.md) — `ui.pager` 可按可用空间[自动分列分页](views/navigation.md#网格分页)。手排页可用 [`initial_page`](views/navigation.md#首显页) 和 [`on_change`](views/navigation.md#翻页通知) 恢复上次浏览的页，或从 [Compact 图标直达指定页](views/navigation.md#从-compact-直达某一页)。
- [文字与图像](views/content.md) — [单行滚动](views/content.md#单行滚动)、[片段着色](views/content.md#片段着色)、[图像资源](views/content.md#图像资源)。
- [画布指令](views/canvas.md) — 静态图形、[悬停回调](views/canvas.md#悬停回调)、[循环滚动](views/canvas.md#循环滚动)、[全幅背景](views/canvas.md#全幅背景)与[主体背景](views/canvas.md#主体背景)。
- [插件偏好](preferences/index.md) — [从岛上打开设置](preferences/index.md#从岛上打开设置)、静态设置、`island.forms`、[Markdown 和文本复制](preferences/components.md#markdown-和文本复制)、自定义页面和凭据。

## 原生模块与 SDK

- [FFI、Lua C 模块和原生线程](native.md) — DLL 装配、`island.h` 和事件投递。

宿主提供全局 `island`，通过 `require` 按需加载 [island.http](http.md)、[island.presentation](views/presentation.md) 和 [island.forms](preferences/forms.md)。业务模块由插件随包提供。表单子模块和自动生成的动作名是内部实现。

请使用与目标宿主构建对应的 SDK。LuaLS 从 `sdk/lua/island.d.lua` 读取全局声明，从 `sdk/lua/island/` 读取模块签名。原生接口以 `sdk/include/island.h` 为准。
