# 桌面 View

用 `island.ui` 构建单个 View，填入 [Activity、Alert 或 Transient](../publication.md) 的 Slot。只想组合图标、标题和读数？从[呈现模板](presentation.md)开始。

- [文字、图标和图像](content.md) · [滚动正文](content.md#滚动正文) · [正文编辑框](content.md#正文编辑框)
- [按钮、开关、滑块和选择](controls.md)
- [分页与短列表](navigation.md)
- [进度、仪表与采样图](progress.md) · [时钟快照与进度绑定](progress.md#时钟快照与进度绑定)
- [画布指令](canvas.md) · [全幅背景](canvas.md#全幅背景) · [主体背景](canvas.md#主体背景)

## 呈现与 Slot

| 呈现 | 可填内容 |
| --- | --- |
| `compact` | 横排用 `leading`、`trailing`，Activity 还可为侧边提供单个 `vertical` View。Alert 和以胶囊首发的 Transient 至少提供一个横排 Slot |
| `minimal` | 单个 View，空间不足时显示。宜用符号、封面或进度环 |
| `expanded` | `leading`、`center`、`trailing`、`bottom`。Alert 和 Transient 至少填一个可用 Slot；Transient 也可改用[单根 View 与尺寸表](../publication.md#展开布局) |

Activity 的各呈现可选。`expanded.size` 取 `s`（仅顶行，高 52 DIP）、`m`（默认）、`l` 或 `xl`。

### 自定义展开体尺寸

保留 `@api 1`，声明 `@min_host 0.4.13`。Activity 和分栏 Transient 可以把 `expanded.size` 写成表，按需覆盖宽或高：

```lua
local ui = island.ui
local expanded = {
  size = { tier = "l", w = 560, h = 320 },
  center = ui.text("旅行相册", { style = "title" }),
  bottom = ui.scroll_text("已同步 216 项，剩余 84 项。", { key = "summary" }),
}
-- 只改宽：{ w = 420 }                    → M，420 × 144
-- 只改高：{ tier = "l", h = 280 }       → L，380 × 280
```

- `tier` 可选，取 `s`、`m`（默认）、`l` 或 `xl`。档位决定圆角、留白、顶行和控件规则。S 加高后唯一一行居中，仍无 `bottom`；M / L / XL 把新增高度分给 `bottom`，也可设 `header_height = 0` 让正文独占内容区。
- `w`、`h` 是包含内边距的首选外形尺寸，至少指定一项，值为有限正数 DIP。省略的轴沿用档位。宽度至少 36，高度至少 100（S 为 84），可超过 XL。宿主按屏幕、工作区和锚点限制尺寸，在实际空间内重排。`fit`、`fill`、百分比和上下限仅供[临时岛单根 View](../publication.md#展开布局)使用。
- `act:set` 或 `t:update` 可改变尺寸。宿主从当前轮廓续接形变，保留同 Key 元素的迁移；插件只提交新快照。尺寸无效时更新失败，保留原快照和动作。

### 展开体顶行高度

声明 `@min_host 0.4.12` 后，分栏展开体可用 `expanded.header_height` 设置 `leading`、`center`、`trailing` 共用的顶行高度。单位 DIP，取非负有限数。省略时即使顶行为空也保留默认高度。S 没有 `bottom`，单根 `expanded.root` 没有分栏，两者都不能设置此项。

| 档位 | 默认宽 × 高 | 默认顶行 + 行距 + `bottom` | 默认外形、`header_height = 0` 时的 `bottom` |
| --- | --- | --- | --- |
| M | 380 × 144 | 56 + 12 + 40 | 340 × 108 |
| L | 380 × 204 | 56 + 14 + 98 | 340 × 168 |
| XL | 480 × 260 | 64 + 16 + 140 | 432 × 220 |

正值只在顶行和 `bottom` 之间重新分配高度，不改变列宽和外形。例如默认 L 设为 `36` 时，`bottom` 高 `168 − 36 − 14 = 118`。有 `bottom` 时宿主会限制顶行高度，通常至少给正文留 20 DIP；小工作区以实际可用空间为准。

设为 `0` 时忽略三个顶行 Slot 及其回调，取消行距，必须提供有内容的 `bottom`。例如[整页翻页](navigation.md#分页)时，可以让第一页有标题，第二页只显示读数：

```lua
local ui = island.ui
local expanded = {
  size = "l", header_height = 0,
  bottom = ui.pager {
    key = "transfer",
    ui.vstack { key = "summary", spacing = 10,
      ui.text("下载进度", { style = "title" }), ui.progress(0.64) },
    ui.text("64 MB / 100 MB", { key = "details", style = "kpi" }),
  },
}
```

### 侧边竖排

Dock 或脱离的胶囊停在左、右侧时，宿主依次选用 `compact.vertical`、`minimal`、插件 `@icon`。前者仍是 `compact`，后两者回调 `minimal`。竖排内容宽 22 DIP，按内容定高（至多 128 DIP），不旋转文字或图像。用 `ui.vstack` 组合短读数，横竖布局可复用同一 Key。偏好卡片的「侧边竖排」按相同规则预览。

```lua
local ui = island.ui
local sky = ui.symbol("Cloud", { key = "sky" })
local temp = ui.text("18°", { key = "temperature", style = "caption" })
local views = {
  compact = { leading = sky, trailing = temp,
              vertical = ui.vstack { spacing = 4, sky, temp } },
  minimal = sky,
  expanded = { size = "s", leading = sky, center = ui.text("多云"), trailing = temp },
}
```

### 横排宽度

宿主 0.4.2 起，`compact` 只填一侧时，在该 Slot 的根 View 上设 `frame = { w = "fit" }`，单单元胶囊就按内容宽度（最多 132 DIP）加两端边距收拢，最小宽度从 168 降到 34 DIP。`p.chip` 已自带 `fit`。只给子项设 `fit` 或同时填两侧时，胶囊沿用默认宽度规则。

```lua
local ui = island.ui
local compact = { leading = ui.hstack {
  frame = { w = "fit" }, spacing = 6, ui.ring(0.4), ui.ring(0.7),
} }
```

宿主 0.3.0 起，`expanded.background` 可在四个 Slot 下方铺满画布，0.4.7 起也支持图像。它不占排版空间，也不计入有效内容。宿主 0.4.10 起，顶层 `background` 可按相同规则铺满 Activity 所在的收起胶囊，见[主体背景](canvas.md#主体背景)。窄胶囊还可用顶层 `background_vertical` 单独提供竖排/Minimal 背景，缺省回退 `background`。Activity 和 Transient 可在 M / L / XL 的 `bottom` 放置滚动正文。

Alert 不能声明 `xl` 或尺寸表。强提醒由宿主强制使用 XL，即使声明 `s`，此时 `bottom` 也可交互。切回 S 后，迟到的调整会被丢弃。

## 栈布局

`ui.hstack` 横排，`ui.vstack` 竖排，`ui.zstack` 层叠。`spacing` 指定间距，`align` 取 `start`、`center` 或 `end`。`ui.spacer(min?, opts?)` 从 `min` 起分配弹性空白。

```lua
local ui = island.ui
local leading = ui.hstack { spacing = 6,
  ui.symbol("Download", { shrink = false }),
  ui.text("华东地区离线地图更新", { frame = { min_w = 24, max_w = 112 } }),
  ui.text("86%", { style = "metric", layout_priority = 1 }),
}
```

空间不够时，示例先压缩名称，尽量保留图标和读数。

| 通用选项 | 规则 |
| --- | --- |
| `padding` | 数字设四边。`{8, 4}` 等同 `{x=8, y=4}`，可用 `left`、`right`、`top`、`bottom` 覆盖 |
| `frame` | `w, h, min_w, max_w, min_h, max_h` 含内边距，单位 DIP，非负有限数，同轴最小值不超过最大值 |
| `frame.w` | `fill` 从 0 起平分余宽，可用 `min_w` 预留。`fit` 按内容实测宽度收拢，弹性子项只在内部伸展 |
| `layout_priority` | 有限数，默认 0。只在父栈主轴比较，值小的先压缩，同级按下限以上的长度等比压缩。不改变叠放顺序或 Activity 的 Priority |
| `shrink` | 默认 `true`；`false` 把理想尺寸作为主轴下限 |
| `opacity` | 整体透明度。View、快照和预览的颜色接受 `#RRGGBB` 或 `#RRGGBBAA`，按钮浅底和强提醒描边叠乘 alpha |

先按边界限制尺寸，再分配余量；达到上限的项让出余量。下限之和超出 Slot 时先收紧间距，再等比压缩下限。宽或高为零的子树没有命中区，显式限为零也使迟到动作失效。`ui.list` 固定排版，只接受 `key` 和列表项。

## Key 与迁移

同一对象和操作保留 `key`。切换目标或动作时换 Key。普通 View 不能使用保留前缀 `\0list\0`（`\0` 是 NUL）。

同一 Activity 或同一次 Transient 发布内，胶囊与展开体按显式 Key 或带 Key 容器内的相对子路径迁移。需要同时显示两份时用不同 Key。同一布局内重复 Key 仅树序第一项获得稳定身份；横竖 Compact 可复用 Key，控件回调按实际方向分别解析。

宿主负责动效、拖动、融合和 Placement。插件可为 Transient 指定首发锚点，最终位置由宿主确定。Alert 和 Transient 不可拖动。

[API 目录](../index.md) · [发布与预览](../publication.md)
