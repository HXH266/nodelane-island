# 画布指令

用 `island.ui.canvas(w, h, draw, opts?)` 记录一幅图，默认静止。`draw(g)` 在插件线程同步调用一次，返回后 `g` 失效。过渡和滚动期间不回调 Lua。

```lua
local chart = island.ui.canvas(120, 22, function(g)
  local stops = {{0, "#0A84FF"}, {1, "#30D158"}}
  local tint = g:linear_gradient(24, 0, 120, 0, stops)
  g:arc(11, 11, 9, -90, 270, { width = 2, color = "#0A84FF" })
  g:clip(24, 0, 96, 22, function(g)
    g:bezier({{20, 18}, {50, -16}, {84, 38}, {124, 3}}, { width = 2, color = tint })
  end)
end)
```

原点在左上，向右、向下为正，坐标和尺寸为有限 DIP。宽高非负，为零时仍录制但不绘制。宿主按 View 实际大小缩放整幅图并裁掉越界部分。建议按预期显示尺寸绘制。极端尺寸使缩放比例无法有效表示时，宿主跳过该层绘制和续帧。

相同绘制指令不会重启过渡。实时柱形图等频繁更新的画布可声明 `@min_host 0.4.0`，用 `ui.canvas(w, h, draw, { key = "bars", transition = "none" })` 原地换图，避免单柱变化引起整图淡换。直切不影响展开、翻页或循环滚动。

## 悬停回调

声明 `@min_host 0.4.9` 后，`ui.canvas` 可在 `opts` 中设置 `on_hover = function(x, y) ... end`，供图表读数和准星跟随指针。省略时不监听。

```lua
local ui, act = island.ui
act = island.activity {
  state = { cursor = false },
  view = function(s)
    local chart = ui.canvas(160, 48, function(g)
      g:rect(0, 22, 160, 4, { corner = 2, color = "#FFFFFF29" })
      if s.cursor then
        g:line(s.cursor * 160, 4, s.cursor * 160, 44, { color = "#0A84FF" })
      end
    end, {
      key = "chart", transition = "none",
      on_hover = function(x) act:set { cursor = x or false } end,
    })
    return { expanded = { bottom = chart } }
  end,
}
```

- 命中可见画布时，`x`、`y` 为相对画布左上角的归一化坐标，范围 `0..1`（按 View 实际显示框换算，不随 `scroll` 相位偏移）。移出画布、被上层控件遮挡、翻页、收起、进入拖动或菜单打开时回传 `nil, nil`。`act:set` 浅合并表字段，示例用 `false` 清空旧读数。
- 宿主按帧合并指针移动，坐标未变不重复调用，静止时不产生额外帧；慢插件积压的同一画布通知只保留最新一条。
- 宿主按同一代次、同一呈现的最新快照查找回调。宽高为零、全透明、外层按钮禁用或移除 `on_hover` 后旧通知失效。全幅背景、主体背景与临时岛 Compact 不接收 `on_hover`；悬停回调不能用于打开设置或激活系统通知。

## 循环滚动

声明 `@min_host 0.2.0` 后，可用 `scroll` 让宿主循环平移整幅图。将下面的画布放在 `expanded.bottom`，收起后它就会停帧。

```lua
local band = island.ui.canvas(48, 18, function(g)
  g:rect(0, 8, 12, 2)
end, { scroll = { axis = "x", period_ms = 1800 } })
```

- `axis = "x"` 每周期向右移动一个画布宽度，`"y"` 向下移动一个画布高度。`period_ms` 是 500–60000 的整数，单位毫秒。两项都必填。
- 画布边界内首尾相接，每份图形单独裁剪。跨边的线条需在对边补齐。用 `ui.zstack` 将滚动画布放在静止的读数下方。
- 当所有图元都透明，或包围盒都在画布与 `clip` 的交集之外时，画布不再请求滚动帧。曲线与路径按保守包围盒判断，裁剪框只穿过图形空洞时仍可能续帧。
- 只在可见时推进，隐藏、切到其他页或被上层画布中的静态不透明纯色矩形完全遮住时暂停。预览和初始降低动态效果时显示原图，运行中切换为降低动态效果时停在当前画面。

## 全幅背景

声明 `@min_host 0.3.0` 后，`expanded.background` 可用单幅画布或一层 `ui.zstack`。下面的星点在静止底色上向右移动。

```lua
local ui = island.ui
local sky = ui.canvas(1, 1, function(g) g:rect(0, 0, 1, 1, { color = "#1B3150" }) end)
local stars = ui.canvas(380, 144, function(g)
  g:rect(45, 24, 2, 2)
end, { scroll = { axis = "x", period_ms = 45000 } })
local expanded = { background = ui.zstack { sky, stars }, center = ui.text("夜间观测") }
```

- 声明 `@min_host 0.4.7` 后也可使用单幅 `ui.image` 或[图像和画布混合的栈](content.md#图像资源)。图像按原始宽高比居中裁剪铺满，忽略正文的 `fit` 和圆角；建议省略 `size`，避免用缩略图铺满背景。
- 每幅画布宽高须为正有限数，至少有一条绘制指令，不能设 `on_hover`。栈不能为空，子项只能是画布或图像。可设 `key`、`opacity`，每幅画布可单独设 `scroll`。`frame`、`padding`、`layout_priority` 和 `shrink` 须保留默认值。栈保持 `align = "center"`、`spacing = 0`。
- 宿主按顺序由下至上铺满各层，画布沿两轴缩放，按展开体实时轮廓裁剪并保留描边。开始收起时停止滚动，背景随展开内容淡出。预览与降低动态效果沿用[循环滚动规则](#循环滚动)。
- Activity、Transient 和 Alert 均可使用。背景与正文分别匹配 Key。背景不算内容、不接收动作，也不迁移。[主题材质](../theme.md#着色器)可调整或省略全幅背景与主体背景，必要信息应放在正文 Slot。

## 主体背景

声明 `@min_host 0.4.10` 后，Activity、Transient 和 Alert 的顶层视图表可用 `background` 为胶囊主体提供背景。下面的星点在收起后的胶囊上持续滚动。

```lua
local ui = island.ui
local sky = ui.canvas(1, 1, function(g) g:rect(0, 0, 1, 1, { color = "#1B3150" }) end)
local stars = ui.canvas(168, 34, function(g)
  g:rect(12, 8, 2, 2)
end, { scroll = { axis = "x", period_ms = 45000 } })
local view = {
  background = ui.zstack { sky, stars },
  compact = { leading = ui.text("夜间观测") },
  expanded = { center = ui.text("夜间观测") },
}
```

- 与[全幅背景](#全幅背景)接受相同的层：单幅画布、单幅 `ui.image` 或一层图像与画布混合的 `ui.zstack`，宽高、绘制指令、`on_hover`、默认布局和 Key、`opacity`、`scroll` 规则相同。图像同样按 `cover` 居中裁剪铺满，忽略正文的 `fit` 和圆角。
- 宿主按顺序由下至上铺满所在胶囊 **Blob**，按实时轮廓裁剪，内置主题留出 `1` 物理像素的内切描边。横排、竖排、Minimal、Detached Blob、Alert `peek` 和 Transient 胶囊均可用。任务栏内收起的常驻胶囊需在没有主体背景时也能读清正文。
- 窄胶囊（侧边竖排、Minimal）优先使用顶层 `background_vertical`，没有时回退 `background`；横排胶囊始终使用 `background`。两者接受相同的层与规则，但可使用适合各自宽高比的画布（竖排与 Minimal 内容宽 26 DIP）。
- 每个胶囊 Blob 独立选择主体背景：按单元顺序取第一个提供 `background` 的单元（`peek` Alert 优先于常驻单元）；其余单元共用该背景，没有提供者时显示主题底色。切换提供者时淡换。同一提供者更新同一画布时，可设 `transition = "none"` 直切。
- 主体背景与 [`expanded.background`](#全幅背景)相互独立，可复用同一份 View；同一 Key 在两处分别续接。展开时锚点胶囊保留主体背景，展开体使用自己的全幅背景。
- 胶囊可见时持续播放循环滚动，收起展开体不会停止胶囊上的滚动；进入隐藏态、开启降低动态效果、移除背景或被上层不透明图层完全遮住时停止。预览与降低动态效果沿用[循环滚动规则](#循环滚动)。
- 背景不算内容、不接收动作、不迁移，也不参与命中。

## 几何与裁剪

| 指令 | 行为 |
| --- | --- |
| `g:line(x1, y1, x2, y2, opts?)` | 线段描边 |
| `g:rect(x, y, w, h, opts?)` | 填充矩形，圆角 `corner` 非负，默认 0 |
| `g:path(points, opts?)` | 折线描边，`closed = true` 时闭合 |
| `g:fill(points, opts?)` | 闭合填充，忽略线宽 |
| `g:arc(cx, cy, radius, start, sweep, opts?)` | 正右方为 0°，顺时针为正。扫角范围 −360° 到 360°，0 不画，±360° 为整圆 |
| `g:bezier(points, opts?)` | 依次给出起点、一个或两个控制点、终点 |
| `g:clip(x, y, w, h, draw)` | 仅裁剪回调内的指令，不改原点。嵌套时在录制阶段取矩形交集，层数受 LuaJIT 栈和可用内存限制。回调结束前，其他协程用同一画笔绘制会报错。回调失败丢弃本层及其子层指令并向外抛错 |

点可写 `{ x = 8, y = 4 }` 或 `{ 8, 4 }`。`width` 默认 1。线段和折线允许零线宽，圆弧和贝塞尔曲线要求正线宽。半径必须为正，矩形和裁剪宽高允许为零。

## 渐变

`color` 默认白色，可传颜色字符串、[颜色引用](index.md#颜色与局部底面)或复用画刷。下面两个调用只创建画刷：

- `g:linear_gradient(x1, y1, x2, y2, stops)`：两端点不能重合。
- `g:radial_gradient(cx, cy, radius, stops)`：从圆心到圆周。

`stops` 是至少含两个 `{ 偏移量, 颜色 }` 的连续数组。偏移量须在 `[0, 1]` 内，转为 `f32` 后仍严格递增。宿主不设色标数量上限，实际容量取决于可用内存和 Direct2D。色标间按预乘透明度在 sRGB 中插值，两端以外保持最近的颜色。

宿主 0.4.15 起，可在录制时为每个色标指定用途。下面的低温读数和曲线取同一原色，主题可分别调整文字和数据线：

```lua
local ui, C, cold = island.ui, island.ui.color, "#64B5FF"
local row = ui.hstack {
  spacing = 6,
  ui.text("低温 8°", { color = C.adaptive(cold) }),
  ui.canvas(64, 16, function(g)
    local line = C.adaptive(cold, { usage = "series" })
    local brush = g:linear_gradient(0, 0, 64, 0, {{0, line}, {1, C.accent}})
    g:path({{1, 4}, {30, 13}, {63, 7}}, { width = 2, color = brush })
  end),
}
```

[桌面 View](index.md) · [进度与采样图](progress.md)
