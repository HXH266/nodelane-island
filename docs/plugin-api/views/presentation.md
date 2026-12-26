# 呈现模板

`local p = require "island.presentation"` 按需加载。模板返回普通 View 或 `IslandViews`，不负责发布和计时。

```lua
local p = require "island.presentation"
island.activity {
  state = { left = 12, total = 20 },
  view = function(s)
    local left = p.metric { key = "left", value = s.left, unit = "GB" }
    return p.activity {
      size = "m", icon = "Download", color = p.color.accent,
      title = "剩余流量", compact_title = true, status = left, trailing = left,
      bottom = p.progress_row { key = "quota", value = s.left / s.total },
    }
  end,
}
```

`p.activity` 和 `p.alert` 接收 `size, icon, color, title`，可加 `background, subtitle, compact_title, status, trailing, bottom`。`status` 放在 Compact 右侧，`trailing` 和 `bottom` 属于 Expanded。Activity 还提供 Minimal。宿主 0.4.13 起，`p.activity` 可以用 `size = { tier = "l", w = 560, h = 320 }` [自定义展开体尺寸](index.md#自定义展开体尺寸)。

M / L / XL 可传 [`header_height`](index.md#展开体顶行高度) 调整顶行高度。带 `subtitle` 时建议至少留 40 DIP（标题 20、间距 2、副标题 18）。设为 `0` 时，展开后只显示 `bottom`，收起时仍使用模板的图标和读数。

模板参数 `background` 是图标底色。若要添加[全幅背景](canvas.md#全幅背景)，在返回视图前给模板结果赋值，例如 `views.expanded.background = sky`；给 `views.background` 赋值则为收起胶囊添加[主体背景](canvas.md#主体背景)，两者可复用同一份画布。

任意 Slot 都能替换。`p.color` 各项仍是十六进制字符串。宿主 0.4.15 起，模板的颜色参数也接受[颜色引用](index.md#颜色与局部底面)，例如 `p.badge("Warning", island.ui.color.warning)`。也可直接使用 `p.gap`、`p.size` 和下列构件：

- `p.badge(icon, tint, key?, background?)`：带底色的符号，默认底色取 `tint` 透明度的 20%。
- `p.titles(title, subtitle?)`：标题和可选的副标题。
- `p.dial(icon, tint, value, side, glyph)`：进度环叠加符号。`side` 是直径，`glyph` 是字号。

## 只读构件

| 构造器 | 用法 |
| --- | --- |
| `p.status { key, icon, label, color? }` | 符号和短文案，颜色用于符号。适合 Compact、Expanded 的 `center` 或 `trailing` |
| `p.metric { key, value, unit, style?, color? }` | 有限数字和单位，颜色用于数字。数字字符串如 `"9.0"` 可保留小数位，不含空白或控制字符。默认 `metric`，大号 `kpi` 宜放 `center` |
| `p.progress_row { key, value, color? }` | 进度条和右对齐整数百分比。值在 `[0, 1]` 内，四舍五入，只有 1 显示 100%。右侧固定预留 36 DIP |
| `p.countdown { key, remaining, style?, color? }` | 有限秒数向上取整，显示 `m:ss` 或 `h:mm:ss`，不按天回绕。负数归零。默认 `metric`，可用 `kpi` 或 `caption` |
| `p.chip { key, text, icon?, color? }` | 单行状态标签，使用 `neutral` 局部底面，图文默认 `ui.color.text.secondary`。过长尾部省略，不能含 ASCII 控制字符或 Unicode 换行符 |

Key 和文案要非空白。刷新或迁移同一行时复用 Key；不同行用不同 Key，避开模板的 `icon`、`title`、`sub`。`p.metric` 的数字固定用 `numeric`，单位用 `fade`。需要直接换字时，改用 [`ui.text` 的 `transition = "none"`](content.md#文字)。

## 操作与反馈

`p.actions` 接受 1–3 项，每项需要 `key`，以及 `label`、`icon` 中至少一个。两者都有时图标在前，整列是一个按钮。

可设 `size`（图标字号）、`accent`、`selected`、`loading`、`disabled`、`accessible_name`（默认标签或图标名）。可用动作必须提供 `on_click`，加载时可省略，禁用时必须省略。

`p.feedback` 可直接用作 Alert 的 `view`：

```lua
local p = require "island.presentation"
island.alert { id = "export", view = p.feedback {
  kind = "success", title = "已导出", subtitle = "文件已保存到下载目录",
} }
```

`kind` 取 `info`、`success`、`warning` 或 `error`。标题、可选说明及文字动作需为非空白单行。默认 Expanded-S；传单个 `action` 时使用 M，动作 Key 不能是 `icon`、`title` 或 `sub`。`peek` 只显示 Compact，必要操作还要保留在 Activity 或来源应用中。

## 时间轴

`p.timeline { key, position, duration, color?, on_seek?, controls? }` 返回 Expanded 的 `bottom`。单用选 M，配 `controls = p.actions { ... }` 选 L。

- `position`、`duration` 为有限秒数，可有小数。时长须大于零，未知时省略时间轴。当前位置限制在 `[0, duration]`，仅时标向下取整。
- 默认是只读进度条。传 `on_seek` 后用滑块，松手或键盘调节时回传最新快照对应的秒数。插件用下一份快照确认或回传原值。
- 目标变化时换 Key。时标占用 `key .. ":pos"` 与 `key .. ":dur"`，不要重复使用。

[桌面 View](index.md) · [发布与预览](../publication.md)
