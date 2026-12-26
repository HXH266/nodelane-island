# Windows x64 原生渲染：Win32 + DirectComposition + D3D11/D2D/DirectWrite

NodeLane Island 在 Windows 11 和 Windows 10 22H2（Build 19045）共用同一套 x64 发行包和渲染管线。用 `windows` crate 自绘：Direct2D/DirectWrite 将内容画到离屏预乘纹理，D3D11 像素着色器一次性完成 SDF 外形、阴影、内描边与内容遮罩合成，DirectComposition 提交。

`DCompositionWaitForCompositorClock` 从 Build 22000 才有，静态导入会让旧系统在进入 `main` 前加载失败。每进程只解析一次该导出，按结果选用[两套系统字体](../design/visual-and-motion.md)和活动帧节拍：

- Windows 11 使用原生合成器时钟。实测会话仍亮屏且桌面正常合成时，时钟也可能持续返回 `STATUS_GRAPHICS_PRESENT_OCCLUDED`，使快捷命令停在首帧之前。仅当会话通知明确为亮屏或调暗时，桌面窗口才对该返回值改用 `DwmFlush` 同步当前帧。未获通知时仍按遮挡暂停，模式切换和错误处理不变。
- Windows 10 用 `DwmFlush` 同步。两套时钟均按会话显示状态通知在熄屏时进入消息等待，亮屏恢复。切换桌面或拔屏时若 `DwmFlush` 失败或过早返回，仅为当前活动帧补足刷新间隔，避免忙转。

两者静止时都只等消息、邮箱或已有的业务期限，不启用周期定时器。

[主题插件](../plugin-api/theme.md)与内置管线共用 [HLSL 模板](../../sdk/hlsl/island.hlsl)。`island-script` 在插件线程用系统 FXC 编译 `ps_5_0`，错误直接返回 Lua。`island-win` 只在设备所属线程创建并缓存像素着色器，设备重建时复用快照字节码。作者可实现材质函数，也可采样整簇的离屏纹理并自行输出最终像素。仅时间或指针变化时跳过 Direct2D 光栅化。

沿用主题快照保存[色板与适配规则](../plugin-api/theme.md#色板与适配规则)。提交时在插件线程枚举外观、用途和底面，宿主在光栅化前按当前环境解析颜色引用。此时仍能区分同色的文字、图标和曲线；切换明暗或出现新原色无需回调 Lua。使用色板时由材质独占装饰背景的合成，缺少材质或设备加载失败时以根底色衬托配套前景。整簇合成与后处理仍可接管最终像素。

主题可显式增加后处理和每个绘制表面独立的历史纹理。中间纹理按需创建，最多两张轮换，最后一遍直写后备缓冲。桌面取样使用 DXGI Desktop Duplication，在 GPU 裁切簇区域，取帧超时为零；排除自身失败时不提供桌面纹理。菜单和焦点环可走同一着色器。原生编辑框按需把像素写入正文，焦点与输入法仍由 EDIT 负责。

最终合成后、写入历史纹理前用 `ClearView` 清除实测槽外的任务栏像素，覆盖胶囊、菜单和焦点环。簇的投影、裁切和输入区按簇中心横坐标选取最近的逻辑屏幕，偏心拖动使中心越界时仍使用同一屏的工作区底边。裁切结合簇内实测空隙和交换链原点计算，展开体和液桥仍可延伸到工作区。空隙失效后，退回工作区的表面不再向任务栏绘制。

画布的嵌套矩形在插件线程录制时取交集，顺序写入单层裁剪组，避免回放、传输和析构随嵌套深度递归。渐变按实际色标数创建，复用设备内的画刷和转换缓冲。

## Considered Options

- **GPUI**：自带布局、文本与动画，但没有自定义着色器入口（做不了 metaball 外形），不是为置顶、不激活的叠加窗口设计的，API 变动频繁，且 Lua 声明式树需要再映射一层到它的元素树。
- **wgpu + vello/glyphon**：跨平台但本项目不需要跨平台；文字质量与系统回退不如 DirectWrite；透明合成同样要落到 DirectComposition。
- **WebView2 / Tauri**：内存与空闲功耗不符合“高性能”定位，动画手感受 Web 合成器约束。
- **winit**：无法干净地表达 `WS_EX_NOACTIVATE`、自定义命中测试与 `WS_EX_NOREDIRECTIONBITMAP` 的组合，最终仍要绕过它写 Win32。

## Consequences

桌面渲染和输入的 Windows 调用集中在 `island-win`，纯逻辑放在 `island-core`。独立偏好窗口使用 [GPUI](0013-gpui-preferences-window.md)，不参与桌面 Island 的帧循环。
