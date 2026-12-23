# 分页与短列表

`ui.pager` 各页共用一个 Slot，翻页本身不改变顶行或展开体高度。每页需要不同标题或完全不同的排版时，设 [`header_height = 0`](index.md#展开体顶行高度)，把分页器放在 `bottom`，在每页内排版。

要改变共用顶行的 `header_height` 或整个展开体的 `size`，用 Activity 的 `state` 切换 `view`，或用 [Transient](../publication.md#transient) 的 `update` 替换 `view`。例如将 `page` 初始化为 `1`，在[翻页通知](#翻页通知)中保存新页码，下一份快照用 `header_height = s.page == 1 and 36 or 0`。保持分页器 Key 和 Slot 一致，再给 `ui.pager` 传 `initial_page = s.page`，收起再展开时页码与顶行也会一致。`open_from` 直达不会发通知，需要直达时优先让各页自带标题。

## 分页

每个 Activity 或 Transient 最多一个分页器，直接放在 Expanded 的一个 Slot 根部或用作[临时岛的单根 View](../publication.md#展开布局)。提供 1–8 个有内容的 View。S 没有 `bottom`，Alert 不支持分页。同一展开体中的分页器与[滚动正文](content.md#滚动正文)互斥。

```lua
local ui = island.ui
local bottom = ui.pager {
  key = "transfer",
  ui.progress(0.64, { key = "progress" }),
  ui.text("已下载 64 MB / 100 MB", { key = "summary" }),
}
```

宿主预排所有页，右侧显示页码。仅当前页可交互。翻页不改变 Presentation，默认不调用 Lua。需要从胶囊迁移的元素放在分页器之外；分页内容不迁移。

- 向下滚动或向上拖动进入下一页，反向回上一页，首尾不循环。滑块上起拖始终调值，普通按钮上起拖只翻页。Esc 或失去捕获取消拖动。
- Activity 键盘导航用 PageUp / PageDown，未聚焦滑块时也可用上下键。临时岛不接管键盘，使用滚轮或拖动翻页，按 Esc 会关闭临时岛。
- 页根用独立 `key`，重排时跟随当前 Key，否则按位置。删除当前页后选原位置或末页。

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

## 短列表

`ui.list` 可直接放在 `expanded.bottom`、临时岛的 `expanded.root`，或作为其中分页器的一整页。M 一行，L / XL 和单根 View 一至两行。空列表、超额、嵌套或放错 Slot 会报错。

```lua
local tasks = island.ui.list {
  key = "tasks",
  { key = "read", title = "阅读", icon = "Clock", trailing = "15 分钟" },
  { key = "music", title = "练琴", icon = "Music", trailing = "已完成" },
}
```

列表和每项都要指定 `key`。项从 1 连续排列，Key 在列表内唯一，跨页或重排时跟随对象和操作。

每项必填 `title`，可附 `subtitle`、`icon`、`trailing` 和 `on_click`。文字为非空单行；窄屏优先保留标题。标题和状态用 `fade`，含 ASCII 数字的读数用 `numeric`。

省略回调即只读。整行点击沿用[按钮](controls.md)的键盘操作，按列表和项的 Key 找最新回调。移除或改为只读后旧点击失效。

[桌面 View](index.md)
