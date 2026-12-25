# 主题动效

在 [`island.theme.apply`](theme.md) 的完整快照中，`springs` 按名称替换弹簧，`transitions` 调整入场、退场和收起。只填要改的项，其他项恢复内置值。下面的主题让展开稍慢，在展开后 80 ms 引入正文，并以 1.25 倍速度收起：

```lua
assert(island.theme.apply {
    motion_scale = 1,
    springs = {
        morph_expand = { response = 0.52, damping = 0.86 },
        morph_anchor = { response = 0.32, damping = 1 },
        content = { response = 0.30, damping = 1 },
        button_press = { response = 0.12, damping = 0.95 },
    },
    transitions = {
        max_speed_dip = 6000,
        max_speed_normalized = 0, -- 仅取消归一化弹簧的限速
        expanded_delay_ms = 80,
        expanded_scale = 0.95,
        collapse_speed = 1.25,
    },
})
```

## 弹簧 `springs`

每项同时填写 `response`（固有周期，秒）和 `damping`（阻尼比），两者都取正数，`reduced_*` 也遵循此规则。阻尼比小于 1 时可能回弹，1 为临界阻尼，大于 1 时回落更缓。顶层的 `micro`、`press` 写法仍可使用；同一项在顶层和 `springs` 中重复声明会报错。未知预设名、未知过渡参数或无效数值会使整次提交失败。

| 名称 | 内置 `response / damping` | 使用位置 |
| --- | --- | --- |
| `morph_elastic` | 0.46 / 0.74 | 胶囊新增单元、撕裂和恢复飞行 |
| `morph_expand` | 0.42 / 0.78 | 展开体入场、同 Key 迁入（位置、尺寸、圆角、字号）和锚点吸收 |
| `morph_anchor` | 0.26 / 1 | 保留的锚点收窄、留存单元和正文让行 |
| `morph_retarget` | 0.38 / 0.82 | 换主、换档、重排、位置调整 |
| `morph_merge` | 0.36 / 0.86 | 融合、单元移除和回到 Idle |
| `morph_collapse` | 0.34 / 0.88 | 收起、锚点恢复、同 Key 迁回，以及更多、侧边读数等独立退场 |
| `digit` | 0.30 / 0.90 | `numeric` 的各个滚动数位 |
| `content` | 0.28 / 1 | 正文入场、淡换、普通进度和缓冲、按钮状态、隐藏淡出 |
| `content_exit` | 0.18 / 1 | Activity 和 `fade` 退场 |
| `blur_exit` | 0.20 / 1 | `blur` 退场 |
| `expand_fadeout` | 0.16 / 1 | 展开独有内容淡出 |
| `micro` | 0.22 / 0.85 | 悬停与松开、开关和分段选择、拖动液桥宽度 |
| `press` | 0.16 / 0.90 | 胶囊及单元按下 |
| `button_press` | 0.14 / 0.92 | 按钮、开关、选项及滑块按下 |
| `drag` | 0.10 / 1 | Dock、Detached Blob、翻页和滑块跟手、采样点更新 |
| `wheel` | 0.28 / 0.85 | 滚轮位移、翻页落位和滚动正文 |
| `idle_pulse` | 0.26 / 0.65 | Idle 横向脉冲 |
| `hidden_reveal` | 0.40 / 0.86 | 从 Hidden 恢复 |
| `menu` | 0.20 / 1 | 菜单缩放与淡入 |
| `focus` | 0.16 / 1 | 键盘焦点环淡入 |
| `reduced_morph` | 0.12 / 1 | 降低动态效果时的形变与显隐 |
| `reduced_content` | 0.10 / 1 | 降低动态效果时的正文、菜单和分页淡换 |
| `reduced_micro` | 0.08 / 1 | 降低动态效果时的控件反馈和焦点环 |

## 过渡 `transitions`

| 参数 | 内置值 | 含义 |
| --- | --- | --- |
| `max_speed_dip` | 4000 | 几何弹簧的速度上限（DIP/s），包括位置、尺寸、字号、滚动位移、数字滚动和液桥宽度 |
| `max_speed_normalized` | 15 | 归一化弹簧的速度上限（每秒），包括透明度、缩放、模糊、轮廓指数、控件反馈和分页进度 |
| `expand_tail_start` | 250 / 420 | 从展开周期的这一比例开始加速，范围 0–1 |
| `expand_tail` | 18 | 非负二次加速系数；0 关闭尾段加速 |
| `collapse_speed` | 1 | 附着展开与 Transient 收起的额外速度倍率，正数 |
| `expanded_delay_ms` | 50 | 展开新增内容的入场延迟，可等于或超过展开周期 |
| `activity_delay_ms` | 60 | 新 Activity 的内容入场延迟 |
| `blur_delay_ms` | 40 | `blur` 入场延迟，也用于点击提醒后等待同锚点接管轮廓 |
| `idle_delay_ms` | 20 | 最后一个单元退出后，Dock 收缩前的等待 |
| `spinner_period_ms` / `sweep_period_ms` | 1200 / 1600 | 旋转指示器一圈 / 不确定进度条往返一次的周期，取正数。换周期保留当前相位 |
| `expanded_scale` | 0.86 | 展开新增内容的起始缩放 |
| `activity_scale` / `activity_exit_scale` | 0.88 / 0.90 | Activity 入场起点 / 退场终点缩放 |
| `fade_scale` / `blur_scale` | 0.86 / 0.94 | `fade` / `blur` 入退场缩放 |
| `activity_blur` / `activity_exit_blur` | 6 / 4 | Activity 入场起点 / 退场终点的模糊半径 |
| `blur` | 6 | `blur` 入退场的模糊半径 |

所有数值须有限且在宿主浮点数可表示范围内。延迟（ms）与模糊半径（DIP）取非负数，缩放倍率取正数。文字保留淡入淡出、容器变换和字号迁移，跳过装饰缩放与模糊。

两类速度上限独立配置：省略时使用内置值，正数替换上限，`0` 取消该类限速。速度按弹簧采样时间计算，展开和收起使用相同限速；`motion_scale`、尾段加速和 `collapse_speed` 仍会改变实际播放速度。取消限速保留静止判定和单帧时间处理。

## 时间与打断

- 顶层 `motion_scale` 是正数速度倍率。2 倍速度下，80 ms 入场延迟对应 40 ms 实际时间。宿主先将单帧弹簧时间限制到 50 ms，再应用速度倍率。提醒期限、交互计时、`theme_time`、时钟快照和进度绑定继续使用各自的时间基准。
- 每个锚点分别记录展开和收起时间。两者共用尾段加速：设 `P = springs.morph_expand.response`，本次动效经过 `t` 秒，周期内的采样相位为 `t + expand_tail × (0.42 / P) × max(t − P × expand_tail_start, 0)²`。超过周期后按原速推进。弹簧达到静止阈值即可停帧。
- 收起从当前位置和速度向目标槽位或首发位置续接，锚点同时恢复。`morph_collapse` 控制回程弹性，`collapse_speed` 调节速度。供着色器读取的展开时间仍递减到零。中途再展开从当前帧续接。
- 极慢倍率下，若从展开周期扣除 `50 ms × motion_scale × collapse_speed` 后数值不变，宿主忽略收起倍率。弹簧用 `50 ms × motion_scale` 与当前采样步长中的较大值检查：若从周期中扣除这段时间后周期不变，或按限速走完这段时间仍无法减小剩余行程，弹簧会直接到达目标。普通慢速动效仍会累积坐标舍入的尾差。
- 例如展开周期为 420 ms、`expanded_delay_ms = 800` 时，新增正文到 800 ms 才按 `content` 入场。等待期间可以停帧，到期一次唤醒。收起会取消尚未兑现的入场，已显示的正文立即按 `expand_fadeout` 淡出。
- 降低动态效果时跳过入场等待、装饰缩放、模糊、数字滚动和迁移位移，保留原地淡换；直接拖动胶囊仍使用 `drag`。主题显式设置 `ignore_reduced_motion = true` 时继续使用完整动效。单独覆盖弹簧不会启动持续重绘。
