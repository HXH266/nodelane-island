# 暮汐：可调透明度的单文件主题

[暮汐（`vesper-tide.lua`）](../../examples/themes/vesper-tide.lua)给桌面 Island 和临时岛铺一层半透明的深蓝底色，左端偏海青，右端偏暮紫。展开时，一道暖白高光沿外缘从左向右掠过。收起时它随轮廓退回；中途反向也从当前位置接续。

## 安装和选择

需要支持 [`island.theme.apply`](theme.md)、`island.theme.update` 和 `theme_motion` 的宿主构建。示例的 `@min_host 0.4.13` 对应当前工作树版本；同版本的早期构建可能没有主题接口。正式发布时应将最低版本对齐到首个支持这些接口的发行版。

- **开发试用**：在仓库根目录用 Debug 或启用 `dev-tools` 的宿主运行 `.\target\debug\island.exe --dev-plugins .\examples\themes`。主题本身不发布 Activity，可搭配已有活动查看展开效果。
- **本地安装**：用配套的 [CLI 打包并验签](../design/plugin-publishing.md#打包与发布)，再到「NodeLane Island 插件与偏好 → 已安装」导入生成的 `.island` 文件。

```powershell
.\target\debug\island-cli.exe pack .\examples\themes\vesper-tide.lua --output .\vesper-tide-1.0.0.island
.\target\debug\island-cli.exe verify .\vesper-tide-1.0.0.island
```

在「首页 → 交互与动效 → 主题」选择 **暮汐**。要对照原有外观，切回[内置主题](theme-management.md)。请在桌面查看效果，偏好窗口里的内容预览沿用内置主题。

## 调整透明度

在「已安装 → 暮汐」调节 **底色透明度**（`transparency`）。范围 **0–32%**，步长 **1 个百分点**，默认 **18%**。设为 0% 时底色不透明；默认值让背后的窗口透出 18%，对应底色 alpha 为 0.82。浅色网页或密集文字干扰阅读时，向左调低即可。

滑块只影响主题材质。正文和图标保留自身透明度。活动提供的主体背景或全幅背景会覆盖材质，覆盖处可能看不到透明度变化。

## 设计与实现

- **轮廓和液桥**：胶囊与展开体分别使用 13、26 DIP 圆角，附着净距 4 DIP。整个簇共用一条斜向渐变轴，参照点从胶囊平滑移到展开体。高光按融合后的 `s.distance_dip` 和 `s.normal` 绘制，避免因 `s.uv` 切换到另一个 Blob 而在液桥上留下色差。
- **悬停和按压**：单单元胶囊悬停时放大到 104.5%，内沿随轮廓弹簧逐渐变亮；按下时缩到 94%，反光转暖、变暗。多单元保留各自的反馈，按钮按下时叠一层深色。键盘焦点环用浅杏色。
- **展开和收起**：展开弹簧的固有周期为 0.40 秒，阻尼比为 0.87。`theme_motion` 的 `.w` 控制光带位置，`theme_velocity` 的 `.zw` 让伸缩时的内沿稍亮。收起时按内置收起弹簧以 1.4 倍速度返回。降低动态效果时关闭光带和速度增亮，保留宿主的原地淡换。
- **正文和进度条**：展开到 240 ms 时，常规尺寸的轮廓已走完约 95% 的行程。此时新增内容才开始淡入，`expanded_scale = 1` 保持轨道原宽。收起时立即淡出。若改用超宽展开体或降低几何限速，请按实际尺寸复核 `expanded_delay_ms` 和 `expand_fadeout`。
- **可读性**：反光限于轮廓内侧 4 DIP，副标题和标注改用不透明的浅蓝。按预乘 sRGB 混合估算，在纯白背景、32% 透明度下，远离反光的底色与白色正文对比度约为 5.9:1 或更高，与浅蓝标注约为 4.8:1 或更高。此估算不含控件叠层、其他插件自定的颜色和背景。
- **合成和刷新**：加载时只调用一次 `apply`。`settings` 事件用 `island.theme.update({{settings.transparency / 100, 0, 0, 0}})` 更新一行参数。HLSL 用 `s.mask * (1 - theme_uniforms[0].x)` 计算填充 alpha，输出预乘 RGBA。材质随宿主单次合成，不采样桌面、不保存历史帧、不重复编译。主题没有计时器或逐帧 Lua 回调；宿主动效停稳且内容静止后，主题不再请求帧。
