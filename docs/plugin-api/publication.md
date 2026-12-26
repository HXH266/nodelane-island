# 发布与预览

持续状态用 Activity，一次提醒用 Alert，短时交互用 [Transient](#transient)。以下示例使用[配额插件的 Header](header.md)，用这段代码替换它的 Lua 正文。

## Activity

在 Header 中声明 `@min_host 0.4.2`。将「剩余配额」渠道设为按需，下面的示例会在配额降至预警阈值时自动显示，默认出现在 Dock。

```lua
local ui = island.ui
local function view(s)
  local value = ui.text(s.pct .. "%", { key = "pct", transition = "numeric" })
  local icon = ui.symbol("Download", { key = "icon" })
  return {
    active = s.pct <= island.settings.low,
    compact = { leading = icon, trailing = value },
    minimal = icon,
    expanded = { size = "s", leading = icon, center = ui.text("配额"), trailing = value },
  }
end
local act = island.activity {
  id = "main", channel = "level", priority = 50,
  state = { pct = 80 }, view = view,
}
act:set { pct = 19 }
```

- `id` 在插件内唯一，默认 `main`，不能使用保留前缀 `\0island/transient/`（`\0` 是 NUL）。`channel` 默认 `default`。`priority` 默认为 50，限制到 0–100，用户可覆盖。超过精简触发长度时，宿主优先将低优先级 Activity 收窄为 Minimal。未提供 `minimal` 时跳过密度精简，空间不足时仍可折叠。
- 宿主自动提供「展开或收起」[快捷命令](commands.md)。同一活动保持稳定的 `id`，以便结束再发布、换布局或重载后沿用用户绑定。
- [侧边竖排](views/index.md#侧边竖排)使用 `compact.vertical`，无可见内容时依次回退到 `minimal` 和插件图标。鼠标在精简单元上停稳后向内显示横向 Compact，报告 `compact`；开启「鼠标停留时展开」后直接进入 Expanded。插件仍只处理三种呈现。
- 三种发布和预览均可用 `accent` 指定强调色，如 `"#0A84FF"`。宿主 0.4.15 起也可传[颜色引用](views/index.md#颜色与局部底面)，例如 `accent = ui.color.adaptive(cover:accent())`，或用栈的 `tint` 只改变局部强调色。
- `@min_host 0.4.13` 起，Activity 可用 `expanded.size = { tier = "l", w = 560, h = 320 }` [自定义展开体尺寸](views/index.md#自定义展开体尺寸)。
- 读 `act.state` 获取当前状态。`act:set(patch)` 浅合并后重新求值 `view`；`act:finish()` 结束 Activity。
- 在内容或活跃状态变化时更新。`view` 在插件线程根据状态构建[不可变快照](views/index.md)，不做阻塞操作。
- `active` 是 Activity 的 `view(state)` 返回表中的可选布尔值，每次省略均为 `false`。宿主不读取 `state` 中的同名字段。类型错误时更新失败，保留原状态、快照和动作。
- `on_demand` 下，`active = true` 自动参与 Dock 排序，不会自动展开，也不随临时单元归还。转为 `false` 后恢复按需唤出；若用户正展开该项，先保留为临时单元，按[原规则归还](../design/visual-and-motion.md#31-dock-按需唤出与更多)。`always`、`off`、Hidden 和已脱离的位置仍优先。
- `island.on("presentation", function(id, p) ... end)` 在呈现改变时收到 `compact`、`minimal`、`expanded` 或 `nil`（不可见）。同一批输入中收起又重开，最终呈现未变时，可能收不到中间的 `compact`。该事件不能证明某一版内容已绘制到屏幕。不同胶囊内的 Activity 可同时为 `expanded`，请按 `id` 记录。各胶囊的[更多](../design/visual-and-motion.md#31-dock-按需唤出与更多)中可见的行也会收到 `compact`。热重载接管时新代会收到当前呈现。

### 展开已有活动

声明 `@min_host 0.4.13`，保留 `@api 1`。在岛上控件操作、提醒 `on_click` 或快捷命令的同步回调中调用 `island.expand(act)`，原地展开本插件正在发布的 Activity，已展开时保持展开。先给出可读的首帧，网络回调只更新内容。

从列表进入编辑页时，在按钮回调中先调用 `act:set(state)` 发布编辑页，再调用 `island.expand(act)`。已展开的活动也可以让当前页声明 `autofocus = true` 的编辑框获得一次焦点。普通刷新不会借用焦点，已有编辑也不会重置。

```lua
local function read()
  act:set { page = "detail" }
  island.expand(act)
end
-- 提醒本体用 on_click = read，行按钮用 ui.button(child, read)。
```

与 `ctx:expand`、直接展开临时岛共用一次机会。重复请求、传入失效句柄或在计时器、HTTP、`on_end` 等回调中调用会报错。回调报错、目标结束或被同 ID 替换、用户已执行其他操作时取消请求。显示仍遵守渠道、隐藏和强提醒规则。

### 活动进行时保持显示

宿主 0.4.14 起，Activity 的 `view(state)` 可返回布尔字段 `prevent_auto_hide`。下面的播控在收到播放状态事件后调用 `act:set { playing = playing }`。即使 `presentation` 为 `nil`，也要继续接收播放状态，才能从小黑条恢复。

```lua
local ui = island.ui
local act = island.activity {
  id = "playback",
  state = { playing = false },
  view = function(s)
    local label = s.playing and "正在播放" or "已暂停"
    return {
      prevent_auto_hide = s.playing,
      compact = { trailing = ui.text(label) },
      expanded = { size = "s", center = ui.text(label) },
    }
  end,
}
```

每次求值省略该字段等同于 `false`，类型错误会保留原快照。它和 `active` 相互独立，不会让按需项自动占位，也不会展开、调高优先级或唤出已关闭的渠道。旧宿主会忽略这个字段。

开启「自动隐藏停靠区」及「活动进行时保持显示」后，普通布局中的 Compact、Minimal 单元可以让所在胶囊恢复并保持显示。只在「更多」中的项不生效。最后一项解除请求或退出后，若指针在外且没有其他交互，按用户设置重新计时。全屏隐藏、手动暂停和适用的最大化隐藏优先。

## Alert

```lua
local function warning(pct)
  local text = island.ui.text("配额不足 " .. pct .. "%")
  return { compact = { leading = text }, expanded = { size = "s", center = text } }
end
local a = island.alert { id = "low", channel = "low", view = warning(20) }
a:update { view = warning(10) }
```

`view` 可传表或返回表的函数。发布、更新和预览都必须同时提供有内容的 Compact 和 Expanded，用户可以更改打扰等级。空字符串、空容器、空白占位和无绘制指令的画布不算内容。[全幅背景](views/canvas.md#全幅背景)和[主体背景](views/canvas.md#主体背景)仅作装饰，不计入内容。

`id` 默认自动生成。同 ID 原地更新。`a:update` 只改提供的字段，其中 `view` 整份替换。更新失败保留原快照；按钮与 `on_end` 以最新有效快照为准。`a:dismiss()` 主动撤回。

`@min_host 0.4.2` 起，可在 `island.alert` 顶层传 `on_click = function() ... end`。点击整条提醒，或聚焦提醒本体后按 Enter / 空格，会执行一次主操作，随后回传 `on_end("user")`。点击子控件、点外部、按 Esc 或超时不会执行主操作。无需另放按钮。见[原通知点击](notifications.md#点击原通知min_host-042)。

同一插件的所有提醒（含试发）跟随该插件的活动，与提醒 `id` 和渠道名无关。多个脱离活动按[有效优先级和首次发布时间](../adr/0008-display-model-channels-attached-expansion.md#channel)选取，无可用脱离活动时归 Dock。

### 打扰等级

`channel` 默认 `alert`，单次调用不能改等级。每条常驻胶囊独立排队、抢占和计时。`duration` 指定 banner 或 prominent 的停留秒数，`ttl` 指定 banner 的排队期限（秒）。

| 等级 | 显示与计时 |
| --- | --- |
| `peek` | Compact，固定 1.5 秒。本组展开位已占用时抑制。同渠道的新提示替换旧提示，其他渠道排队 |
| `banner` | Expanded，默认停留 3 秒，仅悬停的横幅暂停，移出后至少保留 450 ms。`ttl` 默认 10 秒，从首次入队起算 |
| `prominent` | 强制 Expanded-XL，最长 30 秒。只抢占本组用户展开和 banner，后者带剩余时长回队。用户开启 `break_fullscreen` 后，只有获准的强提醒及其锚点能穿透全屏隐藏，不能穿透暂停 |

同渠道、同等级更新仅重置正在显示的 `peek` 的停留时间。点击岛外或操作其他窗口不关闭提醒，也不触发 `on_end("user")`。

`on_end(reason)` 接收 `timeout`（停留到期）、`user`（用户处理）、`preempted`（同渠道其他 peek 替换）、`suppressed`（渠道关闭、隐藏或无法显示 peek）或 `expired`（排队过期）。主动撤回和卸载不回传。

### 响铃时机

声音由 [Alert 渠道](header.md#提醒声音)决定。每条提醒只在首显时请求响铃，默认只响一次。排队、过期或被抑制的提醒不响；更新内容、换组或抢占后恢复均不重复触发。强提醒获准全屏穿透时仍遵循声音设置。

首显以成功提交的桌面帧为准，只计本条提醒已就绪且可见的图元。使用[异形轮廓](theme-shape.md)时，宿主按所属胶囊或展开体的实际轮廓与裁剪后的图元范围求交。含空格的普通单行文字会复核非空白字格；缺少精确字格或图元复杂时按范围判断，不逐像素检查。偏好卡预览不计首显，完全被裁掉的提醒仍按原规则超时。

渠道声明 `loop = true` 时，宿主循环播放同一段声音，不延长提醒的停留时间。提醒结束、撤回、被抢占、切换渠道或插件卸载时停播；暂停、熄屏或静音也会停止循环。恢复时不补播。偏好卡内预览静音，「试发」走真实仲裁，「试听」只播放一次。

宿主同一时间只播一个声音，普通提醒至少间隔 1 秒。强提醒可打断普通提醒。跳过的声音不补播。订阅 Windows 通知本身不会触发响铃。

## Transient

`island.transient` 返回一次发布的句柄。默认在指针旁显示胶囊，点按后原地展开。也可在用户操作中直接展开，省去胶囊。锚点、初始形态和展开布局可独立选择。

指针旁胶囊要求 `@min_host 0.2.0`，全幅画布背景和滚动正文要求 `0.3.0`。使用[主体背景](views/canvas.md#主体背景)、`anchor`、`initial`、`expanded.root`、单根 View 的尺寸表或 `on_layout` 时保留 `@api 1`，声明 `@min_host 0.4.10`。

```lua
local function detail(text)
  return {
    compact = { leading = ui.text("查配额") },
    expanded = { size = "s", center = ui.text(text) },
  }
end
local t
t = island.transient {
  channel = "level",
  view = detail("正在读取…"),
  on_expand = function()
    t:update { view = detail("剩余配额 " .. act.state.pct .. "%") }
  end,
}
```

### 首发与定位

`initial` 默认 `"compact"`，`view.compact` 至少填 `leading` 或 `trailing`，整条胶囊用于展开，不能绑定动作。`initial = "expanded"` 可省略 Compact，直接显示 `view.expanded`。只允许在岛上控件操作、提醒激活或[快捷命令](commands.md#请求展开)的同步回调中请求一次。先提供可显示的首帧，再异步取数。回调内的更新合入首帧。回调失败、返回前撤回或来源句柄被替换时取消请求。

宿主只接受最近一次操作的直达请求。切换前台、收到关闭操作或后续操作时，迟到的请求失效。没有可关闭的交互时，宿主不会为等待回调而接管其他窗口的 Esc 或外按。新窗口首帧绘制成功后才替换旧临时岛；请求被拒绝或建窗失败时，原界面和句柄仍可用。

| `anchor` | 宿主如何定位 |
| --- | --- |
| `"pointer"`（默认） | 指针所在屏，靠近指针。快捷命令直接展开时取按键位置；胶囊和其他发布取宿主收到首帧时的位置 |
| `"dock"` | 当前 Dock 的外缘 |
| 本插件的 Activity 句柄 | 对准该单元。按需和折叠单元先唤出，已脱离的单元保留原屏。来源必须在发布且允许显示；`act:set` 保留锚点，结束或同 ID 重发使旧锚点失效 |
| `"work_area"` | 指针所在屏的工作区居中，采样时机同 `"pointer"` |
| `{align_x, align_y, pivot_x, pivot_y}` | 同一工作区内定位。至少指定一个具名字段，均为 `0–1` 的比例，`0` 表示左或上，`1` 表示右或下 |
| `{x, y, w, h}` | 具名整数，虚拟桌面物理像素。左上角可为负，宽高须为正。取相交面积最大的屏，矩形完全离屏时抑制 |

`align_x`、`align_y` 选工作区扣除四边各 8 DIP 后的定位点，默认各为 `0.5`。`pivot_x`、`pivot_y` 选窗口自身与该点重合的支点，省略时各自跟随同轴 `align`，等价于原来的剩余空间对齐。尺寸变化时支点保持原位，两个轴可独立设置。例如：

```lua
anchor = { align_y = 0.24, pivot_y = 0 } -- 上沿固定在工作区的 24% 处，向下伸缩
anchor = { align_y = 0.8, pivot_y = 1 }  -- 固定下沿，向上伸缩
anchor = { pivot_x = 0 }                 -- 左沿固定在工作区中线，向右伸缩
```

宿主固定首发锚点，移动指针或更新内容不会换屏。同时最多显示一个临时岛。胶囊不占展开位；点按或直接展开时，`anchor = act` 使用该 Activity 所在胶囊的展开位，其他锚点使用 Dock 的展开位。其他组的强提醒不会抢占它。

`channel` 采用 Activity 渠道，默认 `default`；`always` 和 `on_demand` 允许显示，`off` 抑制。遵循[打扰限制](../design/visual-and-motion.md#32-临时岛)，默认不激活窗口，不进入键盘导航。临时岛不占常驻单元，不写 Placement，不触发自身的 `presentation`。预览仍按 Activity 返回视图。

### 展开布局

`view.expanded` 必须有内容，两种布局任选其一：

- **分栏**：沿用 `size = "s" | "m" | "l" | "xl"`、四个 [Slot](views/index.md#呈现与-slot) 和可选[全幅背景](views/canvas.md#全幅背景)。M / L / XL 可指定[顶行高度](views/index.md#展开体顶行高度)。`@min_host 0.4.13` 起可用[分栏尺寸表](views/index.md#自定义展开体尺寸)覆盖宽高。首发指定 `h` 时，指针或矩形旁的胶囊和展开体都选上下空间较大的一侧。更新时省略 `h` 会恢复档位高度，保留展开方向。
- **单根 View**：`root` 独占展开体，与 `header_height`、`leading`、`center`、`trailing`、`bottom`、`expanded.background` 互斥。收起胶囊仍可使用顶层 `background`。可用栈组合控件和画布，按需给根加 `padding`，给圆角留出空间。`size` 省略或使用下表，控件默认度量沿用 XL。

| `expanded.size` 字段 | 含义 |
| --- | --- |
| `w`、`h` | 每轴独立：正数 DIP、`"fit"`（默认，按内容，没有自然尺寸时用满）、`"fill"`（用满）或大于 0 且不超过 100 的百分比字符串，如 `"75%"` |
| `min_w`、`max_w`、`min_h`、`max_h` | 可选的有限 DIP 数。下限非负且不大于上限，上限至少 34。宿主先定宽、重排换行、再定高。每轴至少 34 DIP；实际可用空间更小时以空间为准 |

百分比、`"fill"` 和 `on_layout` 使用同一份可用宽高。指定工作区支点时，取保持支点不动且两侧都不越界的最大尺寸。例如上例第一种定位最多可用余下 `76%` 的高度。若连 34 DIP 也放不下，优先向工作区内避让。需要用满整个工作区时使用 `"work_area"` 或只指定 `align`。

其他锚点按工作区边距、锚点及净距扣除空间。指针或外部矩形上下均放不下胶囊时才允许覆盖锚点。`"fit"` 下，滑块、进度条等弹性布局使用可用宽度，可用 `max_w` 限制。

`size` 控制外形，View 的 `frame` 控制其在内部的排版。[手排分页器或短列表](views/navigation.md)和[滚动正文](views/content.md#滚动正文)可直接作为根；分页器与滚动正文互斥。[网格分页](views/navigation.md#网格分页)仅限 M / L / XL 分栏的 `expanded.bottom`。滚动正文会自动避开圆角，已有内边距计入避让距离。试验版还允许在单根布局中放一个[单行编辑框](views/content.md#临时岛单行输入试验)。

### 更新与关闭

- `on_layout({w, h})` 异步报告可用宽高（DIP），不是实际展开尺寸。首次定位时先于 `on_expand` 通知，之后仅在可用宽高变化时通知，积压时只保留最新值。可据此在单列与分栏间切换。内容更新和动画不会逐帧触发它。
- `on_expand()` 在点按或直接展开时最多调用一次。可在这里发起异步请求。关闭会取消尚未处理的布局和展开通知，优先于积压的控件操作及异步结果送达。
- `t:update { view = ... }` 整份替换视图，可改布局与尺寸；校验失败保留原快照。渠道、强调色、锚点、初始形态和回调只在首发指定。每次发布使用独立的局部句柄，关闭后的更新无效。
- 点外部、按 Esc、切换前台、来源结束、触发屏移除或被抢占、抑制时，宿主调用一次可选的 `on_end()`。`t:dismiss()`、同插件成功替换和卸载均不触发它，这些路径需自行取消请求。

## 预览

在入口顶层用 `island.preview(fn)` 注册，或把 `fn` 交给 `island.preferences` 的 `preview` 字段。下面复用前两个示例的构建函数：

```lua
island.preview(function(request)
  if request.kind == "activity" and request.channel == "level" then
    return { view = view(act.state) }
  elseif request.kind == "alert" and request.channel == "low" then
    return { view = warning(island.settings.low) }
  end
end)
```

- 请求含 `kind`、`channel`，Alert 另含 `level`。返回 `{view = ..., accent = ...}`，`accent` 可省略；未实现返回 `nil`。
- 从入队起限时 **300 ms**。预览可能早于偏好页挂载。只用当前状态或示例数据，不发请求、不执行动作。
- 切换 Activity 呈现复用快照。自定义展开体按首选宽高排版后等比缩小，预览的排版上限为 `3840 × 2160 DIP`，桌面以实际可用空间为准。切换打扰等级会保存并应用渠道策略、更新预览，不会自动试发。点「试发」才重新请求 Alert 并提交仲裁。
- 未运行、未实现、超时和调用失败分别报告。普通错误只影响本次预览，不触发桌面 Alert，不记录异常原文或堆栈。原生异常停代后按未运行处理。

[API 目录](index.md) · [桌面 View](views/index.md)
