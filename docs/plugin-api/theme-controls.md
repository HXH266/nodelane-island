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
            selected = "#7EFFE32A", border = "#7EFFE3", border_width = 2,
        },
        segmented = {height = 30, radius = 6, fill = sky, label_padding = 4},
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

**表面**接受颜色字符串（`#RRGGBB` / `#RRGGBBAA`）或 [`ui.canvas`](views/canvas.md)。画布宽高必须为正，不能带 `scroll`、`on_hover`。只使用画布的原始宽高和绘制指令，忽略 View 的 `frame`、`padding`、`opacity` 和 Key。绘制函数在插件线程创建画布时执行，宿主只接收不可变指令；直接传函数会报错。主题的 `colors` 仍对纯色画刷做一次映射，渐变色标保持原色。

宿主把画布沿两轴缩放到目标部件，按该部件的实时圆角或弧线裁剪。进度、缓冲、分段选择、按压、开关和 spinner 使用宿主现有的读数、弹簧和相位。静止的自绘表面无需 `animated`。透明像素不改变命中、拖动、键盘操作或辅助功能。尺寸使用 DIP，宽高、直径和环宽为正，圆角、间距和描边宽度可为零。`controls` 的度量优先于 `button_height`、`button_radius`、`control_scale`；View 的显式 `frame` 和 Slot 可用空间仍约束最终布局。

| `controls` 字段 | 可自绘的表面 | 其他参数与边界 |
| --- | --- | --- |
| `button` | `background`、`hover`、`pressed`、`selected`、`disabled`、`loading` | `height` 是默认最小边长，`radius` 为圆角。`foreground`、`disabled_foreground` 设置文字和符号颜色；片段单独设色仍优先。`border`、`border_width` 调整选中态内描边，宽度 0 关闭。加载仍居中显示 spinner。 |
| `segmented` | 整行 `background`、选中底 `fill`、单项 `hover` / `pressed` / `disabled` | `height`、`radius`、`label_padding`（标签左右各一份）、`foreground`、`disabled_foreground`。选项命中与移动底共用内缩 3 DIP 的等分框。Compact 和按钮内只显示标签。 |
| `toggle` | `background`、`hover`、`pressed`、开启底 `fill`、拨钮 `thumb` | `width`、`height`、`radius`、`thumb_size`、`thumb_radius`。空间不足时等比缩小。拨钮直径最多为轨道短边。宽度不大于高度时拨钮居中，开启状态由 `fill` 区分。 |
| `progress` | `background`、`fill`、`buffer` | `height`、`radius`、分段间距 `gap`。每段按自己的可见长度缩放前景和缓冲；省略 `buffer` 时沿用前景的 40% 透明度。包括不确定进度条。 |
| `slider` | `background`、`hover`、`pressed`、`fill`、定位点 `thumb` | `width`、`height`、`radius`、`thumb_size`、`thumb_radius`。省略宽度时占可用余宽。命中高度至少 20 DIP，定位点只在拖动时显示。只读场景沿用 `progress`。 |
| `ring`、`gauge`、`spinner` | `background`、`fill` | 各自设置 `size`、`stroke_width`、`round`（布尔值，连续轨道用圆头）。画布覆盖表盘的内切正方形，宿主按读数或相位显示弧段。环宽影响中心 View 的可用内径。 |

`background` 替换内置底面。按钮叠加选中、禁用或加载层，开关叠加开启底，滑块叠加进度。`hover` 与 `pressed` 在这些底面上按反馈弹簧先后叠加，按下时保留悬停层。拨钮、定位点和按钮内容在最上方。分段选项的悬停和按下层随选中程度淡出。

## 菜单、焦点环和正文编辑框

- `menu` 是宿主紧凑菜单。`background`、`foreground`、`hover`、`pressed`、`border` 接受纯色。`border_width` 省略时固定为一个物理像素；显式值使用 DIP。`width`、`row_height`、`padding`、`radius` 同时用于绘制和命中。行高至少容纳文字及上下留白，宽高受工作区限制，过大圆角会收紧到首尾行内。
- `focus` 控制键盘焦点环。`color` 是纯色，`width` 是正描边宽度，`offset` 是描边内缘到目标轮廓的非负距离，后二者默认各 2 DIP。只为当前屏可见部分申请绘制表面。菜单与焦点环各自独立合成。
- `editor` 仅作用于正文编辑框。`foreground` 同时作用于阅读和原生编辑，`placeholder` 作用于阅读态空值提示。`background` 接受 `#RRGGBB` 或 `#RRGGBBAA`，跳过全局换色。阅读态始终保留底色透明度；激活后需开启 [编辑框合成](theme-editor.md) 才能保留。独立显示或回退时，Win32 `EDIT` 只支持实色底，使用指定的 RGB，忽略底色 alpha。省略 `background` 时阅读态透明，激活后使用黑底。
