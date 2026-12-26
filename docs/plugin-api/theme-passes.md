# 主题后处理与历史帧

在 [`island.theme.apply`](theme.md) 中用 `passes = { 源码字符串, ... }` 追加后处理。宿主先执行 `composite`（省略时为 `pixel`，可含 `material`），再按数组顺序执行每个 `post`，最后一次的输出用于显示。只写 `passes` 也可以处理内置合成结果。

宿主 0.4.15 起，指定[色板](theme.md#色板与适配规则)后仍可接管主合成和后处理。下例用 `pixel` 取得按深色色板绘制的常规画面，在 `composite` 中用随包的 `tint.png` 着色，再用一遍 `post` 给半透明区域留下短暂余影：

```lua
assert(island.theme.apply {
    appearance = "dark",
    palette = { dark = { surface = { fill = "#151820", on_fill = "#F4F7FF" } } },
    textures = { "tint.png" },
    animated = true,
    history = true,
    composite = [[
        float4 composite(float4 position : SV_Position) : SV_Target {
            float4 c = pixel(position);
            if (theme_high_contrast) return c;
            float2 uv = position.xy / theme_size_px;
            float4 tint = theme_texture0.SampleLevel(theme_sampler, uv, 0);
            float weight = reduced_motion ? 0.2 : 0.2 + 0.1 * sin(theme_time);
            c.rgb = c.rgb * (1 - tint.a * weight) + tint.rgb * (c.a * weight);
            return c;
        }
    ]],
    passes = {
        [[
            float4 post(float4 position : SV_Position) : SV_Target {
                int3 p = int3(position.xy, 0);
                float4 c = theme_previous.Load(p);
                if (reduced_motion || theme_high_contrast || theme_reduce_transparency) return c;
                return c + theme_history.Load(p) * (0.6 * (1 - c.a));
            }
        ]],
    },
})
```

每段源码单独编译，入口为 `float4 post(float4 position : SV_Position) : SV_Target`。各段都能使用[宿主模板](../../sdk/hlsl/island.hlsl)、当前主题的 `material` 和 `composite` 定义。`position.xy` 是当前绘制表面内的物理像素中心，`theme_size_px` 是包含阴影和透明留白的画布尺寸。每一遍读写**预乘 sRGB RGBA**，按每通道 8 位保存；`discard` 留下透明像素。

## 加载纹理

`textures` 是连续数组，以下三种来源可以混用：

```lua
local textures = {
    "assets/tint.png",                  -- theme_texture0
    { bytes = png_bytes },              -- theme_texture1
    island.ui.image_source("icon.png"), -- theme_texture2
}
```

相对路径以插件入口 `.lua` 文件所在目录为起点，也支持绝对路径。建议使用随包资源，避免换机后路径失效。`bytes` 是含完整图片文件内容的 Lua 二进制字符串。`apply` 在插件线程读取并用 Windows Imaging Component（WIC）解码首帧，保留原始像素尺寸。读取或解码失败会抛出 Lua 错误，当前主题保持不变。之后更改文件不会影响已应用的快照。

直接传路径或 `{ bytes = ... }` 独立于 View 图片的文件大小、像素数及总预算。实际容量受 WIC 格式和内存流长度（最多 `2^32 - 1` 字节）、D3D11 纹理尺寸（每边最多 16,384 像素）、可用内存和显存限制。传入已有的 [`ui.image_source`](views/content.md) 会复用已解码像素；创建该资源时仍适用原有的 View 图片预算。

## 采样资源

以下名称由宿主声明。`theme_previous`、`theme_history` 和作者纹理都是 `Texture2D<float4>`。

| 名称 | 寄存器 | 读取内容 |
| --- | --- | --- |
| `content` | `t0` | 原始 `Texture2DArray<float4>`，每一遍只能读取本次绘制的正文和背景切片 |
| `theme_previous` | `t1` | 第一段 `post` 读取主合成结果，随后各段读取上一段结果；主合成时未绑定 |
| `theme_history` | `t2` | `history = true` 时，读取同一绘制表面上一次实际合成的最终结果，整条后处理链共用这一帧 |
| `theme_desktop` | `t3` | [主题的桌面取样](theme-backdrop.md)，与历史帧独立 |
| `theme_texture0`、`theme_texture1`、… | `t4` 起 | `textures` 按顺序绑定；Lua 第 1 项对应 `theme_texture0`，最多 124 项 |
| `theme_sampler` | `s0` | `SamplerState`，线性过滤，超出 0..1 的 UV 钳制到边缘 |

`history` 默认为 `false`，未绑定的纹理采样返回透明黑。启用后，首帧、重新应用主题、重建设备或画布、簇成员变化时，历史从透明黑开始。仅调用 `island.theme.update` 更新参数会保留历史。历史纹理使用画布局部坐标，画布平移时随画布移动。

默认只处理簇。`overlays = true` 让菜单和键盘焦点环也执行同一套着色器，可用 `raster_pass == MENU` 或 `raster_pass == FOCUS_RING` 分支。菜单内容在 `content` 第 0 层，焦点环没有内容切片。各簇、菜单、焦点环的历史彼此独立。

每段 `post` 增加一次全画布绘制。一段使用一张中间纹理，多段交替使用两张；`history` 另需一张等大纹理。两项都省略时，主合成直接写入后备缓冲。`history` 本身不会请求新帧；需要随时间更新时使用 `animated = true`。
