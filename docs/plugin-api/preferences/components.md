# 偏好构件速查

`local p = island.prefs`。构造器接收一张具名参数表，返回值只用于构建页面。下表中 `?` 表示可选。

普通构件可省略 `id`。提供时须为非空字符串，在同级可见项中唯一。`visible = false` 跳过子树，`disabled = true` 禁用自身及后代的输入和动作。子树含 `trailing` 最深 16 层，不允许循环。

## 页面和布局

| 构件 | 参数 |
| --- | --- |
| `page` | `tabs, subview?`。至少一个 `{ id, title, children, actions? }` 子页 |
| `subview` | `title, on_close, children, footer_actions?`。用于[编辑草稿](storage.md) |
| `stack`, `grid`, `columns`, `card`, `filter_bar` | `children, gap?`。栈的 `axis` 为 `vertical` 或 `horizontal`，筛选栏默认横排。分栏和网格的 `columns` 默认 2，窄列回落。卡片可加 `title` |
| `section` | `title, description?, children, actions?, collapsible?` |
| `row` | `title, description?, icon?, badge?, modified?, on_reset?, trailing?` |
| `detail`, `tree` | `title, children`，可折叠。详情可加 `description` |
| `divider`, `empty` | `p.divider {}` 分隔内容；空态用 `icon, title, description, primary_action?, quick_picks?` |

`gap` 取 `xs`、`sm`、`md`（默认）或 `lg`。`icon` 与 [ui.symbol](../views/content.md) 共用符号名或单个字形。

## Markdown 和文本复制

偏好页和 [`island.forms`](forms.md) 的展示文字默认可拖选，按 `Ctrl+C` 复制显示的纯文本。设置行、分节与卡片标题、说明、表格、指标、徽章、反馈条、实体列表、文件路径和收起的文本值都支持以下选项：

| 选项 | 用法 |
| --- | --- |
| `selectable` | 默认 `true`。设为 `false` 关闭展示文字的选择和复制 |
| `font` | 使用 `"monospace"` 选择系统等宽字体，或传本机字族名，如 `"Consolas"`。字族名最多 31 个 UTF-16 单元 |
| `font_size` | 字号 8–48 DIP，默认沿用构件字号 |

这三项可分别在容器上设置，子项只覆盖自己指定的选项。按钮、链接和选项保留点击行为，编辑中的输入框自行处理选区，凭据不能复制或剪切。

```lua
local f, p = require "island.forms", island.prefs
local guide = p.markdown {
  text = [[### 开始专注

每轮专注 **25 分钟**，然后休息 *5 分钟*。

- 按 `Ctrl + Alt + F` 开始计时
- 点击计时器可以暂停或继续]],
  font = "Microsoft YaHei UI",
  font_size = 16,
}
island.preferences { mount = f.page { tabs = {
  { id = "guide", title = "使用说明", children = {
    guide,
    p.card { title = "配置示例", selectable = false, children = {
      p.text { value = "focus_minutes = 25", font = "monospace", selectable = true },
    } },
    p.key_value { label = "计划 ID", value = "focus-001", font = "Consolas" },
  } },
} } }
```

`p.text { value = "…" }` 省略 `on_change` 时只显示原文，可选 `label`。`p.markdown { text = "…" }` 显示排版后的文字，正文默认 14 DIP，标题随正文缩放，行内代码和代码块自动使用等宽字体。两者接收不含 NUL 的 UTF-8 字符串，Markdown 语法树深度最多 16 层。

支持标题、强调、列表、引用、代码块和表格。HTML 按文字显示，链接只显示文字，图片不加载。可点击的外链和图片分别用 `p.link` 和 `p.image`。

## 输入

一般输入传 `value, label?, on_change`。托管项直接用 `p.setting { key = "low" }` 或 `p.settings_section { keys = {"low", "critical"}, title = "阈值" }`，省略 `keys` 显示全部托管项。

| 构件 | 值和其他选项 |
| --- | --- |
| `toggle`, `tags`, `color` | 布尔值、数组、颜色。颜色可附 `presets` |
| `slider`, `number` | 数字，可附 `min, max, step, unit`。运行期滑块可省边界 |
| `range_pair` | 用 `low, high` 代替 `value`，两项必填且 `low <= high`。可附数值选项和 `on_reset` |
| `select`, `search_select`, `multiselect` | `options = {{ value = "id", label = "名称" }}`。值为唯一字符串或整数。后两者默认本地搜索，可用 `searchable` 调整 |
| `text`, `textarea` | 字符串，可附 `placeholder`。前者可带 `validation_error`，按 Enter 或失焦提交；后者 Enter 换行，失焦提交 |
| `time_picker`, `file_picker` | 可附 `placeholder`。时间为 24 小时制 `HH:MM` 或空串；文件选择器默认选择单个文件并返回路径，`directory = true` 时改为选择单个文件夹，取消不回调 |
| `secret` | `label, has_value, masked_hint?, placeholder?, on_change, on_clear`。不回显明文 |

做搜索栏时，将 `p.text` 和 `p.action` 直接放在 `p.filter_bar` 的 `children` 中。横排的 `filter_bar` 和 `stack` 直接显示单行输入框，`label` 用作读屏名称，`placeholder` 提示输入内容。包在 `p.row` 里的文本仍需展开编辑。

搜索单选未选时省略 `value`。多选传无重复项的数组，筛选批量操作保留未匹配项，按选项顺序回传。

文件选择器用稳定的容器和字段 `id`、命名 `on_change` 跨失焦重建接收结果。若字段曾隐藏、禁用、切换草稿或路径被外部更改，旧选择失效。确认上一次选择的路径不算外部更改。

## 动作和列表

| 构件 | 参数 |
| --- | --- |
| `action` | `label, on_click, icon?, style?, loading?, disabled?`。样式选 `primary`、`secondary`、`subtle` 或 `destructive` |
| `link` | `label, url`，只接受不含凭据的 HTTPS 地址 |
| `action_group`, `menu` | `actions`，菜单另传 `label` |
| `confirm`, `dialog` | `label, title, message`。前者加 `on_click`，后者加 `actions`。宿主提供取消 |
| `collection`, `list` | `items, empty?, reorderable?, on_reorder?`。`reorderable = true` 时必填 `on_reorder` |
| `entity_item` | `id, title`。可加 `icon, subtitle, badges, meter, status_tone, enabled, on_toggle, on_edit, on_delete, quick_actions` |
| `template_picker` | `items = {{ id, title, description?, icon? }}, on_select` |

## 数据和反馈

`tone` 取 `neutral`、`accent`、`positive`、`warning` 或 `destructive`。

| 构件 | 参数 |
| --- | --- |
| `key_value`, `table` | 键值行传 `label, value, icon?`。表格用 `columns` 字符串数组和 `rows` 二维字符串数组，每行须与列数一致 |
| `metric`, `summary_strip` | 单项传 `label, value, sub?, tone?, icon?`。指标带用 `items` 放一项或多项 |
| `meter`, `progress` | `value, max?, text?, sub?, tone?, markers?` |
| `badge`, `status` | `text, tone?, icon?` |
| `callout`, `loading`, `error` | `title, message?, action?`。反馈条可设 `tone`；加载可省标题；错误使用危险色 |
| `sparkline`, `line_chart`, `bar_chart` | `label, values, labels?, unit?, tone?`。读数为有限数字，可为负；横轴标签数与取样数相等，柱形从零开始 |
| `island_preview` | `view, accent?`，展示[真实业务预览](../publication.md) |
| `image`, `avatar`, `qrcode` | 图片和头像传 `bytes`，二维码传 `value`（非空 UTF-8，容量取决于编码内容）。均可附 `alt` |

`alt` 是可选的读屏名称，建议描述用途，如“扫码登录”。省略或留空时分别读作“图片”“头像”“二维码”。

图片沿用[共享解码器的单图限制](../views/content.md)，按显示尺寸等比缩小，各子页和草稿不共用像素配额。整份快照仍需装入进程间管道；若内容过大，窗口会显示提示，下一次提交较小的页面即可恢复。

[插件偏好](index.md) · [自定义页面](session.md)
