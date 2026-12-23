# 插件偏好

只改几个值，直接声明 Settings。需要运行中的数据或操作，再注册偏好页。

- [表单 SDK](forms.md) — 草稿、向导、账号、授权、规则和设备。
- [自定义页面](session.md) — 挂载、动作、刷新和关闭。
- [构件速查](components.md) — 布局、[Markdown 和文本复制](components.md#markdown-和文本复制)、输入、图表、列表和对话框。
- [保存与凭据](storage.md) — 多项提交、删除撤销、秘密值的读写。

## 从岛上打开设置

声明 `@min_host 0.4.2`，在岛上控件的操作回调或 [Alert 的 `on_click`](../publication.md#alert) 中调用 `island.open_settings()`。例如放在 `expanded.trailing`：

```lua
local ui = island.ui
local settings = ui.button(ui.text("打开设置"), island.open_settings,
  { key = "settings", frame = { w = 88, h = 36 } })
```

调用无参数，立即返回。宿主按调用插件的身份打开它自己的设置页。同一次操作只处理首次打开设置或激活原通知的请求，回调外调用无效。再次打开同一插件的设置时，复用窗口和会话，回到首个业务分段顶部。正在编辑草稿或处理确认时留在原处。

## 静态设置

在 [Header](../header.md) 的 `==Settings==` 中写 TOML。每项必填 `type`、`label`、`default`，可附 `description` 和 `group`。停用插件后仍可编辑托管项。

```toml
[low]
type = "slider"
label = "预警阈值"
default = 20
min = 5
max = 60
step = 1
unit = "%"
```

| `type` | 默认值与约束 |
| --- | --- |
| `toggle` | 布尔值 |
| `number` | 整数或浮点数。可设 `min`、`max`、`step`、`unit`，用 `lte`、`gte` 引用其他数值键 |
| `slider` | 同 `number`，必填 `min` 和 `max`。例如 `low.gte = "critical"` 约束两个阈值 |
| `select` | 字符串或整数。必填 `options = [{ value = ..., label = "..." }]`。`style` 可选 `segmented` 或 `dropdown`，默认 4 项以内用分段选择 |
| `color` | `#RRGGBB`，可用 `presets` 提供同格式色值 |
| `text` | 字符串。可设 `placeholder`、按 Unicode 码位计数的 `max_length`、Rust 正则 `pattern` |
| `tags` | 数组。`item_type` 必选 `int`、`float` 或 `string`。可设 `unit`、`unique`、`min`、`max`、`max_items` |
| `secret_ref` | Windows 凭据槽名，空串表示使用 Settings 键名。可设 `placeholder` |
| `custom` | 任意 TOML 值，静态页只读。用运行期页面编辑表或实体数组 |

## 读取生效值

`island.settings.low`、`settings` 事件和偏好会话只包含已声明且通过校验的值。外部覆盖违反约束时，该键及关联数值键回退到默认值，其他有效覆盖保留。未声明键不能写入、复原或随草稿提交。

普通编辑每 120 ms 至多向监听插件投递一次，停改 400 ms 后写盘。宿主重读并复验配置，只写差分、保留注释和无关项，恢复默认时删除覆盖键。某插件的待写修改失效不影响其他插件。TOML 语法错误时保留原文件并报告行号。

[API 目录](../index.md) · [设置变更与热重载](../runtime.md)
