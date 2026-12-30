# 正文编辑框的 HLSL 合成

默认由 Windows 独立显示激活中的正文编辑框。需要让主题处理输入中的草稿、选区和闪烁光标时，在 [`island.theme.apply`](theme.md) 中设置 `editor_composite = true`。此开关适用于 Activity 和 Transient，与菜单和焦点环的 `overlays` 独立使用。

下面的主题让正文编辑框在阅读和编辑时都使用半透明底色。编辑期间给整簇画面加暖色，包括正在输入的文字。编辑结束后恢复原色。

```lua
assert(island.theme.apply {
    editor_composite = true,
    controls = { editor = { background = "#121B2880", foreground = "#FFFFFF" } },
    composite = [[
        float4 composite(float4 pos : SV_Position) : SV_Target {
            float4 c = pixel(pos);
            if (editing != 0) c.rgb *= float3(1, 0.94, 0.84);
            return c;
        }
    ]],
})
```

编辑框的实际客户区像素（含底色）随所属 Blob 写入 `content` 的正文切片。可以调用 `pixel(pos)`，也可以用 `content.Load(int4(pos.xy, blobs[i].layer, 0))` 读取预乘 RGBA。切片由同一连通面的正文共享，不占用额外纹理槽。`editing` 表示当前 Island 或 Transient 正在编辑，不能用它定位编辑框的像素边界。使用 `history` 时，上一帧可能包含草稿；避免在编辑结束后继续显示残影。

[`controls.editor.background`](theme-controls.md) 的 alpha 只影响底色。阅读态和成功合成的编辑态都支持完全透明的底色（如 `"#121B2800"`），正文、选区和光标不会随底色一起淡出。底色完全透明时，空白处的反色光标使用正文前景色，位置和闪烁仍跟随系统。省略底色时，阅读态透明，激活后使用根底色（无色板时为黑色）。

- 无需 `animated = true`。宿主在原生输入、重绘或系统光标闪烁时更新像素，主题动效帧可复用同一份内容。底色 alpha 小于 `FF` 时，更新像素会多做一次离屏绘制，用两次绘制的色差估算文字边缘的覆盖率。
- 原生 `EDIT` 继续负责鼠标命中、焦点、读屏、选区、撤销和输入法。候选窗和系统右键菜单仍由 Windows 显示。像素变换不会移动输入热区，建议保留光标位置和文字对比度。
- 为保留鼠标命中，可见的分层子窗在合成时仍以 `1/255` 的不透明度叠加。极端反色或透明输出可能有一个色阶的偏差。
- `editor_composite` 需要启用着色器。省略该字段、设为 `false` 或撤销主题时恢复原生显示。设备无法加载着色器或读取编辑框失败时也会回退。独立显示的 Win32 `EDIT` 只支持不透明实色底：忽略底色 alpha，按指定的 RGB 显示，半透明文字先与底色混合。选择完全透明的底色时，也建议让其 RGB 与正文形成足够对比。Lua 提交时的编译错误沿用主题规则，保留上一次成功提交。
