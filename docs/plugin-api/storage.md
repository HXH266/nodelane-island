# 插件数据存储

用 `island.storage` 保存笔记、历史记录、缓存和上次打开的页面。键无需在 Header 声明。用户可调整的选项用 [Settings](preferences/index.md)，令牌和密码用 [本机凭据](preferences/storage.md)。插件数据以明文保存。

仍用 `@api 1`。发布依赖此接口的插件时，在 [Header](header.md) 中用 `@min_host` 声明支持该接口的最低宿主版本。

```lua
local db = island.storage
local last_page = db.get("last_page", 1)
db.set("last_page", last_page + 1)

db.set_many({
    ["note:1"] = { title = "购物", items = { "茶", "牛奶" } },
    ["note:2"] = { title = "周末", done = false },
})
for _, key in ipairs(db.keys("note:")) do
    island.log.info(key, db.get(key).title)
end
```

## 方法

| 调用 | 结果 |
| --- | --- |
| `get(key, default?)` | 读取值。缺失时原样返回 `default`，省略为 `nil`。已有的 `false` 会保留 |
| `has(key)` | 键是否存在 |
| `set(key, value)` | 写入或替换整个值 |
| `set_many(values)` | 字符串键表中的所有项在同一事务内写入。任一项失败则整批回滚 |
| `delete(key)` | 键存在并已删除时返回 `true`，否则返回 `false` |
| `keys(prefix?)` | 返回按 UTF-8 字节升序排列的键数组。省略前缀时列出全部；区分大小写，`%` 和 `_` 无特殊含义 |
| `clear()` | 清空当前插件身份下的所有键 |

键为 UTF-8 字符串。值支持布尔值、有限数字、UTF-8 字符串、字符串键表和从 1 开始的连续数组，可嵌套。读取表会得到新副本，修改后需再次写入。每条历史记录单独用一个键，更新时只需写回这一条。

`nil`、循环引用、混合键表、稀疏数组和其他无法表示的值会抛出 Lua 错误。删除请用 `delete`。读写失败也会抛错，可用 `pcall` 处理；`get` 的默认值只用于键不存在的情况。

## 生命周期

首次调用时，宿主在插件线程打开独立的 SQLite 数据库。操作同步完成，批量写入用 `set_many`。请在数据变化时保存；开始卸载后旧代无法再访问存储，包括 `unload` 回调。

同 ID 的受管插件按签名公钥区分，开发源码按入口绝对路径区分。重启、热重载、同签名升级和切换插件源保留数据。换签或移动开发入口会使用独立存储。与凭据一样，这种隔离只防误用，插件仍是[受信任的进程内代码](../adr/0003-trusted-in-process-plugins.md)。

卸载插件默认保留数据。勾选「同时清除插件数据」只删除该签名和 ID 对应的存储，设置和凭据仍保留。清除失败时宿主报告错误，不会在后续扫描中重试。

[API 目录](index.md) · [卸载与交接](runtime.md#卸载与交接)
