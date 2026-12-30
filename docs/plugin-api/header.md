# 插件入口与 Header

把下面的内容保存为 UTF-8 文件 `quota.lua`，放入[开发目录](runtime.md)。加载后，Compact 显示 `80%`。

```lua
--[[
==IslandPlugin==
@id quota
@name 配额
@version 0.1.0
@api 1
@tags 效率 配额
==/IslandPlugin==
==Settings==
low = { type = "slider", label = "预警阈值", default = 20, min = 5, max = 60, unit = "%" }
==/Settings==
==Channels==
level = { kind = "activity", label = "剩余配额", resident = "always" }
low = { kind = "alert", label = "配额不足", level = "banner" }
==/Channels==
]]
island.activity {
  channel = "level",
  view = function()
    return { compact = { trailing = island.ui.text("80%") } }
  end,
}
```

## 身份与版本

Header 放在入口代码前的第一个块注释里。宿主在执行 Lua 前读取它。`==IslandPlugin==` 中有四个必填字段：

| 字段 | 约定 |
| --- | --- |
| `@id` | 插件的唯一标识。发布时为 1–64 个小写字母、数字或连字符；连字符只能单个出现在词间。避开 `host` 和 Windows 保留名，官方开发者平台另保留 `island-cli` |
| `@name` | 用户看到的名称 |
| `@version` | 插件版本。发布时用三段规范十进制非负整数，如 `1.2.0` |
| `@api` | 目标内核 API 主版本，当前填 `1`。原生 ABI 版本不填在这里 |

发布时还须用 `@tags` 指定[商店分类](../design/plugin-publishing.md#打包与发布)，可多选。

可选字段：

- `@min_host` 指定最低宿主版本，格式同 `@version`。商店按它和 `@api` 判断兼容性。[临时岛](publication.md#transient)和[循环滚动](views/canvas.md#循环滚动)要求 `0.2.0`，[画布全幅背景](views/canvas.md#全幅背景)和[滚动正文](views/content.md#滚动正文)要求 `0.3.0`，[采样图](views/progress.md#采样图)和[画布](views/canvas.md)的 `transition = "none"` 要求 `0.4.0`，[系统通知](notifications.md)要求 `0.4.1`，[从岛上打开设置](preferences/index.md#从岛上打开设置)、[Activity 活跃状态](publication.md#activity)和 [island.http](http.md) 要求 `0.4.2`，[翻页通知](views/navigation.md#翻页通知)要求 `0.4.4`。取最高要求，保留 `@api 1`。
  使用[全应用通知订阅](notifications.md)、[正文编辑框](views/content.md#正文编辑框)、[首显页](views/navigation.md#首显页)、[时钟快照与进度绑定](views/progress.md#时钟快照与进度绑定)、[单行滚动](views/content.md#单行滚动)、[片段着色](views/content.md#片段着色)、[图像资源与滤镜](views/content.md#图像资源)或[图像全幅背景](views/canvas.md#全幅背景)时，声明 `@min_host 0.4.7`；使用[画布悬停回调](views/canvas.md#悬停回调)时，声明 `@min_host 0.4.9`。使用[胶囊主体背景](views/canvas.md#主体背景)或临时岛的[可选锚点、直接展开、单根 View 与布局通知](publication.md#transient)时，声明 `@min_host 0.4.10`。使用[分栏展开体尺寸表](views/index.md#自定义展开体尺寸)时，声明 `@min_host 0.4.13`。
  [主题](theme.md)从 `0.4.14` 起可用。使用[颜色引用与局部底面](views/index.md#颜色与局部底面)、[自动徽标底色](views/content.md#图标)、[模板图像](views/content.md#图像)、[`plain` 按钮](views/controls.md#按钮)、[明暗外观、色板与适配规则](theme.md#色板与适配规则)、选中前景或 `alert_mask`、`theme_base` 等 HLSL 外观输入时，声明 `@min_host 0.4.15`。
  使用[按钮的 `coverage = "bounds"`](views/controls.md#整框按钮)、[分页器的 `grid`](views/navigation.md#网格分页)、[主题的 `controls.button.bounds`](theme-controls.md#整框按钮外观) 或 [HLSL 输入 `expanded_shape_mask`](theme.md#动态输入与外观参数)时，声明 `@min_host 0.4.16`，仍用 `@api 1`。
- `@description`、`@author`：描述、署名。
- `@icon`：`ui.symbol` 语义名、单个 UTF-8 码位或插件内相对图片路径。使用 `<id>.store/icon.png` 时可直接复用随包商店图标：插件 ZIP 未携带该文件且包内提供已验签的 `store/icon.png` 时，宿主安装时补入同一路径，供 `ui.image_source` 使用；插件自带同名文件优先。
- `@license`、`@source`：SPDX 许可表达式、HTTPS 仓库链接。

## Settings 和 Channel

这两块可省略，内容使用 TOML。每个[设置项](preferences/index.md)需要 `type`、`label` 和 `default`。插件用 `island.settings.low` 读取生效值。

TOML 含 `[[数组表]]` 时，用 `--[=[` 和 `]=]` 包住整个 Header，避免 `]]` 提前结束 Lua 注释。

Channel 名不能全为空白，在同一插件内跨种类唯一。`host` 是保留名。`label` 默认显示 Channel 名，可加 `description`。

- `kind = "activity"` 的 `resident` 取 `always`（默认，常驻）、`on_demand`（[活跃时自动显示](publication.md#activity)，其余时间可用滚轮、空闲胶囊或 Dock 三点唤出）或 `off`（隐藏）。Transient 使用同类渠道，前两档都允许就近显示。
- `kind = "alert"`：`level` 取 `peek`、`banner`（默认）或 `prominent`。`enabled = false` 关闭该渠道。`sound` 指定[提醒声音](#提醒声音)，默认跟随宿主；`loop = true` 开启循环播放。

省略 Channel 或引用未知、保留、种类不符的名称时，Activity 和 Transient 使用 `default`，Alert 使用 `alert`。先取该默认名的同类声明，缺省时分别用 `always`、`banner`，再应用用户覆盖。只有请求的名称被替换时才记录警告。

## 提醒声音

旧插件和隐式 `alert` 渠道自动跟随宿主默认音，现有 `island.alert` 发布代码无需修改。使用 `sound`、`loop` 或 `==Sounds==` 时保留 `@api 1` 并声明 `@min_host 0.4.12`。

| Alert 渠道的 `sound` | 插件默认声音 |
| --- | --- |
| 省略或 `"default"` | 用户在「打扰与渠道」选择的宿主默认音 |
| `"none"` | 静音，适合操作反馈或已有系统提示音的消息 |
| `"builtin:clear"`、`"builtin:soft"`、`"builtin:drop"`、`"builtin:bell"`、`"builtin:radar"` | 清脆、轻柔、水滴、钟声、雷达 |
| `"plugin:chime"` | 本插件 `==Sounds==` 声明的 `chime` |

默认只响一次。闹钟等需要持续提醒的渠道可以只加 `loop = true`，循环播放用户实际选定的声音，直到提醒结束或被抢占：

```toml
==Channels==
alarm = { kind = "alert", label = "闹钟", level = "prominent", loop = true }
==/Channels==
```

目录插件可以将多个声音随包分发。例如把文件放在 `init.lua` 旁的 `sounds` 子目录，替换示例的渠道声明如下：

```toml
==Sounds==
chime = { label = "风铃", file = "sounds/chime.wav" }
alarm = { label = "电子铃", file = "sounds/alarm.wav" }
==/Sounds==
==Channels==
level = { kind = "activity", label = "剩余配额" }
low = { kind = "alert", label = "配额不足", level = "banner", sound = "plugin:chime" }
==/Channels==
```

`file` 是插件内相对路径。使用单声道或双声道、16 位 PCM WAV，每个文件不超过 2 MiB、5 秒。同一插件的所有提醒渠道都能选择这些声音。升级时保持声音 ID 稳定；用户指定的声音被移除时，宿主回退到默认提醒音。声音读取或播放失败不影响提醒显示。

用户可按渠道覆盖插件默认值，打扰等级和声音独立。选择「插件默认」会删除声音覆盖项。详见[响铃时机](publication.md#响铃时机)。

## Commands

宿主自动为每个已发布的 Activity 提供展开或收起入口。需要自定义操作时，在同一块注释内增加可选的 `==Commands==` TOML 段。见[快捷命令与完整示例](commands.md)。用户在偏好窗口分配组合键。

## 用户覆盖

宿主合并 `config.toml`。例如用户可单独关闭常驻显示、保留提醒并提高阈值：

```toml
[plugins.quota]
enabled = true
priority = 40

[plugins.quota.channels.level]
resident = "off"

[plugins.quota.channels.low]
sound = "builtin:bell"

[plugins.quota.settings]
low = 30
```

插件通过[偏好接口](preferences/session.md)写设置，渠道策略和诊断由宿主管理。

[API 目录](index.md) · [发布与预览](publication.md)
