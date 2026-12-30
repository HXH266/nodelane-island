---@meta _
---@version JIT

---@alias IslandRawColor string # #RRGGBB 或 #RRGGBBAA。
---@class IslandColorRef # 0.4.15 起。仅用于绘制，勿拼接、持久化或传给取色接口。
---@alias IslandColor IslandRawColor|IslandColorRef
---@alias IslandColorUsage "text"|"icon"|"series"|"fill"|"stroke"|"decoration"
---@alias IslandLocalSurface "neutral"|"accent"|"positive"|"warning"|"destructive"

---@class IslandColors
---@field text {primary: IslandColorRef, secondary: IslandColorRef, tertiary: IslandColorRef, disabled: IslandColorRef}
---@field icon IslandColorRef
---@field divider IslandColorRef
---@field focus IslandColorRef
---@field accent IslandColorRef
---@field positive IslandColorRef
---@field warning IslandColorRef
---@field destructive IslandColorRef
---@field adaptive fun(seed: IslandRawColor, opts?: {usage?: IslandColorUsage}): IslandColorRef # 文字和符号自动推断用途；画布按实际用途指定，如 series。
---@field fixed fun(color: IslandRawColor): IslandColorRef # 保留原色和 alpha，适合品牌图形和色样。

---@alias IslandPresentation "compact"|"minimal"|"expanded"
---@alias AlertEndReason "timeout"|"user"|"preempted"|"suppressed"|"expired"
---@alias IslandHandle lightuserdata|ffi.cdata*|integer
---@alias IslandTextStyle "label"|"metric"|"title"|"subtitle"|"kpi"|"caption"
---@alias IslandTransition "numeric"|"fade"|"none"
---优先使用语义名；单个字形需同时适用于 Segoe Fluent Icons 和 Segoe MDL2 Assets。
---@alias IslandSymbolName string
---| "Timer"
---| "Clock"
---| "Play"
---| "Pause"
---| "Stop"
---| "Previous"
---| "Next"
---| "Music"
---| "Volume"
---| "Mute"
---| "Battery"
---| "BatteryCharging"
---| "BatteryLow"
---| "Bluetooth"
---| "Headphones"
---| "Mic"
---| "Video"
---| "Download"
---| "Check"
---| "Warning"
---| "Dismiss"
---| "Phone"
---| "PhoneHangUp"
---| "Calendar"
---| "Bell"
---| "Wifi"
---| "Refresh"
---| "Info"
---| "Add"
---| "Remove"
---| "More"
---| "Settings"
---| "Search"
---| "Edit"
---| "Delete"
---| "Save"
---| "Copy"
---| "Share"
---| "Pin"
---| "Unpin"
---| "ChevronLeft"
---| "ChevronRight"
---| "ChevronUp"
---| "ChevronDown"
---| "Shuffle"
---| "RepeatOne"
---| "RepeatAll"
---| "List"
---| "Heart"
---| "HeartFill"
---| "Speakers"
---| "MicOff"
---| "Camera"
---| "Brightness"
---| "QuietHours"
---| "Airplane"
---| "Lock"
---| "Unlock"
---| "Location"
---| "Globe"
---| "Cloud"
---| "Upload"
---| "Sync"
---| "Folder"
---| "Document"
---| "Mail"
---| "History"
---| "Error"

---@class IslandView

---@alias IslandExpandedTier "s"|"m"|"l"|"xl"

---@class IslandSlotSize # 宿主 0.4.13 起。Activity 和分栏 Transient 的首选外形，w、h 至少指定一项。
---@field tier? IslandExpandedTier # 默认 m。决定圆角、分栏和控件度量。
---@field w? number # 有限正数 DIP，省略沿用档位宽度。
---@field h? number # 有限正数 DIP，省略沿用档位高度。

---@class IslandViews
---@field compact? { leading?: IslandView, trailing?: IslandView, vertical?: IslandView } # vertical 为侧边正向单视图，缺省回退 minimal、插件图标。
---@field minimal? IslandView
---@field background? IslandView # 宿主 0.4.10 起。胶囊主体背景，铺满该 Activity 所在胶囊的实时轮廓；接受画布、图像或一层 zstack，多单元胶囊取首个提供者。
---@field background_vertical? IslandView # 窄胶囊（侧边竖排、Minimal）专用主体背景，规则同 background；缺省回退 background。
---@field expanded? { size?: IslandExpandedTier|IslandSlotSize, header_height?: number, leading?: IslandView, trailing?: IslandView, center?: IslandView, bottom?: IslandView, background?: IslandView } # "xl" 和尺寸表仅限 Activity 和 Transient。0.4.12 起 M/L/XL 可设顶行高度 header_height（DIP），0 时仅显示 bottom。0.3.0 起 background 接受画布或单层 zstack，0.4.7 起也支持图像。

---@class IslandReadoutSpec
---@field key string # 同一行跨呈现复用，不同行使用不同 Key。
---@field color? IslandColor # 分别用于状态符号、数值或进度条。

---@class IslandStatusSpec: IslandReadoutSpec
---@field icon IslandSymbolName
---@field label string

---@class IslandMetricSpec: IslandReadoutSpec
---@field value number|string # 有限数值；传数字字符串可保留小数位。
---@field unit string
---@field style? "metric"|"kpi" # 默认 metric；大号 kpi 用于 Expanded。

---@class IslandProgressRowSpec: IslandReadoutSpec
---@field value number # 0..1，自动显示整数百分比。

---@class IslandFrame
---@field w? number|"fill"|"fit" # "fill" shares remaining width. "fit" stops flexible children from stretching the container. On the sole Compact Slot root, it also shrinks the capsule to content (0.4.2+).
---@field h? number
---@field min_w? number # 含 padding 的外框下限，非负 DIP；空间不足时以 Slot 为准。
---@field max_w? number # 非负 DIP，不得小于 min_w。
---@field min_h? number # 含 padding 的外框下限，非负 DIP。
---@field max_h? number # 非负 DIP，不得小于 min_h。

---@alias IslandPadding number|{ x?: number, y?: number, [1]?: number, [2]?: number, left?: number, top?: number, right?: number, bottom?: number }

---@class IslandViewOptions
---@field key? string # Explicit migration identity. Use distinct keys for different targets or actions. The prefix \0list\0 is reserved.
---@field padding? IslandPadding
---@field frame? IslandFrame
---@field layout_priority? number # 直接父栈主轴空间不足时，值小的先压缩；默认 0。
---@field shrink? boolean # 默认 true；false 将理想尺寸作为主轴下限。
---@field opacity? number

---@class IslandStack: IslandViewOptions
---@field spacing? number
---@field align? "start"|"center"|"end"
---@field surface? IslandLocalSurface # 0.4.15 起。绘制局部圆底，子树继承配套前景。
---@field tint? IslandColor # 0.4.15 起。仅改变子树的默认强调色。
---@field [integer] IslandView

---@class IslandPager: IslandViewOptions
---@field initial_page? integer # 0.4.7 起，首显页码，1 到实际页数，默认 1。展开期间更新只影响下次展开。
---@field open_from? table<string,string> # Compact 图元的显式 Key 到页根 Key。展开时命中有效映射优先于 initial_page。
---@field on_change? fun(page: integer, key: string|nil) # 0.4.4 起，用户翻页时异步通知目标页码（从 1 开始）和页根 Key。首显、刷新和回弹不触发。
---@field [integer] IslandView # 手排 1–8 页，建议为各页设置稳定 Key。

---@class IslandGridOptions # 宿主按净空间逐行排布、自动分页，空间不足时至少排一格。
---@field min_w number # 每格最小宽度，有限正数 DIP。
---@field min_h number # 每格最小高度，有限正数 DIP。
---@field spacing? number # 行列间距，非负有限数 DIP，默认 0。

---@class IslandGridPager # 0.4.16 起。仅限 M/L/XL 分栏 expanded.bottom 根节点，铺满正文。
---@field grid IslandGridOptions # 与 initial_page、open_from、on_change 互斥。
---@field key? string # 建议设置稳定 Key，非空白且不含 NUL。
---@field padding? IslandPadding
---@field opacity? number
---@field [integer] IslandView # 从 1 起连续 1–32 项。建议给各项设置稳定 Key，重排时焦点跟随项目。

---@class IslandProgressBinding # 时钟快照的一段归一化进度，由宿主在绘制时采样。

---@class IslandClock
---@field now_ms fun(self: IslandClock): number # 当前时钟位置，单位毫秒。
---@field progress fun(self: IslandClock, from_ms: number, to_ms: number): IslandProgressBinding # to_ms 必须大于 from_ms。区间两端之外分别为 0、1。
---@field at fun(self: IslandClock, target_ms: number, fn: fun()): IslandSubscription # 单次订阅；替换时钟时取消旧订阅并重排。

---@class IslandAutoScroll
---@field mode? "once"|"loop"|"bounce" # 默认 once。
---@field speed? number # 正数 DIP/s，默认 32，和 duration_ms 互斥。
---@field duration_ms? integer # 单程移动时间，不含停留。
---@field delay_ms? integer # 在开头停留的毫秒数，默认 0。
---@field end_delay_ms? integer # 仅 bounce。到达末尾停留的毫秒数，默认 0。
---@field gap? number # 仅 loop。相邻两份文字的间距，默认 24 DIP。

---@class IslandTextSpan
---@field text string
---@field color? IslandColor # 仅覆盖本片段的文字颜色。
---@field highlight? boolean # 在文字后铺同色浅底，默认关闭。
---@field progress? number|IslandProgressBinding # 0.4.7 起，取值 0..1；仅有进度的片段参与填色。

---@class IslandTextOptions: IslandViewOptions
---@field style? IslandTextStyle
---@field transition? IslandTransition # 默认 fade 单层淡入，none 直接换字；numeric 遇局部样式时整段淡入。
---@field color? IslandColor
---@field lines? integer # 1–255，默认 1；Compact 和 Minimal 始终单行。
---@field truncate? "head"|"middle"|"tail" # 单行省略位置，默认 tail；多行或含换行符按 tail 处理。
---@field scroll? IslandAutoScroll|{progress: number|IslandProgressBinding} # 0.4.7 起，单行溢出时自主滚动或按 0..1 定位；不能与 numeric 共用。
---@field fill_color? IslandColor # 片段进度的填充色，默认使用强调色。
---@field reveal? "sweep"|"step" # 默认 sweep 连续填色，step 在进度大于零时整段填色。

---@class IslandAccentOptions
---@field background? IslandRawColor # 对比度参考色，默认黑色。
---@field contrast? number # 1–21，默认 4.5。
---@field fallback? IslandRawColor # 没有可用色相或无法达到对比度时原样返回，默认 #0A84FF。

---@class IslandImageResource # 已在插件线程解码的不可变图像资源。
---@field accent fun(self: IslandImageResource, opts?: IslandAccentOptions): IslandRawColor # 从原图取色；可将结果传给 ui.color.adaptive。

---@alias IslandImageSource string|{ bytes: string }|{ hicon: IslandHandle }|IslandImageResource

---@class IslandImageOptions: IslandViewOptions
---@field rendering? "original"|"template" # 0.4.15 起。默认 original；template 以图像 alpha 为蒙版。
---@field color? IslandColor # 仅用于 template，默认取当前强调色。
---@field size? number|{ w: number, h: number }
---@field corner? number
---@field fit? "stretch"|"cover"|"contain" # Default stretch. Cover crops centrally; contain centers the full image.
---@field blur? number # 非负模糊半径，DIP，默认 0。
---@field brightness? number # 非负亮度倍率，默认 1。
---@field saturation? number # 非负饱和度倍率，默认 1；0 为灰度。
---@field placeholder? IslandColor # Fill while src is nil, or if loading fails after any fallback.
---@field fallback? IslandImageSource # Tried once on load failure. Without either option failures raise errors.

---@class IslandAvatar
---@field key? string # Stable member Key across reorders and presentations.
---@field src? IslandImageSource
---@field placeholder? IslandColor # Defaults to #FFFFFF1A.
---@field fallback? IslandImageSource

---@class IslandAvatarGroupOptions: IslandViewOptions
---@field size? number # Circle diameter in DIP, 1–64, default 22.
---@field limit? integer # Only the first 1–8 members are loaded, default 4.

---@class IslandColorOptions: IslandViewOptions
---@field color? IslandColor

---@class IslandScrollTextOptions: IslandColorOptions
---@field key string # 每篇文档独立，在 Expanded 的内容 Slot 中唯一，不能留空、全为空白或含 NUL。
---@field style? IslandTextStyle # 默认 label。

---@class IslandTextSelection
---@field start integer # 从 0 开始的 Unicode 标量偏移，LF 和单个非 BMP 字符各计 1。
---@field length? integer # 默认 0 表示光标。回调总会提供长度。

---@alias IslandEditorCallback fun(text: string, selection: IslandTextSelection)

---@class IslandTextEditorOptions: IslandColorOptions
---@field key string # 同一文档使用稳定 Key，切换文档必须换 Key。
---@field placeholder? string # 阅读态正文为空时显示，默认「点击输入…」。
---@field multiline? boolean # 默认 true。单行正文和提示不能含换行。
---@field enter_behavior? "newline"|"submit" # 多行默认换行，也可设为确认；单行仅支持确认。
---@field max_length? integer # 1..32767，默认 32767。按 UTF-16 计，换行计 CRLF。
---@field readonly? boolean # 只读时仍可选取和复制，可省略所有回调。
---@field autofocus? boolean # 默认 false。仅用户展开时自动进入编辑一次，含快捷命令直接展开。
---@field style? IslandTextStyle # 默认 subtitle。
---@field font? string # 本机字族名称，最多 31 个 UTF-16 单元。
---@field font_size? number # 8..48 DIP，默认沿用 style 字号。
---@field selection? IslandTextSelection # 入场或参数变化时设置；超出正文的部分截到文末。
---@field on_focus? IslandEditorCallback # 进入编辑，选区已就位。
---@field on_change? IslandEditorCallback # 输入后的草稿全文，LF 换行，可合并。
---@field on_selection_change? IslandEditorCallback # 光标或选区移动。
---@field on_previous? IslandEditorCallback # 试验：单行编辑时按 ↑，组词和组合键除外。
---@field on_next? IslandEditorCallback # 试验：单行编辑时按 ↓，组词和组合键除外。
---@field on_commit? IslandEditorCallback # 仅 Activity。退出编辑且正文有变化时回传全文。用新快照确认。
---@field on_submit? IslandEditorCallback # 显式确认（Ctrl+Enter 或设为确认的 Enter），正文未变也通知。Activity 确认后结束编辑、提交改动并归还焦点。0.4.16 起，订阅时保留本组的用户展开，未订阅时仍结束导航并收起。临时岛订阅后由插件决定是否关闭。
---@field on_cancel? IslandEditorCallback # 仅 Activity。声明后 Esc 放弃草稿，回传入场正文和选区；否则 Esc 提交改动。
---@field on_blur? IslandEditorCallback # 仅 Activity。编辑结束时最后通知。可编辑时至少提供 on_change、on_commit、on_submit、on_blur 之一。

---@class IslandStepperOptions: IslandColorOptions
---@field key string # Non-empty, stable and unique within the presentation. Change it when switching targets.
---@field min number # First tick.
---@field max number # Greater than min; the final step may be shorter.
---@field step number # Positive and no larger than max - min.

---@class IslandSegmentedOption
---@field key string # Stable and unique within the group.
---@field label string
---@field disabled? boolean

---@class IslandSegmentedOptions: IslandColorOptions
---@field key string # Stable group identity, unique in this Presentation.
---@field [integer] IslandSegmentedOption # 2–4 consecutive entries.

---@class IslandSpinnerOptions: IslandColorOptions
---@field size? number # Positive diameter in DIP. Defaults to 22.

---@class IslandCanvasOptions: IslandViewOptions
---@field transition? "none" # 宿主 0.4.0 起。同一画布直接换图，不中断循环滚动。
---@field scroll? { axis: "x"|"y", period_ms: integer } # 宿主 0.2.0 起。每 500–60000 ms 向右或向下滚过一幅。预览和降低动态效果时静止。
---@field on_hover? fun(x: number?, y: number?) # 宿主 0.4.9 起。命中画布时按帧合并回传归一化坐标 0..1，移出或失活传 nil。全幅背景和主体背景不支持。

---@class IslandSeriesOptions: IslandColorOptions
---@field transition? "none" # 宿主 0.4.0 起。同类采样图直接更新读数和波形进度，不逐点形变或淡换。

---@class IslandWaveformOptions: IslandSeriesOptions
---@field progress? number|IslandProgressBinding # 高亮比例 0..1，默认全部高亮。

---@class IslandProgressOptions: IslandColorOptions
---@field buffer? number # Buffered endpoint, clamped to [v, 1].
---@field segments? integer # 1–64 equal sections. Defaults to 1.
---@field indeterminate? boolean # Ignore v and buffer. The host moves a short band, centered for reduced motion and previews.
---@field track? IslandColor # 未完成轨道，内置主题默认 #FFFFFF1A。

---@class IslandSymbolOptions: IslandColorOptions
---@field size? number # Positive glyph size in DIP.
---@field badge? IslandColor|true # 封面尺寸的底色。0.4.15 起可传 true，须同时指定 color，按其 alpha 的 20% 派生底色。

---@class IslandRingOptions: IslandColorOptions
---@field width? number # Positive stroke width in DIP. Defaults to diameter / 11, limited to 2–4 DIP.
---@field start_angle? number # Degrees clockwise from 12 o'clock. Ring: 0. Gauge: 225 (135 counterclockwise).
---@field direction? "clockwise"|"counterclockwise" # Defaults to clockwise.
---@field cap? "flat"|"round" # Defaults to flat. Round caps require a continuous track (segments = 1).
---@field segments? integer # 1–60 equal divisions. 1 is continuous.
---@field center? IslandView # Overlaid at the center without changing the diameter.

---@class IslandButtonOptions: IslandViewOptions
---@field style? "plain" # 0.4.15 起。跳过常态底色与按钮默认前景，不改变覆盖范围。
---@field coverage? "bounds" # 0.4.16 起。整个最终矩形共用一个动作，命中、状态反馈与外偏焦点以零圆角为准。仍受裁剪和遮挡限制；省略时沿用普通按钮轮廓。
---@field accent? IslandColor
---@field disabled? boolean # 禁用整棵子树，保留占位。
---@field loading? boolean # 显示加载标记并暂停交互。
---@field selected? boolean # 选中态由插件的快照决定。
---@field accessible_name? string # 非空读屏名称；缺省取子树首个非空文本。
---@field on_long_press? fun() # 按住 500 ms 后触发，松手不再点击。
---@field repeat_ms? integer # 50–60000；长按后按此间隔重复 on_long_press 或 on_click。

---@class IslandListItem
---@field key string # Stable within the list; identify the object and action, not its position.
---@field title string
---@field subtitle? string
---@field icon? IslandSymbolName
---@field trailing? string # Short reading or status. ASCII digits roll automatically.
---@field on_click? fun() # Omit for a read-only row.

---@class IslandList
---@field key string
---@field [integer] IslandListItem # One row in M, one or two in L/XL, starting at index 1.

---@alias IslandPoint { x: number, y: number }|{ [1]: number, [2]: number }
---@alias IslandGradientStop { [1]: number, [2]: IslandColor } # 至少两个色标，偏移量转为 f32 后仍须在 [0,1] 内严格递增。
---@class IslandGradient
---@alias IslandCanvasColor IslandColor|IslandGradient
---@alias IslandStroke { color?: IslandCanvasColor, width?: number } # 默认白色、1 DIP。线段允许零线宽，圆弧和贝塞尔曲线要求正线宽。

---Commands record geometry in local DIP during view evaluation.
---@class IslandGraphics
---@field line fun(self: IslandGraphics, x1: number, y1: number, x2: number, y2: number, opts?: IslandStroke)
---@field rect fun(self: IslandGraphics, x: number, y: number, w: number, h: number, opts?: { color?: IslandCanvasColor, corner?: number })
---@field path fun(self: IslandGraphics, points: IslandPoint[], opts?: { color?: IslandCanvasColor, width?: number, closed?: boolean }) # 允许零线宽。
---@field fill fun(self: IslandGraphics, points: IslandPoint[], opts?: { color?: IslandCanvasColor, width?: number }) # 兼容旧调用，线宽不影响填充。
---@field arc fun(self: IslandGraphics, cx: number, cy: number, radius: number, start: number, sweep: number, opts?: IslandStroke) # 正右方为 0°，顺时针为正，扫角 -360° 至 360°。
---@field bezier fun(self: IslandGraphics, points: IslandPoint[], opts?: IslandStroke) # 起点、一个或两个控制点、终点。
---@field linear_gradient fun(self: IslandGraphics, x1: number, y1: number, x2: number, y2: number, stops: IslandGradientStop[]): IslandGradient
---@field radial_gradient fun(self: IslandGraphics, cx: number, cy: number, radius: number, stops: IslandGradientStop[]): IslandGradient
---@field clip fun(self: IslandGraphics, x: number, y: number, w: number, h: number, draw: fun(g: IslandGraphics)) # 原点不变，嵌套取交集。回调期间仅当前协程可用此画笔绘制；失败时丢弃本层指令。

---@class IslandUI
---@field color IslandColors # 0.4.15 起。语义色、自适应色和保真色引用。
---@field hstack fun(children: IslandStack): IslandView
---@field vstack fun(children: IslandStack): IslandView
---@field zstack fun(children: IslandStack): IslandView
---@field pager fun(pages: IslandPager|IslandGridPager): IslandView # 每个 Activity 或 Transient 最多一个，不可嵌套，Alert 不支持。手排可用 Expanded Slot 根节点或 Transient 的 expanded.root；网格仅限分栏 bottom。
---@field page_indicator fun(page: integer, count: integer, opts?: IslandViewOptions): IslandView # Read-only, 1 <= page <= count <= 8. Hidden for one page.
---@field list fun(spec: IslandList): IslandView # 直接放在 expanded.bottom、临时岛的 expanded.root 或其中手排分页器的一整页。
---@field spacer fun(min?: number, opts?: IslandViewOptions): IslandView
---@field text fun(content: string|(string|IslandTextSpan)[], opts?: IslandTextOptions): IslandView # 1–64 个连续片段，按原样拼接为一个 View。
---@field scroll_text fun(text: string, opts: IslandScrollTextOptions): IslandView # M/L/XL 的 expanded.bottom 根节点或临时岛的 expanded.root，与 pager 互斥。
---@field text_editor fun(text: string, opts: IslandTextEditorOptions): IslandView # 0.4.7 起支持 Activity 的 M/L/XL expanded.bottom 根节点，与 pager 互斥。按 CRLF 计最多 32767 个 UTF-16 单元。试验：临时岛 expanded.root 可直接或经横纵栈放一个单行编辑框，可编辑时需 on_change 或 on_submit。
---@field image_source fun(src: IslandImageSource): IslandImageResource # 0.4.7 起，同步拷贝，失败抛错。
---@field image fun(src: IslandImageSource|nil, opts?: IslandImageOptions): IslandView # nil requires a placeholder.
---@field avatar_group fun(items: IslandAvatar[], opts?: IslandAvatarGroupOptions): IslandView
---@field symbol fun(name: IslandSymbolName, opts?: IslandSymbolOptions): IslandView
---@field progress fun(v: number|IslandProgressBinding, opts?: IslandProgressOptions): IslandView # 只读进度，限制在 0..1。绑定与 indeterminate=true 互斥。
---@field slider fun(v: number, on_commit: fun(value: number), opts?: IslandColorOptions): IslandView # Expanded：0..1。松手或用方向键调值时提交，用快照确认。所在网格的列数或每页容量改变时取消拖动，恢复快照值，不提交，需重新按下。
---@field toggle fun(value: boolean, on_change: fun(enabled: boolean), opts?: IslandColorOptions): IslandView # Expanded: request the opposite state on click, Enter or Space. Publish the accepted value.
---@field stepper fun(value: number, on_change: fun(value: number), opts: IslandStepperOptions): IslandView # Expanded: short press steps once; hold for 500 ms to repeat every 100 ms until the limit.
---@field segmented fun(value: string, on_change: fun(key: string), opts: IslandSegmentedOptions): IslandView # Expanded: publish the accepted option key to move the shared highlight.
---@field ring fun(v: number|IslandProgressBinding, opts?: IslandRingOptions): IslandView # 0..1, full circle.
---@field gauge fun(v: number|IslandProgressBinding, opts?: IslandRingOptions): IslandView # 0..1, 270-degree arc open at the bottom by default.
---@field spinner fun(opts?: IslandSpinnerOptions): IslandView # Host-driven indeterminate progress. Static under reduced motion.
---@field waveform fun(samples: number[], opts?: IslandWaveformOptions): IslandView # 2–128 个归一化振幅。
---@field equalizer fun(levels: number[], opts?: IslandSeriesOptions): IslandView # 2–128 个归一化频带读数。
---@field sparkline fun(values: number[], opts?: IslandSeriesOptions): IslandView # 2–128 个归一化读数，最右为最新值。
---@field canvas fun(w: number, h: number, draw: fun(g: IslandGraphics), opts?: IslandCanvasOptions): IslandView # 宽高非负，任一为零时仍录制但不绘制。
---@field button fun(child: IslandView, on_click: (fun())|nil, opts?: IslandButtonOptions): IslandView # 仅 disabled 或 loading 时允许 nil。

---@class IslandTimelineSpec
---@field key string # 轨道 Key，切换对象时更换；时标另占 key .. ":pos" 和 key .. ":dur"。
---@field position number # 有限秒数，限制在 [0, duration]。
---@field duration number # 已知的总秒数，必须有限且大于零。
---@field color? IslandColor # 轨道前景色，默认用强调色。
---@field on_seek? fun(seconds: number) # 提交目标秒数，保留小数；省略则只读。
---@field controls? IslandView # Expanded-L 的底部动作行，如 p.actions 的返回值。

---@class IslandCountdownSpec
---@field key string # 同一倒计时跨呈现、刷新时复用。
---@field remaining number # 插件发布的有限剩余秒数，向上取整，最小为零。
---@field style? "metric"|"kpi"|"caption" # 默认 metric，Expanded 大号读数用 kpi。
---@field color? IslandColor

---@class IslandChipSpec
---@field key string # 标签的稳定 Key，不随文案或图标变化。
---@field text string # 单行状态文案，不能只有空白或包含 ASCII 控制字符。
---@field icon? IslandSymbolName
---@field color? IslandColor # 图文颜色，默认 ui.color.text.secondary。

---@class IslandActivityViews: IslandViews
---@field prevent_auto_hide? boolean # 0.4.14 起，请求暂停所在胶囊的自动隐藏，仅对可见单元生效。每次求值默认 false，受用户策略限制。
---@field active? boolean # 0.4.2 起，按需渠道中活跃的 Activity 自动参与 Dock 仲裁。每次求值默认 false。

---@class IslandActivitySpec
---@field id? string # 默认 main。保留前缀 \0island/transient/。
---@field channel? string # Defaults to "default".
---@field priority? integer # 0–100.
---@field accent? IslandColor
---@field state? table
---@field view? fun(state: table): IslandActivityViews

---@class IslandActivity
---@field state table # Read-only. Use set to shallow-merge a patch and reevaluate the View.
---@field set fun(self: IslandActivity, patch: table)
---@field finish fun(self: IslandActivity)

---@class IslandCommandContext
---@field expand fun(self: IslandCommandContext, activity: IslandActivity) # 展开本插件正在发布的 Activity，与直达临时岛共用本次回调的一次展开机会。

---@class IslandAlertPatch
---@field channel? string # 默认 "alert"。宿主 0.4.12 起按 Header 渠道的 sound 和用户设置首次显示时响铃。
---@field duration? number # Seconds for banner or prominent; peek has a fixed duration.
---@field ttl? number # Banner queue deadline in seconds from the first enqueue.
---@field accent? IslandColor
---@field view? IslandViews|fun(): IslandViews # Replaces the complete view; supply both compact and expanded.
---@field on_click? fun() # 0.4.2；点击提醒本体或键盘激活时执行，不由子控件、关闭或超时触发。
---@field on_end? fun(reason: AlertEndReason) # Dismiss and unload do not invoke this callback.

---@class IslandFeedbackSpec
---@field kind "info"|"success"|"warning"|"error"
---@field title string # 非空白单行标题。
---@field subtitle? string # 非空白单行说明。
---@field action? IslandAction # 一个可选的后续动作，Key 不得为 icon、title 或 sub。

---@class IslandAlertSpec: IslandAlertPatch
---@field id? string # Equal ids update the same Alert.
---@field view IslandViews|fun(): IslandViews # Supply both compact and expanded content.

---@class IslandAlert
---@field update fun(self: IslandAlert, spec: IslandAlertPatch)
---@field dismiss fun(self: IslandAlert)

---@class IslandWorkAreaAnchor # 至少指定一项，均为 0–1 的比例。
---@field align_x? number # 工作区水平定位点，默认 0.5。
---@field align_y? number # 工作区垂直定位点，默认 0.5。
---@field pivot_x? number # 窗口水平支点，默认跟随 align_x。0 固定左沿，1 固定右沿。
---@field pivot_y? number # 窗口垂直支点，默认跟随 align_y。0 固定上沿向下伸缩，1 固定下沿向上伸缩。

---@alias IslandTransientAnchor "pointer"|"dock"|"work_area"|IslandActivity|IslandWorkAreaAnchor|{x: integer, y: integer, w: integer, h: integer}
---@alias IslandTransientExtent number|"fit"|"fill"|string # 正数 DIP、按内容、用满可用空间或百分比字符串（如 "75%"）。

---@class IslandTransientSize
---@field w? IslandTransientExtent # 默认 fit。
---@field h? IslandTransientExtent # 默认 fit。
---@field min_w? number
---@field max_w? number
---@field min_h? number
---@field max_h? number

---@class IslandTransientRootViews
---@field compact? { leading?: IslandView, trailing?: IslandView }
---@field background? IslandView # 宿主 0.4.10 起。仅用于收起胶囊的主体背景。
---@field background_vertical? IslandView # 窄胶囊（侧边竖排、Minimal）专用主体背景；缺省回退 background。
---@field expanded {root: IslandView, size?: IslandTransientSize} # 单根 View 独占展开体，与固定 Slot 和 expanded.background 互斥。

---@alias IslandTransientViews IslandViews|IslandTransientRootViews

---@class IslandTransientSpec
---@field channel? string # Activity 渠道，默认 default。off 时抑制。
---@field accent? IslandColor
---@field anchor? IslandTransientAnchor # 默认 pointer。首发固定定位点与伸缩支点；矩形使用虚拟桌面物理像素。
---@field initial? "compact"|"expanded" # 默认 compact。仅岛上操作或快捷命令回调可直接展开。
---@field view IslandTransientViews # expanded 必填；直接展开时可省略 compact。
---@field on_layout? fun(available: {w: number, h: number}) # 首次和可用宽高变化时异步通知（DIP）。
---@field on_expand? fun() # 点按或直接展开时最多一次。关闭取消未处理的通知。
---@field on_end? fun() # 宿主关闭或抑制时调用。主动撤回、同插件替换和卸载不触发。

---@class IslandTransient
---@field update fun(self: IslandTransient, spec: {view: IslandTransientViews}) # 整份替换视图和尺寸，关闭后失效。
---@field dismiss fun(self: IslandTransient)

---@class IslandSubscription
---@field cancel fun(self: IslandSubscription)

---@alias IslandNotificationStatus "starting"|"ready"|"standby"|"denied"|"unavailable"

---@class IslandNotification
---@field id string # 不透明标识；同来源、同组、同标签替换时保持不变。
---@field source string # 应用 AUMID
---@field app_name? string # 0.4.7；all 订阅可用的 Windows 应用显示名。按 source 区分应用。
---@field group string # 未分组时为空串
---@field tag string # 无标签时为空串
---@field texts string[] # 按 Windows 提供的顺序，可能为空
---@field avatar? string # 0.4.2；通知头像的本地图片字节，可用于 ui.image({bytes = item.avatar}, opts)
---@field has_inline_image boolean # 0.4.2；是否含非头像的正文图片。
---@field activation? table<string, string> # 0.4.2；指定的协议分类标记，键为小写，值保留大小写。
---@field activate? fun(): true|nil # 0.4.2；在岛上控件或提醒本体的操作回调内请求原通知的主操作。Windows 接受请求时返回 true。

---@class IslandNotificationBatch
---@field sources table<string, IslandNotificationStatus> # 当前匹配的来源；all 订阅另含 "*" 状态。空表表示未开启。
---@field added IslandNotification[]
---@field updated IslandNotification[]
---@field removed string[] # 已退出本订阅的 id，不含正文。

---source 专属优先，fallback 接收用户点名的剩余应用，all（0.4.7）接收其余所有应用。默认关闭。
---@alias IslandNotificationFilter {source: string, default_enabled?: boolean, activation_keys?: string[], activation_origins?: string[]}|{fallback: true}|{all: true, default_enabled?: boolean}

---@class IslandNotifications
---@field key string # 配置 notification_sources 用的插件身份键
---@field watch fun(filter: IslandNotificationFilter, fn: fun(batch: IslandNotificationBatch)): IslandSubscription # 0.4.1；首份快照只建基线。

---@class IslandLog
---@field debug fun(...: any)
---@field info fun(...: any)
---@field warn fun(...: any)
---@field error fun(...: any)

---Header TOML: each [key] in ==Settings== has type, default and label, plus
---optional description and group. The plugin receives only the resulting values.
---toggle: boolean. number/slider: min, max, step, unit, lte/gte (other key);
---slider requires both bounds. select: options={value,label}[], optional style.
---color: #RRGGBB, optional presets. text: placeholder, max_length, pattern.
---tags: item_type=int|float|string, unit, unique, min, max, max_items.
---secret_ref: slot name or "" to use the setting key. custom: any TOML value.
---==IslandPlugin== 必填 @id、@name、@version、@api；发布版本为三段非负整数。
---可选 @tags（空格分隔）、@license（SPDX 许可表达式）、@source（HTTPS 仓库链接）。
---可选 @min_host 为最低宿主版本，三段非负整数。这些字段不属于 Settings。
---Optional @icon accepts an IslandSymbolName or a relative asset path.
---Each ==Channels== entry can set a display label and description.
---宿主 0.4.12 起，Alert 渠道可声明 sound = "default"（缺省，跟随宿主）、"none"、"builtin:clear"、"builtin:soft"、"builtin:drop"、"builtin:bell"、"builtin:radar" 或 "plugin:chime"。
---在 ==Channels== 的 Alert 渠道加 loop = true 可循环响铃，提醒结束或被抢占时停止。省略时只响一次。
---目录插件可在 ==Sounds== 中声明 chime = { label = "风铃", file = "sounds/chime.wav" }，由宿主统一播放。
---@alias IslandSettingType "toggle"|"number"|"slider"|"select"|"color"|"text"|"tags"|"secret_ref"|"custom"

---@alias IslandStorageValue boolean|number|string|IslandStorageValue[]|table<string,IslandStorageValue>

---按插件 ID 与来源隔离的本机存储。值须可无损表示为 JSON；不存凭据。失败抛出 Lua 错误。
---@class IslandStorage
---@field get fun(key: string, default?: any): any # 键不存在时原样返回 default，省略为 nil。
---@field has fun(key: string): boolean
---@field set fun(key: string, value: IslandStorageValue)
---@field set_many fun(values: table<string,IslandStorageValue>) # 整批写入同一事务，任一项失败则回滚。
---@field delete fun(key: string): boolean # 删除已有键时返回 true。
---@field keys fun(prefix?: string): string[] # 按 UTF-8 字节升序，区分大小写，前缀按字面匹配。
---@field clear fun() # 清空本插件当前身份的全部键。

---凭据按插件 ID 与来源隔离；受管包用签名公钥指纹，开发源码用入口文件绝对路径。
---Access ends when this generation is retired, before unload callbacks run.
---Credential store errors raise Lua errors. Host diagnostics use a fixed summary.
---@class IslandSecrets
---@field get fun(slot: string): string? # Exact bytes, nil if missing.
---@field set fun(slot: string, value: string) # Replace the slot in this plugin's local Windows credential store.
---@field has fun(slot: string): boolean
---@field delete fun(slot: string): boolean # True if the slot existed.
---@field list fun(): string[] # Only this plugin's slot names, sorted.

---@alias IslandPreviewRequest {kind: "activity", channel: string}|{kind: "alert", channel: string, level: "peek"|"banner"|"prominent"}
---@class IslandPreviewResponse
---@field view IslandViews # Alert previews require both compact and expanded content.
---@field accent? IslandColor
---Return nil for an unsupported Channel. A failed callback or invalid View gives a
---generic preview failure without a desktop Alert. Native faults still stop the generation.
---@alias IslandPreviewCallback fun(request: IslandPreviewRequest): IslandPreviewResponse?

---@class IslandPrefsDraft
---@field settings table<string, any> # Nonempty patch of declared Settings. Never pass secret bytes here.
---@field secrets? table<string, string|false> # Slot to bytes; false clears a slot on save.
---@field remove? {title: string, slots: string[]} # 删除实体后有 5 秒可撤销；无凭据时 slots={}。不能与 secrets 同时提交。

---@class IslandPrefsConfig
---@field get fun(key: string): any
---@field set fun(key: string, value: any): any # Returns the effective non-sensitive value. Errors on failed validation/write intent.
---@field reset fun(key: string): any # Returns the Header default.
---@field commit fun(draft: IslandPrefsDraft) # Explicit save; on error the draft can be corrected and retried.

---@class IslandPrefsSession
---@field state table
---@field is_open fun(self: IslandPrefsSession): boolean # 宿主撤销会话即返回 false，即使 Lua 的 close 尚未执行。
---@field set fun(self: IslandPrefsSession, patch: table) # Shallow merge and publish immediately. A failed view keeps its last successful state, page and callbacks.

---@class IslandPrefsContext
---@field new_id fun():string # 用于新实体和新凭据槽，不随列表排序变化。
---@field config IslandPrefsConfig
---@field session IslandPrefsSession
---@field settings table<string, any>
---@field secrets IslandSecrets

---@alias IslandPrefsCallback fun(payload: any, session: IslandPrefsSession)
---@alias IslandActionId string|IslandPrefsCallback # Name in the mounted actions table or an inline callback.
---@alias IslandPrefsTone "neutral"|"accent"|"positive"|"warning"|"destructive"
---@alias IslandPrefsActionStyle "primary"|"secondary"|"subtle"|"destructive"
---@alias IslandPrefsGap "xs"|"sm"|"md"|"lg"
---@class IslandPrefsNode
---@class IslandPrefsAction: IslandPrefsNode
---@class IslandPrefsSubview: IslandPrefsNode
---@class IslandPrefsPage: IslandPrefsNode
---@class IslandPrefsBadge: IslandPrefsNode
---@class IslandPrefsMeter: IslandPrefsNode
---@class IslandPrefsEmpty: IslandPrefsNode
---@class IslandPrefsEntity: IslandPrefsNode

---@class IslandPrefsTab
---@field id string
---@field title string
---@field children IslandPrefsNode[]
---@field actions? IslandPrefsAction[]

---@class IslandPrefsMount
---@field state? table
---@field view fun(state: table, session: IslandPrefsSession): IslandPrefsPage
---@field actions? table<string, IslandPrefsCallback>
---@field close? fun(session: IslandPrefsSession)

---@class IslandPreferences
---@field mount fun(ctx: IslandPrefsContext): IslandPrefsMount
---@field preview? IslandPreviewCallback

---@class IslandPrefsTextStyle
---@field selectable? boolean # 展示文字默认可拖选复制。逐项继承容器设置，显式 true 可重新开启。
---@field font? string # 本机字族名（最多 31 个 UTF-16 单元）或 "monospace" 使用系统等宽字体。
---@field font_size? number # 字号 8..48 DIP。省略时沿用容器或构件的默认字号。

---@class IslandPrefsEntitySummary: IslandPrefsTextStyle
---@field visible? boolean
---@field disabled? boolean
---@field title string
---@field subtitle? string
---@field icon? IslandSymbolName
---@field badges? IslandPrefsBadge[]
---@field meter? IslandPrefsMeter
---@field status_tone? IslandPrefsTone
---@field enabled? boolean
---@field on_toggle? IslandActionId
---@field on_edit? IslandActionId
---@field on_delete? IslandActionId
---@field quick_actions? IslandPrefsAction[]

---@class IslandPrefsEntityOptions: IslandPrefsEntitySummary
---@field id string

---@class IslandPrefsNodeOptions: IslandPrefsTextStyle
---@field id? string # 同级可见节点内唯一、非空的稳定身份。重排时保持不变，切换对象时更换。
---@field visible? boolean # false 时忽略整棵子树及其动作。
---@field disabled? boolean # true 时禁用本节点和子树中的输入与动作。

---@class IslandPrefsMarkdown: IslandPrefsNodeOptions
---@field text string # 只读 Markdown，语法树深度最多 16 层，不含 NUL。正文默认 14 DIP，代码使用等宽字体。

---@class IslandPrefsMetricOptions: IslandPrefsNodeOptions
---@field label string
---@field value string|number
---@field sub? string
---@field tone? IslandPrefsTone
---@field icon? IslandSymbolName

---@class IslandPrefsMeterOptions: IslandPrefsNodeOptions
---@field value number
---@field max? number
---@field text? string
---@field sub? string
---@field tone? IslandPrefsTone
---@field markers? number[]

---@class IslandPrefsBadgeOptions: IslandPrefsNodeOptions
---@field text string
---@field tone? IslandPrefsTone
---@field icon? IslandSymbolName

---@class IslandPrefsCollectionOptions: IslandPrefsNodeOptions
---@field items IslandPrefsEntity[]
---@field empty? IslandPrefsEmpty
---@field reorderable? boolean
---@field on_reorder? IslandActionId

---@class IslandPrefsTemplate: IslandPrefsTextStyle
---@field id string
---@field title string
---@field description? string
---@field icon? IslandSymbolName

---@class IslandPrefsLayout: IslandPrefsNodeOptions
---@field gap? IslandPrefsGap # 默认 md。
---@field children IslandPrefsNode[]

---@class IslandPrefsStack: IslandPrefsLayout
---@field axis? "horizontal"|"vertical" # 默认 vertical。

---@class IslandPrefsGrid: IslandPrefsLayout
---@field columns? integer # 默认 2；可用宽度不足时自动减列。

---@class IslandPrefsCard: IslandPrefsLayout
---@field title? string

---@class IslandPrefsChart: IslandPrefsNodeOptions
---@field label string
---@field values number[] # 有限数值数组，空数组显示“暂无数据”。
---@field labels? string[] # 与 values 一一对应。
---@field unit? string
---@field tone? IslandPrefsTone

---@class IslandPrefsPreview: IslandPrefsNodeOptions
---@field view IslandViews
---@field accent? IslandColor

---@class IslandPrefsNumber: IslandPrefsNodeOptions
---@field label? string
---@field value number
---@field min? number
---@field max? number
---@field step? number
---@field unit? string
---@field on_change IslandActionId

---@class IslandPrefs
---@field page fun(spec: {tabs: IslandPrefsTab[], subview?: IslandPrefsSubview}): IslandPrefsPage
---@field stack fun(spec: IslandPrefsStack): IslandPrefsNode
---@field grid fun(spec: IslandPrefsGrid): IslandPrefsNode
---@field columns fun(spec: IslandPrefsGrid): IslandPrefsNode
---@field card fun(spec: IslandPrefsCard): IslandPrefsNode
---@field tree fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, title: string, children: IslandPrefsNode[]}): IslandPrefsNode # 默认展开的树枝；children 可继续嵌套或放业务构件。
---@field divider fun(spec: IslandPrefsNodeOptions): IslandPrefsNode
---@field markdown fun(spec: IslandPrefsMarkdown): IslandPrefsNode # 链接仅显示文字；外链和图片另用 link 和 image。
---@field link fun(spec: {id?: string, visible?: boolean, disabled?: boolean, label: string, url: string}): IslandPrefsNode # 仅允许不含凭据的 HTTPS 地址。
---@field action_group fun(spec: {id?: string, visible?: boolean, disabled?: boolean, actions: IslandPrefsAction[]}): IslandPrefsNode
---@field menu fun(spec: {id?: string, visible?: boolean, disabled?: boolean, label: string, actions: IslandPrefsAction[]}): IslandPrefsNode # Esc 关闭操作菜单。
---@field confirm fun(spec: {id?: string, visible?: boolean, disabled?: boolean, label: string, title: string, message: string, on_click: IslandActionId}): IslandPrefsNode # 点击按钮后弹出原生确认框，取消不触发动作。
---@field dialog fun(spec: {id?: string, visible?: boolean, disabled?: boolean, label: string, title: string, message: string, actions: IslandPrefsAction[]}): IslandPrefsNode # 原生对话框只列出可用动作，宿主另加取消按钮。
---@field detail fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, title: string, description?: string, children: IslandPrefsNode[]}): IslandPrefsNode # 可折叠的详情分节。
---@field section fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, title: string, description?: string, collapsible?: boolean, actions?: IslandPrefsAction[], children: IslandPrefsNode[]}): IslandPrefsNode
---@field row fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, title: string, description?: string, icon?: IslandSymbolName, badge?: IslandPrefsBadge, modified?: boolean, on_reset?: IslandActionId, trailing?: IslandPrefsNode}): IslandPrefsNode
---@field subview fun(spec: {title: string, on_close: IslandActionId, children: IslandPrefsNode[], footer_actions?: IslandPrefsAction[]}): IslandPrefsSubview # 草稿内不能嵌套托管设置。取消按钮复用 on_close；同一草稿重建时复用动作名或函数对象，切换编辑对象时更换。
---@field empty fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, icon: IslandSymbolName, title: string, description: string, primary_action?: IslandPrefsAction, quick_picks?: IslandPrefsAction[]}): IslandPrefsEmpty
---@field summary_strip fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, items: IslandPrefsMetricOptions[]}): IslandPrefsNode
---@field metric fun(spec: IslandPrefsMetricOptions): IslandPrefsNode
---@field filter_bar fun(spec: IslandPrefsLayout): IslandPrefsNode
---@field list fun(spec: IslandPrefsCollectionOptions): IslandPrefsNode
---@field table fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, columns: string[], rows: string[][]}): IslandPrefsNode
---@field sparkline fun(spec: IslandPrefsChart): IslandPrefsNode
---@field line_chart fun(spec: IslandPrefsChart): IslandPrefsNode
---@field bar_chart fun(spec: IslandPrefsChart): IslandPrefsNode # 柱条从零基线向正负两侧延伸。
---@field key_value fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, label: string, value: string, icon?: IslandSymbolName}): IslandPrefsNode
---@field status fun(spec: IslandPrefsBadgeOptions): IslandPrefsBadge
---@field loading fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, title?: string, message?: string, action?: IslandPrefsAction}): IslandPrefsNode
---@field error fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, title: string, message?: string, action?: IslandPrefsAction}): IslandPrefsNode
---@field progress fun(spec: IslandPrefsMeterOptions): IslandPrefsMeter
---@field meter fun(spec: IslandPrefsMeterOptions): IslandPrefsMeter
---@field badge fun(spec: IslandPrefsBadgeOptions): IslandPrefsBadge
---@field callout fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, title: string, tone?: IslandPrefsTone, message?: string, action?: IslandPrefsAction}): IslandPrefsNode
---@field island_preview fun(spec: IslandPrefsPreview): IslandPrefsNode
---@field image fun(spec: {id?: string, visible?: boolean, disabled?: boolean, bytes: string, alt?: string}): IslandPrefsNode # alt 为读屏名称，默认“图片”。
---@field avatar fun(spec: {id?: string, visible?: boolean, disabled?: boolean, bytes: string, alt?: string}): IslandPrefsNode # 居中裁成圆形，读屏名称默认“头像”。
---@field qrcode fun(spec: {id?: string, visible?: boolean, disabled?: boolean, value: string, alt?: string}): IslandPrefsNode # value 为非空 UTF-8 文本，读屏名称默认“二维码”。
---@field collection fun(spec: IslandPrefsCollectionOptions): IslandPrefsNode
---@field entity_item fun(spec: IslandPrefsEntityOptions): IslandPrefsEntity
---@field template_picker fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, items: IslandPrefsTemplate[], on_select: IslandActionId}): IslandPrefsNode
---@field setting fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, key: string}): IslandPrefsNode
---@field settings_section fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, keys?: string[], title?: string}): IslandPrefsNode
---@field action fun(spec: {id?: string, visible?: boolean, disabled?: boolean, label: string, icon?: IslandSymbolName, style?: IslandPrefsActionStyle, loading?: boolean, on_click: IslandActionId}): IslandPrefsAction
---@field secret fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, label: string, has_value: boolean, masked_hint?: string, placeholder?: string, on_change: IslandActionId, on_clear: IslandActionId}): IslandPrefsNode # 文字选项仅用于标签。替换、清除只转投同名同类的凭据动作。两者失败均撤销后续排队动作，回调和同步 view 错误只显示摘要。
---@field range_pair fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, low: number, high: number, min?: number, max?: number, step?: number, unit?: string, on_change: IslandActionId, on_reset?: IslandActionId}): IslandPrefsNode
---@field toggle fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, value: boolean, label?: string, on_change: IslandActionId}): IslandPrefsNode
---@field slider fun(spec: IslandPrefsNumber): IslandPrefsNode
---@field number fun(spec: IslandPrefsNumber): IslandPrefsNode
---@field select fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, value: string|integer, options: {value: string|integer, label: string}[], label?: string, on_change: IslandActionId}): IslandPrefsNode
---@field search_select fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, value?: string|integer, options: {value: string|integer, label: string}[], searchable?: boolean, label?: string, on_change: IslandActionId}): IslandPrefsNode # 默认本地搜索；省略 value 表示未选择。选项值唯一，选中后回传单值。
---@field multiselect fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, value: (string|integer)[], options: {value: string|integer, label: string}[], searchable?: boolean, label?: string, on_change: IslandActionId}): IslandPrefsNode # 默认本地搜索；选项值和已选值各自唯一。批量操作仅影响匹配项，按 options 顺序回传全部已选值。
---@field text fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, value: string, placeholder?: string, validation_error?: string, label?: string, on_change?: IslandActionId}): IslandPrefsNode # 省略 on_change 时只显示原文；提供后可展开编辑。selectable 控制展示文字。
---@field textarea fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, value: string, label?: string, placeholder?: string, on_change: IslandActionId}): IslandPrefsNode # Enter 换行，失焦提交。
---@field time_picker fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, value: string, label?: string, placeholder?: string, on_change: IslandActionId}): IslandPrefsNode # 24 小时制 HH:MM，空串表示未选择。
---@field file_picker fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, value: string, label?: string, placeholder?: string, directory?: boolean, on_change: IslandActionId}): IslandPrefsNode # 选择单个文件（directory = true 时为文件夹）后返回路径。同一命名字段可跨失焦重建；取消、曾隐藏或禁用、切换草稿或路径被外部修改后不写入。
---@field tags fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, value: (string|number)[], label?: string, on_change: IslandActionId}): IslandPrefsNode
---@field color fun(spec: {id?: string, visible?: boolean, disabled?: boolean, font?: string, font_size?: number, selectable?: boolean, value: string, presets?: string[], label?: string, on_change: IslandActionId}): IslandPrefsNode

---@class IslandPositionRect
---@field x number
---@field y number
---@field width number
---@field height number

---@class IslandPositionTarget
---@field id integer # Session-local. 0 is the Dock.
---@field kind "dock"|"detached"
---@field home IslandPositionRect # Host layout before temporary positioning, in monitor-local DIP.
---@field work_area IslandPositionRect # Monitor-local DIP.
---@field monitor IslandPositionRect # Desktop pixel bounds divided by this monitor's scale.
---@field scale number # Physical pixels per DIP.
---@field edge? "top"|"bottom"|"left"|"right" # Absent for free placement.
---@field pinned boolean
---@field compact boolean
---@field hovered boolean
---@field dragging boolean
---@field movable boolean # Submit only if true, even when compact.

---@class IslandPositionContext
---@field revision integer
---@field targets IslandPositionTarget[]

---@class IslandTemporaryPosition
---@field id integer
---@field x number # Top left in monitor-local DIP.
---@field y number

---@class IslandPositioning
---@field on_context fun(callback: fun(context: IslandPositionContext)): boolean # Exclusive until retirement or watchdog revocation.
---@field place fun(revision: integer, positions: IslandTemporaryPosition[]): boolean # Queue a full snapshot. Omitted movable targets return home.
---@field restore fun(revision: integer): boolean # Same as place(revision, {}).

---@class IslandThemeSpring
---@field response number # 固有周期（秒），正数。
---@field damping number # 阻尼比，正数；1 为临界阻尼。

---@class IslandThemeSprings
---@field morph_elastic? IslandThemeSpring
---@field morph_expand? IslandThemeSpring # 展开与迁入展开体。
---@field morph_anchor? IslandThemeSpring
---@field morph_retarget? IslandThemeSpring
---@field morph_merge? IslandThemeSpring
---@field morph_collapse? IslandThemeSpring # 收起、迁回锚点和独立退场。
---@field digit? IslandThemeSpring
---@field content? IslandThemeSpring
---@field micro? IslandThemeSpring
---@field menu? IslandThemeSpring
---@field focus? IslandThemeSpring
---@field drag? IslandThemeSpring
---@field hidden_reveal? IslandThemeSpring
---@field blur_exit? IslandThemeSpring
---@field content_exit? IslandThemeSpring
---@field expand_fadeout? IslandThemeSpring # 展开独有内容淡出。
---@field press? IslandThemeSpring
---@field button_press? IslandThemeSpring
---@field idle_pulse? IslandThemeSpring
---@field wheel? IslandThemeSpring
---@field reduced_morph? IslandThemeSpring
---@field reduced_content? IslandThemeSpring
---@field reduced_micro? IslandThemeSpring

---@class IslandThemeTransitions
---@field max_speed_dip? number # 几何弹簧速度上限，默认 4000 DIP/s；0 取消限速。
---@field max_speed_normalized? number # 归一化弹簧速度上限，默认 15/s；0 取消限速。
---@field expand_tail_start? number # 开始加速时已走过的展开周期比例，0..1。
---@field expand_tail? number # 非负二次加速系数；0 关闭加速。
---@field collapse_speed? number # 收起速度倍率，正数。
---@field expanded_delay_ms? number # 非负，可等于或超过展开周期。
---@field activity_delay_ms? number # 非负。
---@field blur_delay_ms? number # 非负。
---@field idle_delay_ms? number # 非负。
---@field spinner_period_ms? number # 转一圈的周期，正数。
---@field sweep_period_ms? number # 不确定进度条往返一次的周期，正数。
---@field expanded_scale? number # 正数。
---@field activity_scale? number # 正数。
---@field activity_exit_scale? number # 正数。
---@field fade_scale? number # 正数。
---@field blur_scale? number # 正数。
---@field activity_blur? number # 非负，单位 DIP。
---@field activity_exit_blur? number # 非负，单位 DIP。
---@field blur? number # 非负，单位 DIP。

---@class IslandThemeExpandedLayout
---@field width? number # Default width; an explicit Expanded width takes precedence.
---@field height? number
---@field padding_x? number
---@field padding_y? number
---@field header_height? number # 非负 DIP。0.4.16 起 S 的 0 按缺省处理；M/L/XL 设 0 仍省去顶行与行距。
---@field column_gap? number
---@field row_gap? number
---@field leading_width? number
---@field trailing_min_width? number
---@field trailing_max_width? number

---@class IslandThemeLayout
---@field idle_width? number
---@field idle_height? number
---@field dock_reserve? number # Total horizontal Dock reserve in DIP. Omit for the adaptive 288 DIP default; 0 keeps only work-area margins.
---@field detached_reserve? number # Total horizontal Detached Blob reserve in DIP. Omit for the adaptive 96 DIP default; 0 keeps only work-area margins.
---@field compact_min_width? number
---@field compact_max_width? number
---@field compact_empty_width? number
---@field compact_height? number # Also the width on a vertical edge.
---@field compact_padding_x? number # Overrides optical padding at both ends.
---@field compact_padding_y? number
---@field compact_gap? number
---@field slot_max_width? number # Per horizontal Compact Slot.
---@field segment_inset? number
---@field segment_gap? number # Between Segment hit areas.
---@field segment_min_width? number
---@field segment_padding_x? number
---@field segment_padding_y? number
---@field segment_slot_gap? number # Between leading and trailing inside a Segment.
---@field minimal_width? number
---@field minimal_height? number
---@field minimal_padding_x? number
---@field minimal_padding_y? number
---@field vertical_min_height? number
---@field vertical_segment_min_height? number
---@field vertical_segment_max_height? number
---@field vertical_padding_x? number
---@field vertical_padding_y? number
---@field attachment_gap? number # Also applies to Transient anchored to Dock or Activity.
---@field transient_gap? number # Pointer or external screen rectangle.
---@field s? IslandThemeExpandedLayout
---@field m? IslandThemeExpandedLayout
---@field l? IslandThemeExpandedLayout
---@field xl? IslandThemeExpandedLayout

---@class IslandThemeTypography
---@field font? string # DirectWrite 使用完整字族名；超过 31 个 UTF-16 单元时仅原生 EDIT 回退至 Segoe UI。
---@field font_size? number # 正数，DIP；与角色 font_scale 互斥。
---@field font_scale? number # 正数，按原字号缩放；全局 font_scale 另乘一次。
---@field font_weight? integer # 1..1000
---@field line_height? number # 正数，DIP；省略时按原行高与字号之比计算。
---@field tracking? number # 字距，em，可为负数；原生编辑时由系统排版。

---@alias IslandThemeSurface IslandRawColor|IslandView # 仅接受纯色或无滚动、无悬停回调的 ui.canvas。

---@class IslandThemeStates
---@field height? number
---@field radius? number
---@field background? IslandThemeSurface
---@field hover? IslandThemeSurface
---@field pressed? IslandThemeSurface

---@class IslandThemeButtonAppearance
---@field background? IslandThemeSurface
---@field hover? IslandThemeSurface
---@field pressed? IslandThemeSurface
---@field selected? IslandThemeSurface
---@field disabled? IslandThemeSurface
---@field loading? IslandThemeSurface
---@field foreground? IslandRawColor
---@field selected_foreground? IslandRawColor # 0.4.15 起。选中态默认前景。
---@field disabled_foreground? IslandRawColor
---@field border? IslandRawColor # 选中描边
---@field border_width? number

---@class IslandThemeButtonBounds: IslandThemeButtonAppearance
---@field edge? IslandRawColor # 悬停、按压和选中时的内边线。省略用明暗双线，指定纯色用单线，完全透明时关闭；不影响选中描边。

---@class IslandThemeButton: IslandThemeButtonAppearance
---@field height? number
---@field radius? number
---@field bounds? IslandThemeButtonBounds # 0.4.16 起。仅用于 coverage = "bounds"，缺项逐字段继承按钮外观；不支持 height、radius。

---@class IslandThemeSegmented: IslandThemeStates
---@field fill? IslandThemeSurface # 跟随选中项移动
---@field disabled? IslandThemeSurface
---@field foreground? IslandRawColor
---@field selected_foreground? IslandRawColor # 0.4.15 起。选中项标签色。
---@field disabled_foreground? IslandRawColor
---@field label_padding? number

---@class IslandThemeTrack: IslandThemeStates
---@field width? number
---@field fill? IslandThemeSurface
---@field thumb? IslandThemeSurface
---@field thumb_size? number # 拨钮或滑块定位点的直径
---@field thumb_radius? number

---@class IslandThemeProgress
---@field height? number
---@field radius? number
---@field gap? number
---@field background? IslandThemeSurface
---@field buffer? IslandThemeSurface
---@field fill? IslandThemeSurface

---@class IslandThemeRing
---@field size? number
---@field stroke_width? number
---@field round? boolean
---@field background? IslandThemeSurface
---@field fill? IslandThemeSurface

---@class IslandThemeMenu
---@field width? number
---@field row_height? number
---@field radius? number
---@field padding? number
---@field background? IslandRawColor
---@field foreground? IslandRawColor
---@field hover? IslandRawColor
---@field pressed? IslandRawColor
---@field border? IslandRawColor
---@field border_width? number

---@class IslandThemeControls
---@field button? IslandThemeButton
---@field segmented? IslandThemeSegmented
---@field toggle? IslandThemeTrack
---@field progress? IslandThemeProgress
---@field slider? IslandThemeTrack
---@field ring? IslandThemeRing
---@field gauge? IslandThemeRing
---@field spinner? IslandThemeRing
---@field menu? IslandThemeMenu
---@field focus? {color?:IslandRawColor,width?:number,offset?:number}
---@field editor? {background?:IslandRawColor,foreground?:IslandRawColor,placeholder?:IslandRawColor} # 阅读态和 editor_composite 合成时保留背景 alpha；独立显示或回退时 Win32 EDIT 使用不透明 RGB 底色。

---@alias IslandThemeTexture string|{ bytes: string }|IslandImageResource # 文件路径、编码图片字节或 ui.image_source 资源。前两种独立于 View 图片预算。

---@alias IslandThemeColorPair {fill: IslandRawColor, on_fill: IslandRawColor} # 底色与配套前景。

---@class IslandThemePalette
---@field surface IslandThemeColorPair # 根底面的 fill 必须不透明，对应 HLSL 的 theme_base。
---@field neutral? IslandThemeColorPair
---@field accent? IslandThemeColorPair
---@field positive? IslandThemeColorPair
---@field warning? IslandThemeColorPair
---@field destructive? IslandThemeColorPair
---@field text? {secondary?: IslandRawColor, tertiary?: IslandRawColor, disabled?: IslandRawColor}
---@field icon? IslandRawColor
---@field divider? IslandRawColor
---@field focus? IslandRawColor

---@class IslandThemeAdaptContext
---@field mode "light"|"dark"
---@field usage IslandColorUsage
---@field surface "surface"|IslandLocalSurface # surface 指根底面。

---@class IslandThemeAdaptRule
---@field opaque? boolean # 默认 false；true 使非全透明画刷不透明。
---@field min_contrast? number # 1–21。默认 text 为 4.5，icon、series、stroke 为 3，其余为 1。
---@field saturation? number # 非负饱和度倍率，默认 1。
---@field brightness? number # 非负亮度倍率，默认 1。

---@class IslandThemeSpec
---@field appearance? "system"|"light"|"dark" # 0.4.15 起。默认 system。
---@field palette? {light?: IslandThemePalette, dark?: IslandThemePalette} # 0.4.15 起。system 需两套，固定外观只需对应一套。可与 material、composite、passes 同用。
---@field adapt? fun(ctx: IslandThemeAdaptContext): IslandThemeAdaptRule? # 0.4.15 起。需 palette；仅 apply 时按外观、用途和底面枚举，nil 沿用默认规则。
---@field uniforms? number[][] # float4 rows, read as theme_uniforms[0..n-1] at b1.
---@field textures? IslandThemeTexture[] # 最多 124 项，依次绑定到 theme_texture0、theme_texture1 等（t4 起）。
---@field passes? string[] # Post-processing HLSL, each defines float4 post(float4 pos : SV_Position) : SV_Target.
---@field history? boolean # Previous result of this surface at t2.
---@field backdrop? boolean # Request desktop pixels at t3.
---@field overlays? boolean # Also run the shader on the focus ring and menu.
---@field editor_composite? boolean # 将激活中的原生正文编辑框（含选区和光标）合入 content 正文切片。默认关闭。
---@field material? string # HLSL: float4 material(IslandSurface s)，返回预乘 RGBA。有 palette 时材质自行合成 s.background。
---@field composite? string # HLSL: float4 composite(float4 pos : SV_Position) : SV_Target.
---@field animated? boolean # Advance theme_time while visible.
---@field pointer? boolean # Supply theme_pointer in cluster-local DIP.
---@field ignore_reduced_motion? boolean
---@field colors? table<IslandRawColor, IslandRawColor> # 无 palette 时按完整 RGBA 精确替换普通纯色。
---@field font? string # DirectWrite 使用完整字族名；超过 31 个 UTF-16 单元时仅原生 EDIT 回退至 Segoe UI。
---@field font_scale? number # 字号与行高的全局正倍率；有 palette 时叠乘 Windows 文字缩放。
---@field font_weight? integer # 1..1000
---@field typography? table<IslandTextStyle, IslandThemeTypography> # 按字号角色覆盖排版。
---@field control_scale? number
---@field button_height? number # DIP
---@field button_radius? number # DIP
---@field controls? IslandThemeControls # 分别设置各类控件的度量、颜色和画布表面。尺寸使用 DIP。
---@field divider? IslandRawColor # Segment separator color.
---@field divider_width? number # DIP
---@field layout? IslandThemeLayout # Layout dimensions and spacing in DIP.
---@field radius? number # Capsule corner radius, DIP.
---@field expanded_radius? number # DIP
---@field exponent? number # Capsule L-n exponent, n >= 1.
---@field expanded_exponent? number
---@field shape? IslandPoint[] # 胶囊 Blob 的闭合多边形，顶点坐标在 0..1 内，支持凹多边形。0.4.16 起也用于侧边 Compact 读数。
---@field expanded_shape? IslandPoint[] # 展开体独立的归一化多边形；省略时保留圆角轮廓。
---@field hover_scale? number # 任务栏默认不放大；显式设置后，Idle 和单单元胶囊在实测可点击空隙内缩放。
---@field press_scale? number
---@field motion_scale? number # Animation speed multiplier.
---@field springs? IslandThemeSprings # 每项同时提供正数 response 和 damping。
---@field transitions? IslandThemeTransitions
---@field micro? IslandThemeSpring
---@field press? IslandThemeSpring

---@class IslandTheme
---@field apply fun(spec: IslandThemeSpec): boolean # Replace the complete theme. Compilation errors raise before publication.
---@field update fun(uniforms: number[][]): boolean # Replace all float4 rows without recompiling or restarting motion.
---@field reset fun(): boolean # Withdraw this generation's candidate. Auto mode requires current ownership.

---A failed top-level load, require or execution stops this generation. Reload to retry.
---Ordinary callback errors are recoverable. A C++ exception reaching the host as
---LuaJIT's bare runtime error stops the generation, even during a preview.
---@class Island
---@field ui IslandUI
---@field prefs IslandPrefs
---@field storage IslandStorage
---@field secrets IslandSecrets
---@field notifications IslandNotifications
---@field positioning IslandPositioning # Host 0.4.13+.
---@field theme IslandTheme # Host 0.4.14+.
---@field log IslandLog
---@field settings table<string, any> # Only declared keys, with validated overrides applied to Header defaults.
island = {}

---Registers callbacks on the plugin thread. Mount runs only while its preference page is selected.
---@param spec IslandPreferences
function island.preferences(spec) end

---Open this plugin's settings from a control action or Alert on_click (host 0.4.2+).
---Shares one request per user action with notification activation. Returns immediately.
function island.open_settings() end

---Returns real Activity/Alert views without publishing them. Return nil for an unsupported Channel.
---@param callback IslandPreviewCallback
function island.preview(callback) end

---宿主自动为正在发布的活动提供展开或收起入口。使用稳定的 id 保留用户绑定。
---@param spec IslandActivitySpec
---@return IslandActivity
function island.activity(spec) end

---0.4.13 起，在岛上控件、提醒 on_click 或快捷命令的同步回调中展开本插件正在发布的活动。
---与 ctx:expand 和直达临时岛共用一次展开机会，已展开时不会收起。
---从列表进入编辑页可先 set 再展开，让当前页的 autofocus 编辑框借用焦点。
---@param activity IslandActivity
function island.expand(activity) end

---在入口初始化期间一次注册 Header 中的全部自定义操作。切换活动无需注册。
---@param callbacks table<string, fun(ctx: IslandCommandContext)>
function island.commands(callbacks) end

---查询本插件声明的命令；无法据此判断 Windows 是否注册成功。
---@param id string
---@return string? # 已启用的配置组合键；未设置或已停用时返回 nil。
function island.command_hotkey(id) end

---@param spec IslandAlertSpec
---@return IslandAlert
function island.alert(spec) end

---发布临时岛。默认在指针旁显示胶囊，接受新发布时替换原临时岛。
---@param spec IslandTransientSpec
---@return IslandTransient
function island.transient(spec) end

---0.4.7 起，按采样时刻创建不可变时钟快照。重用同一快照不会重置时间基准。
---@param spec {position_ms: number, rate?: number} # rate 为非负倍率，默认 1，0 表示暂停。
---@return IslandClock
function island.clock(spec) end

---@param ms number
---@param fn fun()
---@return IslandSubscription
function island.after(ms, fn) end

---@param ms number
---@param fn fun()
---@return IslandSubscription
function island.every(ms, fn) end

---确认是进程句柄时，退出只回调一次。事件等其他句柄在有信号时可重复回调，直到取消。
---@param handle IslandHandle # Waitable Win32 handle.
---@param fn fun()
---@return IslandSubscription
function island.wait(handle, fn) end

---Unsubscribes before the first callback, even if the callback fails.
---Cancel the subscription to stop waiting early. The caller owns the original handle.
---@param handle IslandHandle # Waitable Win32 handle.
---@param fn fun()
---@return IslandSubscription
function island.wait_once(handle, fn) end

---@overload fun(event: "settings", fn: fun(settings: table)): IslandSubscription
---@overload fun(event: "unload", fn: fun()): IslandSubscription
---@overload fun(event: "presentation", fn: fun(id: string, p: IslandPresentation?)): IslandSubscription
---@param event string
---@param fn fun(payload: string?) # post(NULL, 0) delivers nil. A non-null empty payload delivers "".
---@return IslandSubscription
function island.on(event, fn) end

---@param path string
---@return string # Absolute DLL path in this generation's shadow directory.
function island.native(path) end

---@return lightuserdata # const IslandApi* from island.h.
function island.native_api() end

---@return integer # Generation-tagged IslandPlugin, exactly representable as a Lua number.
function island.native_handle() end
