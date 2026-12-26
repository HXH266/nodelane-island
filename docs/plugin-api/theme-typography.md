# 按字号角色设置主题排版

在 [`island.theme.apply`](theme.md) 的 `typography` 中使用和 `ui.text` 的 `style` 相同的六个角色名。只写需要改变的字段。每次 `apply` 都会替换完整主题，省略的配置恢复默认值。

```lua
assert(island.theme.apply {
    font = "Segoe UI",
    font_scale = 1.1,
    typography = {
        label    = { font_weight = 600 },
        metric   = { font = "Consolas", tracking = 0.02 },
        title    = { font_size = 16, line_height = 22, font_weight = 700 },
        subtitle = { font_scale = 1.05 },
        kpi      = { font_size = 26, tracking = -0.01 },
        caption  = { line_height = 16 },
    },
})
```

## 字段与计算顺序

| 角色字段 | 含义 |
| --- | --- |
| `font` | 本机字族名，非空、无控制字符。DirectWrite 按完整名称查找。角色字族未指定或未安装时用全局 `font`，再回退到原有字族。单个字形缺失时，DirectWrite 对中文优先尝试 `Microsoft YaHei UI`，其余由系统补齐。 |
| `font_size` | 正数字号，单位 DIP。替换该角色的基准字号。 |
| `font_scale` | 正倍率，乘以该角色的基准字号。与同一角色的 `font_size` 二选一，也可以同时省略。 |
| `font_weight` | 1–1000 的整数，优先于全局 `font_weight`，再回退到角色默认字重。可用字重取决于本机字体。 |
| `line_height` | 正数行高，单位 DIP。省略时按[内置字号阶梯](../design/visual-and-motion.md#14-字号阶梯directwrite)的行高与字号之比计算。 |
| `tracking` | 以 em 为单位的有符号字距，替换该角色的默认字距。正值放宽，负值收紧，`0` 取消额外字距。 |

所有数值都须有限。先计算角色字号和行高，再将两者各乘一次全局 `font_scale`（默认 `1`）。示例中的 `title` 最终为 `17.6 / 24.2 DIP`，`subtitle` 为 `13 × 1.05 × 1.1 / 18 × 1.05 × 1.1 DIP`。宿主 0.4.15 起，声明[色板](theme.md#色板与适配规则)的主题还会叠乘 Windows 文字缩放（100%–225%）。字距按最终字号换算，平均分配在字形两侧。过小的行高可能裁掉笔画；字号增大后应同时检查固定高度的 View 和所在 Slot。

## 生效范围

- 桌面 Island 与 Transient 共用这些角色。普通文字、片段、单行滚动、滚动正文、正文编辑框的阅读态都按同一套度量进行 DirectWrite 排版。分段选项标签使用 `label`，宿主右键菜单使用 `subtitle`。符号和偏好窗口保持各自的字体。
- `metric`、`kpi` 和 `caption` 保留 OpenType 等宽数字特性 `tnum`。数字滚动使用排版得到的字格。字体需要提供等宽数字才能保证换字时宽度不变。
- [`ui.text_editor`](views/content.md#正文编辑框) 指定的 `font_size` 是它的基准字号。主题的角色字号可替换它，角色倍率则相对它缩放。主题没有可用字族时保留编辑框原有字族。激活后，Windows 原生 EDIT 沿用解析后的字号和字重，按屏幕 DPI 取整；字距、行距、缺字回退和折行由系统决定，可能与阅读态略有差异。
- **仅原生 EDIT 有字族名容量限制**：GDI 的 `LOGFONTW.lfFaceName` 共 32 个 UTF-16 单元，需留一个单元给结尾 NUL。主题选中的字族名超过 31 个单元时，激活期间回退到系统自带的 `Segoe UI`，不会截取前缀或拆开代理对。阅读态继续使用完整字族名。此规则也适用于开启 [`editor_composite`](theme-editor.md) 的主题。
