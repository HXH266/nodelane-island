# 主题的桌面取样

在[主题](theme.md)中显式设置 `backdrop = true`，HLSL 即可取样当前簇背后的桌面。默认关闭。下例要求 `@min_host 0.4.15`。玻璃以色板的 `s.base` 为底，弱化插件背景；高对比度或降低透明度时只保留实色和投影。

```lua
assert(island.theme.apply {
    appearance = "dark",
    palette = { dark = { surface = { fill = "#101A29", on_fill = "#FFFFFF" } } },
    backdrop = true,
    material = [[
        float4 material(IslandSurface s) {
            float alpha = s.mask + (1.0 - s.mask) * s.shadow;
            if (theme_high_contrast || theme_reduce_transparency)
                return float4(s.base.rgb * s.mask, alpha);
            float4 desktop = desktop_blur(s.position, 5.0);
            float3 glass = s.base.rgb * (1.0 - 0.2 * desktop.a) + 0.2 * desktop.rgb;
            float4 decor = 0.1 * s.background;
            return decor + float4(glass * s.mask, alpha) * (1.0 - decor.a);
        }
    ]],
})
```

`s.background` 是已预乘的插件装饰，缩淡时四个分量一起乘。声明 `palette` 后宿主把这层交给材质合成一次。桌面取样失败时 `desktop` 为透明黑，公式仍保留色板底色。

## 坐标和刷新

- `desktop_blur(position_dip, radius_dip)` 在当前簇局部 DIP 坐标上作九点加权取样。`radius_dip` 是中心到相邻采样点的距离。`s.position` 可直接传入；`composite` 的 `SV_Position.xy` 先除以 `theme_scale`。
- `Texture2D<float4> theme_desktop : register(t3)` 与簇画布等大，包含出血区。可用 `theme_desktop.SampleLevel(theme_sampler, s.position * theme_scale / theme_size_px, 0)` 读取。`theme_sampler` 在 `s0`。画布超出所属显示器的部分为透明黑，不拼接相邻屏幕。不要用每个 Blob 各自的 `s.uv` 定位桌面。
- 桌面在 Island 绘制时更新。宿主收到前台窗口切换、移动等通知时也会刷新静态玻璃。静止时不轮询，背景视频播放本身不触发逐帧更新，隐藏时停止取样。首次取样还没有桌面帧时，宿主最多补一次合成。`animated = true` 仍遵循[主题的动效策略](theme.md#动态输入与外观参数)。

## 降级和隐私

桌面取样使用 Windows 11 或 Windows 10 22H2 的 DXGI Desktop Duplication。宿主在绘制设备上裁切当前簇区域，只把这块 GPU 纹理交给着色器。Lua 不接收桌面像素；宿主不将桌面帧回读、写盘或导出。材质可能让身后窗口的文字或图像可见，模糊不能保证遮蔽敏感信息。

为避免反复采到 Island 自身，宿主在启用期间将绘制窗、输入窗和临时岛一起排除在系统捕获之外。**使用系统捕获接口的截图、录屏和屏幕共享工具也可能看不到 Island。** 撤销主题或关闭 `backdrop` 后恢复用户当前的截图隐藏偏好。

无可用帧时 `theme_desktop` 取样返回透明黑。使用 `palette` 时，系统开启高对比度或关闭透明效果会停止桌面取样，材质仍可绘制。其他常见情况包括窗口无法排除、显示器属于其他显卡、屏幕旋转、会话切换、系统限制桌面复制，以及预览和诊断回读。受保护的窗口内容可能由 Windows 遮黑。请为这些情况设计可独立阅读的底色。
