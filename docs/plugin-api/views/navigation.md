# 分页与短列表

`ui.pager` 各页共用一个 Slot，翻页本身不改变顶行或展开体高度。每个 Activity 或 Transient 最多一个分页器，不能嵌套，不能与[滚动正文](content.md#滚动正文)或[正文编辑框](content.md#正文编辑框)共用展开体。Alert 不支持分页。

默认[手排整页](#分页)。一组同类项目需要随可用空间改变列数和页数时，选用[网格分页](#网格分页)。

仅当前页可交互。翻页不改变 Presentation，默认不调用 Lua。需要从胶囊迁移的元素放在分页器之外；分页内容不迁移。

- 向下滚动或向上拖动进入下一页，反向回上一页，首尾不循环。滑块上起拖始终调值，普通按钮上起拖只翻页。Esc 或失去捕获取消拖动。
- Activity 键盘导航用 PageUp / PageDown，未聚焦滑块时也可用上下键。临时岛不接管键盘，使用滚轮或拖动翻页，按 Esc 会关闭临时岛。
- 多页时右侧显示页码。分栏布局只把已有的右侧留白补足到 18 DIP，单页不额外留白。如果补足后[网格](#网格分页)的内容宽度为零，宿主保留原有宽度，隐藏页码，仍可翻页。

## 分页

不指定 `grid` 时，直接把 `ui.pager` 放在 Expanded 的一个 Slot 根部或用作[临时岛的单根 View](../publication.md#展开布局)。提供 1–8 个有内容的 View，每个 View 独占一页。S 没有 `bottom`。

```lua
local ui = island.ui
local bottom = ui.pager {
  key = "transfer",
  ui.progress(0.64, { key = "progress" }),
  ui.text("已下载 64 MB / 100 MB", { key = "summary" }),
}
```

宿主预排所有页。页根用独立 `key`，重排时跟随当前 Key，否则按位置。删除当前页后选原位置或末页。

每页需要不同标题或完全不同的排版时，设 [`header_height = 0`](index.md#展开体顶行高度)，把分页器放在 `bottom`，在每页内排版。

要改变共用顶行的 `header_height` 或整个展开体的 `size`，用 Activity 的 `state` 切换 `view`，或用 [Transient](../publication.md#transient) 的 `update` 替换 `view`。例如将 `page` 初始化为 `1`，在[翻页通知](#翻页通知)中保存新页码，下一份快照用 `header_height = s.page == 1 and 36 or 0`。保持分页器 Key 和 Slot 一致，再给 `ui.pager` 传 `initial_page = s.page`，收起再展开时页码与顶行也会一致。`open_from` 直达不会发通知，需要直达时优先让各页自带标题。

自行管理页码时用 `ui.page_indicator(page, count, opts?)`。两项都是整数，`1 ≤ page ≤ count ≤ 8`，单页不占空间。

### 首显页

宿主 0.4.7 起，Activity 和 Transient 可用 `initial_page` 指定首显页。页码从 1 开始，默认 1，必须是 `1` 到实际页数之间的整数。页面按声明顺序排列，例如 `initial_page = 2` 直接显示第二页，向上滚动仍能回到第一页。

收起再展开、更换分页器 Key、换到其他 Slot 或重载时，宿主按最新快照选择首显页。展开动画开始后，同一分页器更新 `initial_page` 只影响下次展开，不打断当前翻页。要恢复上次浏览的页，用 [`on_change`](#翻页通知) 把页码存入 Activity 状态，见[下方示例](#从-compact-直达某一页)。页数可变时，先把保存的页码限制在新范围内。

### 翻页通知

需要知道用户切到哪一页时，在 Header 声明 `@min_host 0.4.4`，保留 `@api 1`。Activity 和 Transient 都可在 `ui.pager` 中提供 `on_change(page, key)`。省略时沿用原行为。

```lua
local bottom = island.ui.pager {
  key = "transfer",
  on_change = function(page, key)
    island.log.debug("切到第 " .. page .. " 页", key)
  end,
  island.ui.text("概览", { key = "summary" }),
  island.ui.text("上传详情", { key = "upload" }),
}
```

- `page` 是切换时的目标页码，从 1 开始。`key` 是该页根节点的稳定 Key，没有时为 `nil`。上例翻到第二页收到 `2, "upload"`。
- 滚轮、键盘或拖动松手确定了不同的目标页时，宿主异步通知插件，无需回写页码。首显（含 `initial_page` 和 `open_from`）、刷新或重排、触边回弹、拖回原页和取消拖动都不触发。
- 同一分页器积压的通知只保留最新一条。宿主按同一代次的最新快照查找回调，移除回调、更换分页器 Key 或移到其他 Slot 后旧通知失效。通知不能用来打开设置或激活系统通知。

### 从 Compact 直达某一页

可选的 `open_from` 将 Compact 图元的显式 Key 映射到页根 Key。两端均为不含 NUL 的非空白字符串。单击或鼠标停留展开时，宿主按实际命中的 Compact 定位，包括侧边竖排、横向读数和更多行。有效映射优先于 `initial_page`；未命中、目标页不存在或键盘展开时使用 `initial_page`（默认第一页）。按钮优先处理点击，拖动仍按原手势处理。

```lua
local ui, act = island.ui
act = island.activity {
  state = { page = 1 },
  view = function(s)
    local icons = ui.hstack { spacing = 8,
      ui.symbol("Download", { key = "receive" }),
      ui.symbol("Upload", { key = "send" }),
    }
    local bottom = ui.pager {
      key = "details", initial_page = s.page,
      open_from = { receive = "download", send = "upload" },
      on_change = function(page) act:set { page = page } end,
      ui.text("概览", { key = "summary" }),
      ui.text("下载详情", { key = "download" }),
      ui.text("上传详情", { key = "upload" }),
    }
    return {
      compact = { leading = icons, trailing = ui.text("传输") },
      expanded = { bottom = bottom },
    }
  end,
}
```

点下载图标直达第 2 页，点上传图标直达第 3 页。点「传输」恢复上次手动翻到的页。图标直达本身不触发 `on_change`，因此不会覆盖保存的页码。

## 网格分页

保留 `@api 1`，声明 `@min_host 0.4.16`。指定 `grid` 时，直接把 `ui.pager` 放在 Activity 或分栏 Transient 的 M / L / XL `expanded.bottom` 根部。S、其他 Slot 和临时岛的 `expanded.root` 不支持网格。

- 从 1 起连续传入 1–32 个有内容的 View，每项占一格，不能用 `ui.list` 作网格项。建议为分页器和各项分别设置稳定的 `key`，非空白且不含 NUL。
- `grid` 只接受 `min_w`、`min_h`、`spacing`。每格的最小宽、高必填，取有限正数 DIP。`spacing` 同时指定行距和列距，取非负有限数 DIP，默认 `0`。
- 网格铺满正文，分页器只接受 `key`、`padding`、`opacity` 三个通用选项。`frame` 可设在项目上。`grid` 与 `initial_page`、`open_from`、`on_change` 互斥。
- 宿主按扣除留白、顶行和行距后的净空间确定列数及每页行数，从左到右排满一行再换行，满页后换页。净空间为正但不足一格时按可用尺寸压缩，至少排一格。主题或可用空间改变时，宿主用原快照重排，焦点跟随项目切到所在页。
- 拖动[滑块](controls.md#开关与滑块)时，若所在网格的列数或每页容量改变，即使页码不变，宿主也会取消本次拖动，恢复快照值，不调用 `on_commit`。继续调值需重新按下。仅格子尺寸变化或手排页重排时，同代同 Key 的滑块按实时轨道续接；滑块移出当前页仍会取消拖动。

把下面的代码保存为[开发目录](../runtime.md#开发目录)下的 `job-picker.lua`。每个[按钮](controls.md#整框按钮)的四角和文字都用于选择同一任务。

```lua
--[[
==IslandPlugin==
@id job-picker
@name 选择任务
@version 0.1.0
@api 1
@min_host 0.4.16
==/IslandPlugin==
]]
local ui, act = island.ui
act = island.activity {
  state = { job = 1 },
  view = function(s)
    local items = { key = "jobs", grid = { min_w = 100, min_h = 56, spacing = 8 } }
    for id = 1, 9 do
      items[id] = ui.button(ui.text("任务 " .. id), function()
        act:set { job = id }
      end, {
        key = "job-" .. id, selected = s.job == id, accessible_name = "选择任务 " .. id,
        coverage = "bounds", frame = { w = "fill", h = 56 },
      })
    end
    return {
      compact = { trailing = ui.text("任务 " .. s.job) },
      expanded = { size = "l", header_height = 0, bottom = ui.pager(items) },
    }
  end,
}
```

在默认 L 档（380 × 204 DIP），正文净宽 340、高 168，每页 3 列 2 行，9 个任务分成 6 + 3。若[主题](../theme-layout.md#分栏展开体)只把 `layout.l.padding_x` 从 20 改为 80，净宽变为 220，每页 2 列 2 行，分成 4 + 4 + 1。此时若焦点在任务 5，就会随它从第一页移到第二页。

## 短列表

`ui.list` 可直接放在 `expanded.bottom`、临时岛的 `expanded.root`，或作为其中手排分页器的一整页。M 一行，L / XL 和单根 View 一至两行。空列表、超额、嵌套或放错 Slot 会报错。

```lua
local tasks = island.ui.list {
  key = "tasks",
  { key = "read", title = "阅读", icon = "Clock", trailing = "15 分钟" },
  { key = "music", title = "练琴", icon = "Music", trailing = "已完成" },
}
```

列表和每项都要指定 `key`。项从 1 连续排列，Key 在列表内唯一，跨页或重排时跟随对象和操作。

每项必填 `title`，可附 `subtitle`、`icon`、`trailing` 和 `on_click`。文字为非空单行；窄屏优先保留标题。标题和状态用 `fade`，含 ASCII 数字的读数用 `numeric`。

省略回调即只读。可点击的行沿用[普通按钮](controls.md#按钮)的命中轮廓和键盘操作，按列表和项的 Key 找最新回调。移除或改为只读后旧点击失效。

[桌面 View](index.md)
