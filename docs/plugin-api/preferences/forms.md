# 表单 SDK

用 `require "island.forms"` 组合偏好页。每次挂载独立管理草稿、查询和任务。

## 编辑一组服务

在 Header 的 `==Settings==` 中加入 `services = { type = "custom", label = "服务", default = [] }`，再注册页面：

```lua
local f = require "island.forms"
island.on("settings", function() end) -- 在当前代接收撤销和外部更新
local services = f.entities {
  key = "services", title = "额度服务", searchable = true, reorderable = true,
  add_label = "新建服务", add_style = "secondary",
  item = function(v) return { title = v.name } end,
  editor = f.form { title = "编辑服务", fields = {
    f.text("name", "服务名称", { required = true }),
    f.secret("token", "访问凭据", { required = true }),
  } },
}
island.preferences { mount = f.page { tabs = {
  { id = "services", title = "服务", children = { services } },
} } }
```

`f.page { tabs, close? }` 返回 `mount`。`children` 可混排[偏好构件](components.md)、表单和 `function(ctx) return node end`。用 `f.compose(island.prefs.grid, { columns = 2, children = ... })` 嵌套组件。视图只读状态，动作和回执用 `ctx.session:set {}` 刷新。

## 选择保存方式

| 构造器 | 数据与行为 |
| --- | --- |
| `f.bind { id, fields, values, on_change }` | `values(ctx)` 返回当前值。校验通过后调用 `on_change(key, value, ctx)`，由插件决定是否持久化 |
| `f.form { key, title, fields, validate?, test? }` | 独立表单编辑一个 `custom` 表。作为实体编辑器时省略 `key` |
| `f.wizard { key, title, steps }` | 每步为 `{ title, fields }`。逐步校验，最后一次保存 |
| `f.entities { key, title, editor, item }` | 编辑 `custom` 数组。自动生成不可变 ID，`item(values)` 返回实体行参数。新建和编辑用草稿，开关、重排、删除直接提交 |

`f.entities` 的 `add_label` 和 `add_style` 指定新建按钮的文字和[动作样式](components.md#动作和列表)，默认为「添加」和 `primary`。页面已有主操作时，可用 `secondary` 显示手动新建入口。

`toggleable` 管理 `enabled`，配合 `batch = true` 可批量启停筛选结果。筛选时不能重排。保存失败可重试，删除后有 5 秒撤销期。重建失败保留上一次成功显示的值和请求。

## 字段与校验

统一使用 `f.类型(key, label, options?)`。字段键由字母、数字、`_` 和 `-` 组成。字段键、实体键和组件 ID 在各自作用域唯一。

字段选项支持[展示文字设置](components.md#markdown-和文本复制)，例如 `f.text("script", "代码", { font = "monospace", font_size = 16 })`。标签和预览默认可复制，`selectable = false` 可关闭它们的选择。

- 文本与选择：`text`、`textarea`、`select`、`search_select`、`multiselect`、`tags`、`color`。
- 数值与状态：`number`、`slider`、`range_pair`、`toggle`。
- 其他：`time_picker`、`file_picker`、`secret`（仅草稿）。
- `file_picker` 可设 `directory = true` 选择文件夹；也可传 `function(values) return ... end`，按当前草稿值在文件与文件夹之间切换按钮与对话框。

除原控件的选项外，可设 `default`、`required` 和 `validate(value, values)`。范围对的默认值形如 `{ low = 10, high = 90 }`。校验通过返回 `nil`，失败返回提示；表单级 `validate(values)` 还可返回按字段键索引的错误表。

`visible_when` 和 `disabled_when` 接受条件表（例如 `{ power = true }`，各项同时满足）或 `function(values) return ... end`。隐藏和禁用字段跳过字段校验。

## 异步操作

在插件线程接收完成回调。异步启动成功后返回取消函数，不要阻塞消息泵。

- **测试连接**：`test(values, secret, done)` 可同步返回布尔值，或返回[异步请求的取消函数](../http.md#异步与取消)，稍后调用 `done(ok)`。用 `secret("token")` 读取本次凭据。测试不提交，编辑或关闭时取消旧测试。
- **联动选项**：草稿的 `select`、`search_select`、`multiselect` 可用 `source(values, done)` 代替 `options`。同步返回选项数组，或稍后调用 `done(options)`，失败传 `nil`，可重试。
- **依赖关系**：`depends_on = { "account" }` 只能引用前置字段。回填时逐级确认选项有效。上级改变或失效时取消旧请求并清空下级选择。
- **授权**：`f.authorization { id, title, start, on_success }` 的 `start(show, finish)` 返回取消函数。用 `show { qr = ..., url = ..., message = ... }` 更新挑战，三项均可省略。`finish(result)` 把成功结果交给 `on_success(result, ctx)`，失败或过期传 `false`。协议、过期检测和凭据存储由插件处理。

静态单选没有初始值或默认值时取第一项。带 `source` 的可选单选未选时，草稿为 `nil`，保存为 `false`，防止继承默认 ID。多选和标签清空后保存为 `[]`。

## 规则与设备

`f.rules { key, title, fields, sample? }` 绑定 `custom` 数组。字段形如 `{ value = "title", label = "标题" }`，`sample()` 返回测试记录。条件可全部或任一满足；包含、不包含、等于、前缀均按字面量比较，忽略 ASCII 大小写。

`f.evaluate(items, record)` 按顺序返回首条已启用且命中的 `include` 或 `exclude` 及规则 ID，未命中返回 `nil`。

`f.tree { id, items, render }` 的 `items(ctx)` 返回 `{ id, title, children?, disabled? }` 数组，树内 ID 唯一。`render(item, ctx)` 为叶子返回节点数组。

`f.devices { id, items, on_change }` 的叶子改用 `values` 和 `capabilities`（字段数组）。离线用 `disabled = true`。在 `on_change(id, key, value, ctx)` 中按设备 ID 路由，收到新读数后刷新。

[插件偏好](index.md) · [保存与凭据](storage.md)
