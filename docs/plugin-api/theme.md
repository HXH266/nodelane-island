# Island 主题与自定义 HLSL

使用 `@api 1`，声明 `@min_host 0.4.14`。主题插件可以只设置外观，无需发布 Activity。桌面 Island 和 Transient 共用同一份主题。完整示例见[暮汐源码](../../examples/themes/vesper-tide.lua)和[试用说明](theme-example.md)。

## 应用与撤销

- `island.theme.apply(spec)` 提交**完整**快照，省略字段恢复内置值。返回 `true` 表示已接受。在「插件与偏好 → 首页 → 交互与动效 → 主题」中可选择自动（最近成功提交）、内置或指定插件。[选择与持久化规则](theme-management.md)
- `island.theme.update(rows)` 更新本代候选的整组 `uniforms`，保留着色器、历史、内容和动效时钟。未选中时仅更新候选。没有有效候选、行数变化或回调已超时返回 `false`。
- `island.theme.reset()` 撤销本代候选。自动模式仅当前提供者能撤销。当前提供者撤销、卸载、换代或看门狗回收后恢复内置主题。代次已失效、当前回调已超时或无撤销权时返回 `false`。
- 字段错误或 HLSL 编译失败抛出 Lua 错误，不提交半份快照。编辑器可用 `pcall(island.theme.apply, spec)` 保留当前主题并展示 FXC 的文件名、行号和诊断。插件顶层未处理的错误仍按[加载规则](runtime.md)结束本代。
- 提交是异步的。如果当前 D3D11 设备无法创建着色器，宿主记录诊断并使用内置合成，保留布局与颜色设置。设备重建后重新加载字节码。

## 按能力查找

| 目标 | 接口与示例 |
| --- | --- |
| 改变真实轮廓和输入区域 | [凹多边形、展开体外形](theme-shape.md) |
| 改变胶囊、单元与展开布局 | [布局度量](theme-layout.md) |
| 分别设置不同用途的文字 | [字号角色、字族、行高与字距](theme-typography.md) |
| 绘制控件和独立表面 | [控件状态与画布、菜单、焦点环](theme-controls.md) · [激活中的编辑框](theme-editor.md) |
| 协调可打断的动效 | [弹簧、相位、延迟、循环与收起](theme-motion.md) |
| 采样纹理与处理最终画面 | [自定义纹理、多 Pass、历史帧](theme-passes.md) · [桌面取样与模糊](theme-backdrop.md) |

## 实时参数

`uniforms` 是稠密的行数组。每行恰好四个有限的 `float`，不限定为颜色。Lua 的第一行对应 `theme_uniforms[0]`，由宿主声明为 `b1` 常量缓冲。D3D11 单个常量缓冲最多 4096 行。[暮汐](theme-example.md#调整透明度)用第一行的 `.x` 传入底色透明度，`material` 通过 `s.mask * (1 - theme_uniforms[0].x)` 调整填充，正文保持原有透明度。

把 `update` 放在设置事件里。宿主合并尚未送达的主题快照，只上传最新参数。每次 `apply` 均要在插件线程编译源码，适用于初始化或更换程序。弹簧、指针状态和材质时间直接由宿主供给，不需要 Lua 定时器。多 Pass、桌面复制、复杂轮廓和大范围采样会增加每帧开销，按效果需要启用。

## 着色器

`material` 和 `composite` 是可分别省略的 HLSL 源码字符串，可以定义辅助函数、宏、结构、循环。宿主将 [island.hlsl](../../sdk/hlsl/island.hlsl)、`material`、`composite` 顺序拼接，在插件线程用 `D3DCompile` 编译为 `ps_5_0`。源码可由 Lua 读取随包文件后拼接。每次 `apply` 都会编译传入的源码；连续动效使用着色器输入。

`float4 material(IslandSurface s)` 在液桥融合后按连通面调用，返回含边缘、外发光及投影的**预乘 sRGB RGBA**。调用范围包含轮廓外的出血区，不自动乘遮罩。宿主在结果上叠加已有的主体背景、全幅背景和正文。同簇无耦合的面按 Z 序合成。

| 字段 | 含义 |
| --- | --- |
| `s.position` | 当前交换链局部坐标，DIP，跨液桥连续 |
| `s.slot`、`s.uv`、`s.size` | 最近 Blob 的下标、归一化坐标及宽高（DIP）。轮廓外 UV 可超出 0..1，跨 Blob 会换参照 |
| `s.distance_dip`、`s.normal` | 融合后的有符号距离（内部为负）及屏幕方向的单位法线 |
| `s.mask`、`s.shadow` | 含显隐动效和抗锯齿的填充覆盖率、内置投影透明度 |
| `s.background` | 将叠在材质上方的预乘背景 |

`float4 composite(float4 position : SV_Position) : SV_Target` 可选，直接接管每簇最终输出。可调用 `pixel(position)` 取得含自定义材质的常规结果，也可自己采样 `Texture2DArray<float4> content : register(t0)`：正文切片为 `blobs[i].layer`，背景切片为非零的 `blobs[i].background`。`Scene : register(b0)` 的几何坐标和 `position.xy` 都是物理像素。最终返回预乘 RGBA。菜单和键盘焦点环是独立绘制表面。

例如 `content.Load(int4(position.xy, blobs[0].layer, 0))` 读取第一个 Blob 所在连通面的正文。View 背景和 `backdrop` 桌面纹理分开提供。`overlays = true` 让同一套着色器处理菜单 (`raster_pass == MENU`) 和焦点环 (`FOCUS_RING`)。`editor_composite = true` 可把原生编辑框像素写入正文切片。

## 动态输入与外观参数

- `theme_scale` 为每 DIP 的物理像素数，`expanded_mask` 的第 `i` 位标识展开体，`transient` 标识临时岛，`reduced_motion` 表示当前降低动态效果策略。均在 `Scene` 中。
- `theme_taskbar_px[i]` 为第 `i` 个 Blob 的任务栏槽边界 `(左, 上, 右, 下)`，与 `SV_Position` 同为当前表面内的物理像素。无槽时为全零。内置投影 `s.shadow` 在槽内靠近边缘时渐隐；自绘发光可用这些边界自行控制衰减。
- `animated = true` 使 `theme_time` 按可见秒数前进并请求合成帧，缺省为静态。降低动态效果时冻结；主题可显式声明 `ignore_reduced_motion = true` 让整个 Island 继续使用完整动效，撤销后恢复当前用户策略。Hidden 停帧。所有着色器入口都可用时间与指针输入。
- `pointer = true` 订阅宿主收到的指针变化，`pointer_present` 非零时 `theme_pointer` 与 `s.position` 同坐标系。没有新输入时无需轮询。
- `hovered_mask`、`pressed_mask`、`dragging_mask`、`retiring_mask` 的第 `i` 位分别表示 Blob 的悬停、按压、拖动、退场状态。`menu_open`、`navigating`、`editing` 表示当前窗口是否打开菜单、处于键盘导航或正在编辑。
- `theme_motion[i]` 为微反馈缩放、轮廓反馈、显隐弹簧值及当前展开时间轴的秒数。`theme_velocity[i]` 为支点 x、y 及宽、高的弹簧速度（DIP/动效秒）。`theme_size_px` 是画布尺寸，`theme_origin_px` 是画布在绘制窗口内的位置，单位均为物理像素。`uniform_revision` 是当前绘制管线的参数上传序号。
- `radius`、`expanded_radius` 为胶囊与展开体的非负圆角 DIP，最多为实时短边的一半；`exponent`、`expanded_exponent` 为凸超椭圆幂次（≥ 1，1 为斜切，2 为圆弧）。共同定义 CPU 命中及 GPU 的 SDF 轮廓。自绘的透明区域或外发光本身不改变输入区域。
- `font`、`font_scale`、`font_weight`（1–1000）调整 DirectWrite 正文字体、字号倍率、字重；符号沿用图标字体。`control_scale` 调整按钮、分段选择、开关和轨道的默认尺寸。`button_height` 指定展开按钮默认最小边长和分段选择默认高度，`button_radius` 调整二者的圆角，单位 DIP。
- `divider` 指定单元间分割线的颜色，`divider_width` 指定宽度（默认 1 DIP）。分割线随实时单元移动，保留连续胶囊和原交互。
- `colors` 将普通纯色画刷的原色映射为目标色，包括业务插件指定的颜色。键和值为 `#RRGGBB` 或 `#RRGGBBAA`，按完整 RGBA 单次匹配。图像、渐变等可在 `composite` 中直接处理。
- `hover_scale`、`press_scale` 为悬停和按下的缩放倍率。`micro`、`press` 分别设置胶囊微反馈和按下弹簧，`response` 为秒，`damping` 为阻尼比。`motion_scale` 为动效速度倍率，不影响提醒期限或 `theme_time`。倍率和弹簧参数取正数。
- 普通胶囊按所在屏幕的可用宽高等比放大，任一轴占满即停止放大，靠边时向内避让。贴近屏幕角落时，放大后的圆角仍须覆盖原轮廓，避免静止指针反复进出。宿主按可绘制尺寸计算弹簧目标，逐帧约束回弹，绘制与命中共用同一变换。取消归一化限速也遵循这一规则。
- 多单元胶囊按下时缩放对应单元。按钮、开关和分段选项的按压倍率也取自 `press_scale`，放大目标在宽高都达到所在胶囊尺寸时停止增加。按压缩小时，静止指针仍能在按下的位置完成点击。
- 任务栏内默认悬停不放大。显式设置 `hover_scale = 1.1` 可让 Idle 和单单元胶囊悬停时放大到 1.1 倍。宿主逐帧按实测可点击空隙分别限制宽、高并调整位置，绘制和命中共用受限后的轮廓；某一轴已占满时，该轴不再放大。拖动预览、多单元胶囊和降低动态效果模式仍不整体放大。
- [横排预留量与任务栏尺寸](theme-layout.md#胶囊和单元)随主题更新。底部任务栏只显示实测槽内的像素。最后一遍后处理完成后统一裁切，包括阴影、外发光和焦点环。展开体和液桥仍可绘制到工作区。退回工作区后，整条底部保留带都不再绘制。
