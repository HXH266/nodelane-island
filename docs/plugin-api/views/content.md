# 文字、图标和图像

## 文字

`ui.text(content, opts?)` 接受字符串或 1–64 个连续片段。片段是字符串或 `{ text, color?, highlight?, progress? }`，按原样拼接，空格需自己写。

```lua
local ui = island.ui
local status = ui.text({ "还剩 ", { text = "3 分钟", color = "#FF9F0A", highlight = true } })
local file = ui.text("设计稿 / 冬季作品集 / 海报.pdf", {
  key = "file", style = "title", frame = { w = 168 }, truncate = "middle",
})
```

- `style`：`label`、`title`、`subtitle`、`metric`、`kpi`、`caption`。后三种使用等宽数字。根底面上 `subtitle`、`caption` 分别默认使用次要、三级文字色，其余默认使用主文字色。
- `transition`：默认 `fade` 只绘制新文字，透明度从目标值的 72% 恢复至目标值。`numeric` 仅滚动变化的数位，`none` 直接替换同一节点的文字。保留 Key 可在迁移时平滑调整字号。
- `color`：片段默认继承整段颜色，`highlight` 在可见文字后铺同色浅底。宿主 0.4.15 起也可传[颜色引用](index.md#颜色与局部底面)，如 `{ text = "3 分钟", color = ui.color.warning }`。整段共用一个字号、Key 和 Transition。局部样式使 `numeric` 回退为整段淡入；仅更新颜色或高亮时直接重绘。不要拆分 emoji 或组合字符。
- `lines`：最大行数 1–255，默认 1，受 Slot 和 `frame.h` 限制。Compact 和 Minimal 始终单行。
- `truncate`：单行省略位置 `tail`（默认）、`head` 或 `middle`。多行或含换行符时只在尾部省略。省略号沿用整段颜色、不高亮，放不下则留空。

每秒变化的读数可用 `ui.text(rate .. " MB/s", { key = "rate", style = "metric", transition = "none" })`。保留 Key；换 Key 是移除和新增。`none` 只控制当前节点的内容更新，不关闭展开、迁移或翻页。[采样图](progress.md#采样图)和[画布](canvas.md)可分别设置直切。

## 单行滚动

宿主 0.4.7 起，`ui.text` 可为没有换行符的单行文字设置 `scroll`，与 `transition = "numeric"` 互斥。只有全文超过实际内容宽度时才滚动，不改变字号、布局或命中范围。预览和降低动态效果时按 `truncate` 省略。

```lua
local file = island.ui.text("设计稿 / 冬季作品集 / 海报.pdf", {
    key = "file", frame = { max_w = 112 }, truncate = "middle",
    scroll = { mode = "bounce", speed = 32, delay_ms = 800, end_delay_ms = 800 },
})
```

| 自主滚动选项 | 规则 |
| --- | --- |
| `mode` | `once`（默认）滚到末尾停止；`loop` 首尾相接；`bounce` 往返 |
| `speed` / `duration_ms` | 正数 DIP/s（默认 `32`）或单程移动的正整数毫秒数，不计停留，二选一 |
| `delay_ms` | 每次到达开头时的停留，默认 `0` |
| `end_delay_ms` | 仅 `bounce`，末尾停留，默认 `0` |
| `gap` | 仅 `loop`，两份全文之间的非负间距，默认 `24 DIP` |

毫秒参数为 `0..4294967295` 的整数；`duration_ms` 不能为零。

自主滚动只累计可见时间。重复提交同一 Key、文字和滚动配置不重启，换字从头开始。需精确定位时，改用 `scroll = { progress = p }`，不与自主滚动参数混用。`p` 可以是 `0..1` 的数字或[进度绑定](progress.md#时钟快照与进度绑定)，`0` 对齐开头，`1` 对齐结尾。需要首尾停留时缩短绑定区间，保证结束时刻仍大于开始时刻。

## 片段着色

宿主 0.4.7 起，可给每个片段单独设置 `progress`。`reveal = "sweep"`（默认）按比例填色，`"step"` 在进度大于零时为整段填色。填充色 `fill_color` 默认使用当前强调色；没有进度的片段保留原样。片段仍共用排版，可同时设置单行滚动。

```lua
local clock = island.clock { position_ms = 0 }
local steps = island.ui.text({
    { text = "准备 ", progress = 1 },
    { text = "伸展 ", progress = clock:progress(0, 5000) },
    { text = "放松", progress = clock:progress(5000, 8000) },
}, { key = "steps", color = "#888888", fill_color = "#65EFC9", reveal = "sweep" })
```

## 滚动正文

声明 `@min_host 0.3.0` 后，将 `ui.scroll_text(text, opts)` 直接放在 Activity 或 Transient 的 M、L 或 XL `expanded.bottom`。只有正文滚动，顶行保持固定。支持[单根 View](../publication.md#展开布局)的宿主也可将它直接放在临时岛的 `expanded.root`，此时整块内容可滚动。

```lua
local ui = island.ui
local log = ("观测点已记录，等待校准。\n"):rep(30)
local expanded = { size = "l", center = ui.text("观测记录"), bottom = ui.scroll_text(log, { key = "log" }) }
```

- `text` 是只读 UTF-8 纯文本，保留换行并自动折行。支持[通用选项](index.md#栈布局)、`style`（默认 `label`）和 `color`，不支持片段、`lines`、`truncate` 或 `transition`。禁止嵌套、用于 Alert 或与 [`ui.pager`](navigation.md#分页) 共用展开体。
- 每篇文档须有独立的字符串 `key`，在 Expanded 的内容 Slot 中唯一，不能留空、全为空白或含 NUL。当前和上一份文档分别保留阅读位置，追加文字不自动跳到末尾。收起后重置，预览从头显示。
- 未读段落按需排版，滚动条长度可能随实际行数调整。首次跳到无换行超长段落的深处时，宿主会分批完成排版。
- 正文可上下拖动，滚轮每格移动三行，到首尾不切岛。Activity 键盘导航时 `↑` / `↓` 逐行，聚焦滑块时优先调值。`PageUp` / `PageDown` 每次一屏并保留一行，最少移动一行。临时岛不抢焦点。

## 正文编辑框

声明 `@min_host 0.4.7` 后，将 `ui.text_editor(text, opts)` 直接放在 Activity 的 M、L 或 XL `expanded.bottom`，与分页器互斥。下面的便签在插件本次运行期间保留正文：

```lua
local ui, note = island.ui
note = island.activity {
    id = "note",
    state = { text = "" },
    view = function(s)
        return {
            compact = { leading = ui.symbol("Edit") },
            expanded = {
                size = "l",
                center = ui.text("便签"),
                bottom = ui.text_editor(s.text, {
                    key = "body",
                    placeholder = "点击这里，写点什么…",
                    on_commit = function(text) note:set { text = text } end,
                }),
            },
        }
    end,
}
```

点击正文或用键盘聚焦后按 `Enter` / `Space` 原地编辑，移出时保持展开。输入法组词时由输入法优先处理按键。插件负责用新快照确认内容并持久化。

### 编辑选项

`text` 是不含 NUL 的 UTF-8 纯文本。多行正文中的 CRLF、CR、LF 和其他硬换行（含 U+2028、U+2029）统一为 LF。支持[通用布局选项](index.md#栈布局)，另有：

| 选项 | 规则 |
| --- | --- |
| `key` | 必填，遵循[滚动正文](#滚动正文)的唯一性要求。同一 Activity 用 `set` 连续刷新同一 Key 时保留草稿、撤销栈和选区。切换文档须换 Key。 |
| `placeholder` | 阅读态的空正文提示，默认「点击输入…」，不能全为空白或含 NUL，不写入正文。 |
| `multiline` | 默认 `true`。`false` 使用单行编辑框，输入时水平滚动；正文与提示不能含换行。切换单行与多行在下次进入编辑时生效。 |
| `enter_behavior` | 多行默认 `"newline"`；设为 `"submit"` 后 `Enter` 确认、`Shift+Enter` 换行。单行仅支持 `"submit"`，可省略。`Ctrl+Enter` 始终确认。 |
| `max_length` | 整数 1–32,767，默认 32,767，按 Windows UTF-16 单元计。换行占 CRLF 两个单元，替换选区后空间不足时按回车换行无效。粘贴后若有单个换行符无法补成 CRLF，会用空格保留分隔。传入正文超限会报错。编辑时调低上限不会截断已有草稿。 |
| `readonly` | 默认 `false`。只读时可以聚焦、移动光标、选择和复制，不接受修改。 |
| `autofocus` | 默认 `false`。设为 `true` 后，用户单击、键盘展开或在操作回调中显式展开 Activity 时自动聚焦一次。悬停展开、预览和刷新不抢焦点。 |
| `style`、`font`、`font_size`、`color` | `style` 沿用 `ui.text` 的字号角色，默认 `subtitle`。可用本机字族名（最多 31 个 UTF-16 单元）和 8–48 DIP 的字号覆盖。正文默认使用主文字色，可传颜色字符串或[颜色引用](index.md#颜色与局部底面)。 |
| `selection` | `{ start = 0, length = 0 }`，两项均为 0–32,767 的整数，省略 `length` 表示光标。进入编辑时优先于点击位置；在新快照中改变选区值可再次定位，越界截到文末。 |

选区按 **从 0 开始的 Unicode 标量** 计数，和 `max_length` 的单位不同。`"😀\n甲"` 中的 `甲` 对应 `{ start = 2, length = 1 }`。组合字符可占多个位置。未指定 `selection` 时点击按字形定位，键盘激活和自动聚焦定位到末尾。

### 编辑事件

所有回调均为 `function(text, selection)`，参数是该次事件的完整正文和选区。只需文字时可省略第二个形参。以下是 Activity 的规则；[临时岛](#临时岛单行输入试验)的确认和关闭规则不同。可编辑时至少提供 `on_change`、`on_commit`、`on_submit`、`on_blur` 之一；只读时均可省略。

| 回调 | 触发条件 |
| --- | --- |
| `on_focus` | 取得原生焦点，初始选区已就位。 |
| `on_change` | 草稿变化，包括粘贴、删除、撤销和输入法上屏。适合做预览；不要把它当成不可撤销的保存。 |
| `on_selection_change` | 光标或选区改变，包括只移动光标。 |
| `on_previous`、`on_next`（试验） | 仅 `multiline = false`。分别订阅无修饰键的 `↑`、`↓`，组词期间留给输入法。若严重积压导致无法接收方向键，宿主会取消同一草稿的下一次确认，避免执行错误选项。 |
| `on_commit` | 结束时正文不同于入场值，且没有取消。 |
| `on_submit` | `Ctrl+Enter` 或配置为确认的 `Enter`。在 `on_commit` 之后调用，正文未变也通知。确认会结束编辑、提交改动并归还焦点。宿主 0.4.16 起，若 Activity 编辑框订阅了 `on_submit`，宿主保留本组的用户展开，方便插件切回列表或显示下一个字段。移出、岛外按下等仍按原规则处理。未订阅时，确认仍结束导航并收起本组的用户展开。 |
| `on_cancel` | **声明后才会使 `Esc` 放弃草稿**，传入入场正文和初始选区，跳过 `on_commit`、`on_submit`。若已在 `on_change` 更新插件状态，可在这里恢复。 |
| `on_blur` | 结束编辑的最后一条通知。取消时传入恢复后的值。 |

`Tab`、失焦和未声明 `on_cancel` 时的 `Esc` 都会提交改动，但不触发 `on_submit`。插件按钮（如「完成」）引起的提交先于按钮回调。在 `on_commit` 中将 `opacity` 设为 0 时，只要保留同一文档和回调，后续确认和失焦通知仍会送达。回调不授予打开偏好或激活通知的权限。

同一文档相邻的同类草稿、选区或提交快照可合并，不能依赖回调逐键计数。严重积压时优先保留草稿、提交、确认、取消和失焦各自的最新值，保留确认所需的提交，撤销依赖被覆盖版本的待处理操作。切换 Key、撤回和换代后不再交付旧事件，即使使用原 ID 和 Key 重建也不会继承旧草稿。重载宽限期内旧快照只读。

快速重开可能早于上次提交的快照，`on_focus` 收到的是屏幕上那一版正文。同 Key 的新快照不会替换已经开始编辑的内容。覆盖记录或发送前，请核对这次入场值与插件保存的版本；严重积压时聚焦通知可能缺失。无法确认修改起点时，可将改动另存，或暂停发送并提示用户核对。未改动也能触发 `on_submit`，此时没有新的 `on_commit`。

### 单行标题示例

点击展开后自动选中标题。输入时更新光标读数，按 `Enter` 确认或按 `Esc` 恢复。`selection` 只在入场时选中全文，更新读数时不会拉回光标。

```lua
local ui, title = island.ui
title = island.activity {
    id = "title",
    state = { text = "周六去图书馆", status = "修改标题" },
    view = function(s)
        return {
            compact = { leading = ui.symbol("Edit") },
            expanded = {
                size = "m",
                center = ui.text(s.status),
                bottom = ui.text_editor(s.text, {
                    key = "title", multiline = false, max_length = 64,
                    autofocus = true, selection = { start = 0, length = 64 },
                    style = "title", font = "Microsoft YaHei UI", font_size = 18,
                    color = "#76E5C4",
                    on_focus = function() title:set { status = "修改标题" } end,
                    on_change = function(_, sel)
                        title:set { status = "光标位置 " .. sel.start }
                    end,
                    on_commit = function(text) title:set { text = text } end,
                    on_submit = function() title:set { status = "已确认" } end,
                    on_cancel = function(text) title:set { text = text, status = "已取消" } end,
                }),
            },
        }
    end,
}
```

### 临时岛单行输入试验

仅试验构建支持。`expanded.root` 可直接使用一个 `multiline = false` 的编辑框，或用 `ui.hstack`、`ui.vstack` 嵌套。它分配同排余宽，须使用唯一 `key`。同一次发布的 `update` 保留同 Key 的原生草稿、选区和撤销栈。输入法组词期间，方向键、确认和取消优先交给输入法。

- 点击编辑框可借用焦点。设置 `autofocus = true` 后，用户点开胶囊或授权直接展开时，首帧显示后自动聚焦一次。刷新不重新授权。点击面板内按钮时保留编辑。
- 可编辑时至少订阅 `on_change` 或 `on_submit`。可用 `on_focus`、`on_selection_change`、`on_previous`、`on_next`。订阅 `on_submit` 后，Enter 将完整草稿交给插件，插件可保留面板或调用 `dismiss()`。
- 未订阅确认时按 Enter、按 Esc 或 Tab、实际失焦均关闭。关闭即撤销未处理的编辑事件，不支持 `on_commit`、`on_cancel`、`on_blur`。需要清理时使用[发布句柄的关闭规则](../publication.md#更新与关闭)。

在 Header 的 `==Commands==` 中声明 `toggle = { label = "快速输入" }`，然后注册：

```lua
local ui, panel = island.ui
local function close()
    panel:dismiss()
    panel = nil
end
island.commands {
    toggle = function()
        if panel then return close() end
        panel = island.transient {
            initial = "expanded", anchor = { align_y = 0.24, pivot_y = 0 },
            view = { expanded = {
                size = { w = 480 },
                root = ui.text_editor("", {
                    key = "query", multiline = false, autofocus = true,
                    padding = { x = 24, y = 16 },
                    on_submit = function(text) if text ~= "" then close() end end,
                }),
            } },
            on_end = function() panel = nil end,
        }
    end,
}
```

## 图标

`ui.symbol("Sync", { size = 16, color = "#0A84FF" })` 接受 `IslandSymbolName` 语义名或单个系统图标字形，未知名称报错。与 `@icon`、偏好页共用符号名。优先使用语义名；直接传字形时需确认 Win11 的 Segoe Fluent Icons 和 Win10 的 Segoe MDL2 Assets 均有该码位。

`size` 为正数字号；`badge` 指定底色，封面尺寸、圆角和默认字号随呈现变化。宿主 0.4.15 起可传 `badge = true`，须同时指定 `color`，以其 alpha 的 20% 派生底色。可点击图标放进[按钮](controls.md)，提供读屏名称。

## 图像

```lua
local cover = island.ui.image("lake.jpg", {
  key = "cover", size = 52, fit = "cover",
  fallback = "default.jpg", placeholder = "#FFFFFF1A",
})
```

`ui.image(src, opts?)` 的 `src` 与 `fallback` 接受插件内相对路径、`{ bytes = s }`、`{ hicon = ptr }` 或[图像资源](#图像资源)。构造时在插件线程用 WIC 解码拷贝，返回后即可释放 `HICON`。源未变时可复用 View。

`size` 为正数边长或 `{ w, h }`，默认取封面尺寸；`corner` 指定圆角半径。`fit` 取 `stretch`（默认拉伸）、`cover`（居中裁剪）或 `contain`（居中完整显示）。

宿主 0.4.15 起，`rendering` 默认 `"original"`，保留图像颜色。只有 `"template"` 可指定 `color`，宿主按图像的 alpha 蒙版填色，省略时取当前强调色。例如 `ui.image("pin.png", { size = 16, rendering = "template", color = ui.color.icon })`。请用透明背景图片；完全不透明的图会填成整块颜色。

源未就绪时传 `nil` 和 `placeholder`，就绪后用相同 Key 更新。宿主不轮询。图片和头像的占位色在构造时生成像素，建议使用颜色字符串；需要随主题着色的图标可用模板图像。

读取、解码、图标拷贝失败或预缩放后任一边超过 16384 像素时，尝试一次 `fallback`。仍失败则用 `placeholder`，未提供时抛错。PNG 块截断或缺少完整 `IEND` 视为失败，块内损坏以 WIC 结果为准。参数类型错误直接报错。

## 图像资源

宿主 0.4.7 起，`ui.image_source(src)` 接受与 `ui.image` 相同的非空源，返回不可变资源，加载失败抛错。适合在取得图片时创建一次，在不同尺寸的图像、备用源、头像组和[全幅背景](canvas.md#全幅背景)中复用。文件随后变更不会影响已有资源。

```lua
local ui = island.ui
local scene = ui.image_source("lake.jpg")
local accent = scene:accent { background = "#000000", contrast = 4.5, fallback = "#65EFC9" }
local shade = ui.canvas(1, 1, function(g)
    g:rect(0, 0, 1, 1, { color = "#00000066" })
end)
island.activity {
    accent = accent,
    view = function()
        return {
            compact = { leading = ui.image(scene, { size = 20, fit = "cover" }) },
            expanded = {
                background = ui.zstack {
                    ui.image(scene, { blur = 10, brightness = 0.7, saturation = 0.8 }),
                    shade,
                },
                center = ui.text("湖畔步道"),
            },
        }
    end,
}
```

`image:accent(opts?)` 从原图采样，按覆盖度和饱和度选色。`background` 和 `fallback` 只接受颜色字符串，返回值也是字符串。`background` 默认黑色，半透明色先叠在黑色上；对比度 `contrast` 为 `1..21`，默认 `4.5`。必要时把取样色调亮或调暗。透明图、灰阶图或对比度不可达时原样返回 `fallback`（默认 `#0A84FF`）。宿主 0.4.15 起，上例可用 `accent = ui.color.adaptive(accent)` 让强调色随实际底面调整。

`ui.image` 支持三个非负有限参数：`blur` 为模糊半径（DIP，默认 `0`），`brightness`、`saturation` 为亮度、饱和度倍率（默认 `1`，饱和度 `0` 为灰度）。滤镜按声明尺寸或 Slot 设计尺寸在插件线程计算，不改变原图。相同源、纹理尺寸和效果复用仍存活的结果，过渡时只缩放已处理图像。

编码数据上限为 32 MiB，单张原图最多 16,777,216 像素。同一插件的原图和派生纹理合计最多 256 张、33,554,432 像素。只持有仍需复用的资源，避免在 `view` 内反复读取文件。

## 头像组

`ui.avatar_group(items, opts?)` 从左到右叠放圆形头像。成员为 `{ key?, src?, placeholder?, fallback? }`，源缺失或加载失败时默认填 `#FFFFFF1A`。

`size` 是直径（1–64 DIP，默认 22），`limit` 为显示上限（1–8，默认 4），只读取可见成员。给每位成员独立且稳定的 Key；只有组 Key 时，未命名成员按位置匹配。

[桌面 View](index.md) · [呈现模板](presentation.md)
