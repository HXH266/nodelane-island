# 主题布局

在 [`island.theme.apply`](theme.md) 的 `layout` 表里设置布局。所有字段可省略，单位为 DIP，可用小数。每次提交替换整份主题，省略的字段恢复内置值。以下示例放大胶囊、缩小单元间距，只调整 M 档展开体：

```lua
assert(island.theme.apply {
    layout = {
        idle_width = 110, idle_height = 26,
        dock_reserve = 120, detached_reserve = 0,
        compact_min_width = 196, compact_max_width = 420, compact_height = 44,
        compact_padding_x = 10, compact_padding_y = 6, compact_gap = 12,
        slot_max_width = 180,
        segment_inset = 5, segment_gap = 2, segment_slot_gap = 8,
        minimal_width = 30, minimal_height = 26,
        minimal_padding_x = 3, minimal_padding_y = 2,
        vertical_segment_max_height = 160,
        attachment_gap = 4, transient_gap = 16,
        m = {
            width = 460, height = 180, padding_x = 16, padding_y = 12,
            header_height = 54, column_gap = 10, row_gap = 8,
        },
    },
})
```

数值须能表示为有限的 `f32`。胶囊、单元和展开体的宽高及其上下限、`slot_max_width` 取正数；间距、内边距及展开体内部各行列的尺寸允许为零。显式下限不能大于显式上限。只改一端时可以越过另一端的内置值。非法值会使整次 `apply` 失败。

## 胶囊和单元

| `layout` 字段 | 内置值 | 作用 |
| --- | --- | --- |
| `idle_width`、`idle_height` | 96、24 | 空闲态宽高。左右停靠时交换两轴。 |
| `dock_reserve`、`detached_reserve` | 宽屏 288、96 | 普通横排 Dock、Detached Blob 各自的总预留宽度。允许为零。 |
| `compact_min_width`、`compact_max_width` | 168、320 | 横排单单元 Compact 的宽度范围。设为相同值可固定常规宽度。 |
| `compact_empty_width` | 216 | 两侧均无内容时的默认宽度，仍受上限约束。 |
| `compact_height` | 34 | 横排高度，也是左右停靠时的胶囊宽度。 |
| `compact_padding_x`、`compact_padding_y` | 自动、5 | 单单元每侧内边距。自动值依端部内容为 6、10 或 12；显式值对两端均生效。 |
| `compact_gap` | 20 | 单单元 leading 和 trailing 同时存在时的最小间距。 |
| `slot_max_width` | 132 | 每个横排 Compact Slot 的宽度上限，含多单元和 Transient。 |
| `segment_inset` | 4 | 胶囊外缘到单元热区的内缩量。横排完整单元高、竖排完整单元宽为 `compact_height - 2 × segment_inset`。 |
| `segment_gap` | 4 | 相邻单元热区之间的留白，含更多入口。 |
| `segment_min_width` | 26 | 横排完整单元的最小宽度。 |
| `segment_padding_x`、`segment_padding_y` | 自动、1 | 横排完整单元内部每侧留白。自动值通常为 8，圆形元素贴外端盖时为 2。 |
| `segment_slot_gap` | 6 | 一个横排完整单元内 leading 和 trailing 的最小间距。 |
| `minimal_width`、`minimal_height` | 26、26 | Minimal 热区宽高。两轴独立，竖排仍按屏幕宽高解释。 |
| `minimal_padding_x`、`minimal_padding_y` | 2、2 | Minimal 每侧内边距，也用于竖排缺少可见内容时的插件图标。 |
| `vertical_min_height` | 52 | 竖排 Compact 整条胶囊的最小高度。 |
| `vertical_segment_min_height`、`vertical_segment_max_height` | 26、132 | 单个 `compact.vertical` 的高度范围，含内边距。 |
| `vertical_padding_x`、`vertical_padding_y` | 2、2 | 竖排完整单元每侧内边距。 |
| `attachment_gap` | 6 | 锚点到展开体、侧边读数、更多首行和相邻更多行的净距；也用于以 Dock 或 Activity 为来源的 Transient。 |
| `transient_gap` | 12 | Transient 与指针或外部屏幕矩形的净距。工作区锚点沿用自身的定位点与支点。 |

省略预留量时沿用[内置窄屏预算](../design/visual-and-motion.md)。显式指定时，从本屏工作区宽度扣除一次预留量，尽量保留 `compact_min_width`，同时两端各留至少 8 DIP。设为 `0` 可用到这两条边距。预留量不改变竖排、更多列表和任务栏内的预算。

横排单单元遇到单 Slot 根 View 的 `frame.w = "fit"` 或展开迁移时，可收窄到 `compact_height`；仍受最大宽度和可用空间限制。多单元按内容定宽，精简触发长度沿用用户设置。只有可见且能节省主轴长度的 Minimal 才参与精简。横排用宽度、竖排用高度计算节省量，另一轴受胶囊内框限制。更多列表每行按单单元 Compact 排版。

底部任务栏两端的实测空隙分别计算。宽度至少为 `compact_min_width + 16`、高度至少为 `compact_height` 才能入槽。两端各留 8 DIP，其余宽度全部可用，多单元没有额外槽宽上限。例如最小宽 96、高 24 的主题可进入 112 × 24 DIP 的空隙；上例最小宽 196、高 44，需要 212 × 44 DIP。切换主题或系统按钮挤占空间时，放不下的胶囊立即退到同侧工作区，空间恢复后回位。

Transient 的紧凑态按一个横排完整单元排版，左右各加 `segment_inset`。分栏展开时采用对应档位；单根 View 沿用自身的尺寸、内边距和支点约束。

## 分栏展开体

分别在 `layout.s`、`layout.m`、`layout.l`、`layout.xl` 设置默认值，适用于 Activity、Alert 和分栏 Transient。业务插件显式声明的 [`expanded.size.w`、`expanded.size.h`](views/index.md#自定义展开体尺寸) 和 [`expanded.header_height`](views/index.md#展开体顶行高度) 分别优先。各档默认值如下：

| 字段 | `s` | `m` | `l` | `xl` |
| --- | ---: | ---: | ---: | ---: |
| `width`、`height` | 380 × 84 | 380 × 144 | 380 × 204 | 480 × 260 |
| `padding_x`、`padding_y` | 18、16 | 20、18 | 20、18 | 24、20 |
| `header_height` | 52 | 56 | 56 | 64 |
| `leading_width` | 52 | 56 | 56 | 64 |
| `trailing_min_width`、`trailing_max_width` | 36、88 | 36、88 | 36、88 | 36、88 |
| `column_gap` | 12 | 12 | 12 | 12 |
| `row_gap` | 无底栏 | 12 | 14 | 16 |

`padding_x`、`padding_y` 分别是每侧的水平、垂直内边距。顶行中相邻 Slot 间留 `column_gap`，leading 使用指定宽度，trailing 按内容在范围内取宽，center 使用余宽。`row_gap` 位于顶行与 bottom 之间。

S 只有居中的顶行。从宿主 0.4.16 起，`layout.s.header_height = 0` 按省略该字段处理，避免隐藏唯一的内容行。M / L / XL 仍允许显式设为 `0`，此时省去顶行和行距，`bottom` 独占内框。

多页 `ui.pager` 的页码占用右侧 18 DIP。两行共用这片区域，已有的右内边距可以抵扣，单页不额外留白。若补足差额会耗尽网格的内容宽度，宿主省去页码，保留内容和翻页操作。切换主题后，仅显式选择[网格分页](views/navigation.md#网格分页)的分页器按净空间重新分列、分页；手排页保留原分组。

## 空间约束

布局会随主题替换、停靠方向和显示器变化重新计算。工作区、屏幕边距、任务栏实测空隙、停放避让和来源侧可用空间仍然生效。矮屏上，沿用内置高度的常驻展开体会优先保留最小分栏高度，可能遮住锚点；主题指定档位高度后按锚点一侧的剩余空间压缩。尺寸过大时宿主会收窄、折叠或裁剪内容；过大的内边距可能耗尽整个 Slot。调整主题不会改写 View 自身的 `frame`、`padding`、栈间距或已保存的停放位置。静态图像滤镜仍按插件发布时的设计尺寸计算。

工作区停放要求胶囊在四边各留 8 DIP 后仍能容纳当前主题的厚度和最小长度。拖动预览可以缩小，松手时无处停放则归回 Dock。若已保存的停放位置因主题或工作区变化而放不下，分组暂回 Dock，空间恢复后重试原位置。

附着净距只改变位置。增大净距可能使液桥断开，空隙中的透明像素不产生新的单击热区。
