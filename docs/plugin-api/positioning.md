# 常驻胶囊临时定位

`@api 1`，`@min_host 0.4.13`。插件在同一份快照中决定哪些胶囊参与、怎样协调、何时归位。宿主负责校验、边界、动画和命中。不会改变用户的停靠边、显示器或分组记录。临时岛使用自己的[首发锚点](publication.md#transient)。

例如，以下策略只移动顶部的紧凑胶囊，横坐标不变。停用后恢复原位。

```lua
local api = island.positioning
local acquired = api.on_context(function(ctx)
    local points = {}
    for _, t in ipairs(ctx.targets) do
        if t.movable and t.edge == "top" then
            points[#points + 1] = {id = t.id, x = t.home.x, y = t.home.y + 48}
        end
    end
    api.place(ctx.revision, points)
end)
assert(acquired, "已有插件接管临时定位")
```

## 快照

`island.positioning.on_context(fn)` 申请全桌面唯一的定位权。成功返回 `true`，随后在插件线程收到首份快照。重复注册或已有持有者返回 `false`。需要交接时，先停用原插件，再重载新插件。停用、重载、代次失败或看门狗报告卡死时撤销旧代的位置和权限。

`ctx.revision` 是整批版本，`ctx.targets` 是目标数组。只有布局、屏幕或交互条件变化才推送新版，中间快照可以合并。动画插值和插件自己的落点不会直接触发回调。目标不含插件身份、Activity 内容或持久化记录。

| 字段 | 含义 |
| --- | --- |
| `id`、`kind` | `0` 为 `"dock"`；`"detached"` 是一个脱离分组，标识仅在本次会话中有效。用标识关联，勿使用数组下标 |
| `home`、`work_area` | 宿主排出的原位与工作区，均为本屏局部 DIP。矩形字段为 `x, y, width, height` |
| `monitor`、`scale` | 屏幕的桌面物理像素矩形除以本屏比例。桌面像素 `px` 转局部坐标：`px / t.scale - t.monitor.x`，纵轴同理。副屏原点可为负 |
| `edge` | `"top"`、`"bottom"`、`"left"`、`"right"` 或自由停放的 `nil` |
| `pinned`、`compact`、`hovered`、`dragging` | 固定位置、紧凑状态、指针悬停、正在拖动 |
| `movable` | 当前是否接受新位置。任务栏、固定顶栏、黑条、展开、按压等受保护，以此字段为准 |

## 提交与撤销

- `place(revision, points)` 提交**完整**的临时位置数组，每项 `{id, x, y}` 指定当前屏幕内的左上角 DIP。一个目标只能出现一次。漏掉的可移动目标归位；受保护的目标不能提交，交互结束后按新快照重算。
- 宿主按提交时的 `home` 保存临时位移。展开和收起改变宽度时，居中的 Dock 仍向两侧伸缩，靠角的 Dock 仍从固定端生长。观察外部窗口的插件宜在展开期间保持原屏订阅，仅用 `movable` 决定能否提交，避免重订时把尚未就绪的结果当作障碍已消失。
- `restore(revision)` 等价于 `place(revision, {})`。外部事件及一次性计时器应使用最新快照；不能把旧坐标换上新版本继续提交。
- 返回 `true` 表示入队，不是落地确认。旧版本或无权提交返回 `false`；非法数字或稀疏数组等格式错误抛出 Lua 错误。宿主只消费最新结果，复核代次、版本和实时状态。左上角按工作区内边距 `8 DIP` 钳制。与其他胶囊及受保护轮廓预留 `16 DIP`；目标失效、重复、受保护或落点冲突时整批丢弃。
- 外部信息由插件自行采集。原生线程只用 [`IslandApi::post`](native.md) 通知插件线程，按事件重算，不要按帧提交。
