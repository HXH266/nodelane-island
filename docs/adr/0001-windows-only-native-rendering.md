# Windows x64 原生渲染：Win32 + DirectComposition + D3D11/D2D/DirectWrite

NodeLane Island 在 Windows 11 和 Windows 10 22H2（Build 19045）共用同一套 x64 发行包和渲染管线。用 `windows` crate 自绘：Direct2D/DirectWrite 将内容画到离屏预乘纹理，D3D11 像素着色器一次性完成 SDF 外形、阴影、内描边与内容遮罩合成，DirectComposition 提交。

`DCompositionWaitForCompositorClock` 从 Build 22000 才有，静态导入会让旧系统在进入 `main` 前加载失败。每进程只解析一次该导出，按结果选用[两套系统字体](../design/visual-and-motion.md)和活动帧节拍：

- Windows 11 使用原生合成器时钟。实测会话仍亮屏且桌面正常合成时，时钟也可能持续返回 `STATUS_GRAPHICS_PRESENT_OCCLUDED`，使快捷命令停在首帧之前。仅当会话通知明确为亮屏或调暗时，桌面窗口才对该返回值改用 `DwmFlush` 同步当前帧。未获通知时仍按遮挡暂停，模式切换和错误处理不变。
- Windows 10 用 `DwmFlush` 同步。两套时钟均按会话显示状态通知在熄屏时进入消息等待，亮屏恢复。切换桌面或拔屏时若 `DwmFlush` 失败或过早返回，仅为当前活动帧补足刷新间隔，避免忙转。

两者静止时都只等消息、邮箱或已有的业务期限，不启用周期定时器。

## Considered Options

- **GPUI**：自带布局、文本与动画，但没有自定义着色器入口（做不了 metaball 外形），不是为置顶、不激活的叠加窗口设计的，API 变动频繁，且 Lua 声明式树需要再映射一层到它的元素树。
- **wgpu + vello/glyphon**：跨平台但本项目不需要跨平台；文字质量与系统回退不如 DirectWrite；透明合成同样要落到 DirectComposition。
- **WebView2 / Tauri**：内存与空闲功耗不符合“高性能”定位，动画手感受 Web 合成器约束。
- **winit**：无法干净地表达 `WS_EX_NOACTIVATE`、自定义命中测试与 `WS_EX_NOREDIRECTIONBITMAP` 的组合，最终仍要绕过它写 Win32。

## Consequences

桌面渲染和输入的 Windows 调用集中在 `island-win`，纯逻辑放在 `island-core`。独立偏好窗口使用 [GPUI](0013-gpui-preferences-window.md)，不参与桌面 Island 的帧循环。
