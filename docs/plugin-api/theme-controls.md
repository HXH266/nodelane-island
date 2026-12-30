# 主题控件外观与自绘

在 [`island.theme.apply`](theme.md) 的 `controls` 表中按类型设置外观。所有字段均可省略。一次 `apply` 替换完整主题，省略的类型回到默认外观。下面的画布在创建时录制一次，按钮和进度条可以共用：

```lua
local ui = island.ui
local sky = ui.canvas(80, 32, function(g)
    local brush = g:linear_gradient(0, 0, 80, 0, {
        {0, "#2155AC"}, {1, "#237B89"},
    })
    g:rect(0, 0, 80, 32, {color = brush})
    g:line(0, 1, 80, 1, {color = "#FFFFFF60", width = 2})
end)

assert(island.theme.apply {
    controls = {
        button = {
            height = 34, radius = 8, background = sky,
            hover = "#FFFFFF22", pressed = "#00000030",
            selected = "#7EFFE32A", selected_foreground = "#FFFFFF",
            border = "#7EFFE3", border_width = 2,
        },
        segmented = {
            height = 30, radius = 6, fill = sky, label_padding = 4,
            foreground = "#B3C8DE", selected_foreground = "#FFFFFF",
        },
        toggle = {
            width = 42, height = 24, radius = 8, background = "#49505B",
            fill = "#147E65", thumb = "#F4FFFA", thumb_size = 18, thumb_radius = 5,
        },
        progress = {height = 5, radius = 2, background = "#22334A", fill = sky},
        slider = {height = 8, fill = "#73C6FF", thumb = "#FFFFFF", thumb_size = 16},
        ring = {size = 24, stroke_width = 3, round = true, fill = sky},
        gauge = {stroke_width = 4, fill = "#FFE275"},
        spinner = {size = 18, stroke_width = 2, fill = "#7EFFE3"},
        menu = {width = 212, row_height = 34, padding = 5, radius = 10, hover = "#27435C"},
        focus = {width = 2, offset = 1, color = "#8DE5FF"},
        editor = {background = "#121B28", foreground = "#FFFFFF", placeholder = "#9BB0C6"},
    },
})
```

## 表面与交互

**表面**接受颜色字符串（`#RRGGBB` / `#RRGGBBAA`）或 [`ui.canvas`](views/canvas.md)。画布宽高必须为正，不能带 `scroll`、`on_hover`。只使用画布的原始宽高和绘制指令，忽略 View 的 `frame`、`padding`、`opacity` 和 Key。绘制函数在插件线程创建画布时执行，宿主只接收不可变指令；直接传函数会报错。`controls` 的纯色字段使用原始字符串，画布内可用[颜色引用](views/index.md#颜色与局部底面)。

宿主把画布沿两轴缩放到目标部件，按该部件的实时圆角或弧线裁剪。进度、缓冲、分段选择、按压、开关和 spinner 使用宿主现有的读数、弹簧和相位。静止的自绘表面无需 `animated`。透明像素不改变命中、拖动、键盘操作或辅助功能。尺寸使用 DIP，宽高、直径和环宽为正，圆角、间距和描边宽度可为零。`controls` 的度量优先于 `button_height`、`button_radius`、`control_scale`；View 的显式 `frame` 和 Slot 可用空间仍约束最终布局。

| `controls` 字段 | 可自绘的表面 | 其他参数与边界 |
| --- | --- | --- |
| `button` | `background`、`hover`、`pressed`、`selected`、`disabled`、`loading` | `height` 是默认最小边长，`radius` 为圆角。`foreground`、`selected_foreground`、`disabled_foreground` 设置文字和符号颜色。`border`、`border_width` 调整选中态内描边，宽度 0 关闭。加载仍居中显示 spinner。 |
| `segmented` | 整行 `background`、选中底 `fill`、单项 `hover` / `pressed` / `disabled` | `height`、`radius`、`label_padding`（标签左右各一份）、`foreground`、`selected_foreground`、`disabled_foreground`。选项命中与移动底共用内缩 3 DIP 的等分框。Compact 和按钮内只显示标签。 |
| `toggle` | `background`、`hover`、`pressed`、开启底 `fill`、拨钮 `thumb` | `width`、`height`、`radius`、`thumb_size`、`thumb_radius`。空间不足时等比缩小。拨钮直径最多为轨道短边。宽度不大于高度时拨钮居中，开启状态由 `fill` 区分。 |
| `progress` | `background`、`fill`、`buffer` | `height`、`radius`、分段间距 `gap`。每段按自己的可见长度缩放前景和缓冲；省略 `buffer` 时沿用前景的 40% 透明度。包括不确定进度条。 |
| `slider` | `background`、`hover`、`pressed`、`fill`、定位点 `thumb` | `width`、`height`、`radius`、`thumb_size`、`thumb_radius`。省略宽度时占可用余宽。命中高度至少 20 DIP，定位点只在拖动时显示。只读场景沿用 `progress`。 |
| `ring`、`gauge`、`spinner` | `background`、`fill` | 各自设置 `size`、`stroke_width`、`round`（布尔值，连续轨道用圆头）。画布覆盖表盘的内切正方形，宿主按读数或相位显示弧段。环宽影响中心 View 的可用内径。 |

`background` 替换内置底面。按钮叠加选中、禁用或加载层，开关叠加开启底，滑块叠加进度。`hover` 与 `pressed` 在这些底面上按反馈弹簧先后叠加，按下时保留悬停层。拨钮、定位点和普通按钮内容在最上方。分段选项的悬停和按下层随选中程度淡出。

宿主 0.4.15 起，按钮和分段选择可用 `selected_foreground` 单独指定选中前景。分段标签在常态和选中前景间插值；提供此项或 `palette` 后，未选中时不再额外降至 72% 不透明度。启用色板时，`controls` 指定的纯色直接使用，请为自绘底色配好前景。

按钮内显式着色的文字、片段和符号保留自己的颜色，禁用态优先。[`style = "plain"`](views/controls.md#按钮) 跳过常态底色和 `foreground`，沿用上级前景，仍支持悬停、按下反馈和 `selected_foreground`。

## 整框按钮外观

声明 `@min_host 0.4.16` 后，可用 `controls.button.bounds` 为显式设置 [`coverage = "bounds"`](views/controls.md#整框按钮) 的按钮单独配色或自绘。缺项逐字段继承 `controls.button`。普通按钮即使 `radius = 0` 也不使用这组覆盖值。`plain` 仍跳过常态底色和默认前景。

`bounds` 接受上表 `button` 的所有表面、前景和选中描边字段，不接受 `height`、`radius`。高度沿用普通按钮的布局规则；命中与反馈以最终矩形为准，圆角半径固定为 0。焦点环从矩形向外偏移，仍用 `controls.focus`。

- **子内容下方**：`hover`、`pressed` 依次叠在底面上，可能被不透明子图盖住。继承后两项都缺省时，`plain` 用所在底面的配套前景色提示悬停和按压；只提供一项时只叠加该项。非 `plain` 按钮省略 `background` 时沿用内置三态底面。
- **选中内描边**：宿主画完子内容后再画描边。`border` 缺省时取所在底面的配套前景，透明度乘 0.8；`border_width` 默认 1.5 DIP，最多为短边的四分之一。设为 0 关闭选中描边，保留悬停和按压反馈。
- **内边线**：`edge` 仅用于 `controls.button.bounds`。边线画在子内容上方、选中描边内侧，每条最宽 1 DIP，仍受裁剪和后绘制的兄弟节点遮挡。
  - 省略时，宿主补画一亮一暗两条线，让满幅不透明图像上也能看清反馈。强度随悬停、按压动画和选中描边的不透明度变化。
  - 指定纯色（`#RRGGBB` 或 `#RRGGBBAA`）时只画一条线。悬停时用指定不透明度的一半，按下或选中时用完整值，状态间随动画过渡。即使 `border_width = 0`，单线仍能提示选中状态。
  - 完全透明（如 `edge = "#00000000"`）关闭额外边线，保留独立的选中描边。把 `hover`、`pressed` 设为透明只影响子内容下方的反馈。

```lua
assert(island.theme.apply {
    controls = {
        button = {
            radius = 16, hover = "#FFFFFF20", pressed = "#FFFFFF36",
            bounds = { hover = "#56BCFF40", border = "#56BCFF", edge = "#B6E5FFCC" },
        },
    },
})
```

上例只改变整框按钮的悬停底、选中描边和内边线，两种按钮按下时都叠加 `#FFFFFF36`。

## 菜单、焦点环和正文编辑框

- `menu` 是宿主紧凑菜单。`background`、`foreground`、`hover`、`pressed`、`border` 接受纯色。有色板时默认使用根底面和配套前景。`border_width` 省略时固定为一个物理像素；显式值使用 DIP。`width`、`row_height`、`padding`、`radius` 同时用于绘制和命中。行高至少容纳文字及上下留白，宽高受工作区限制，过大圆角会收紧到首尾行内。
- `focus` 控制键盘焦点环。`color` 是纯色，`width` 是正描边宽度，`offset` 是描边内缘到目标轮廓的非负距离，后二者默认各 2 DIP。只为当前屏可见部分申请绘制表面。菜单与焦点环各自独立合成。
- `editor` 仅作用于正文编辑框。`foreground` 同时作用于阅读和原生编辑，`placeholder` 作用于阅读态空值提示。`background` 接受 `#RRGGBB` 或 `#RRGGBBAA`，跳过全局换色。阅读态始终保留底色透明度；激活后需开启[编辑框合成](theme-editor.md)才能保留。独立显示或回退时，Win32 `EDIT` 只支持实色底，使用指定的 RGB，忽略底色 alpha。省略 `background` 时阅读态透明，激活后使用根底色（无色板时为黑色）。
