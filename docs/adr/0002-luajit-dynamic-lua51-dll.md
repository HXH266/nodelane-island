# 使用 LuaJIT，并以 lua51.dll 动态链接

插件运行时选用 LuaJIT。插件可在单个 `.lua` 文件中用 `ffi.cdef` 声明并调用 Win32 API 或第三方 C DLL，无需编译。宿主通过 mlua 以 **dylib** 方式链接 `lua51.dll`（`LUA_LINK=dylib`，**不启用 `vendored`**），因为 Windows 上 Lua C 模块按 DLL 名绑定符号：若宿主静态内嵌 LuaJIT，`require` 进来的 C 模块会绑定到另一份 `lua51.dll`，形成两套运行时并崩溃。

## Considered Options

- **Lua 5.4（mlua vendored）**：有原生整数、`utf8` 库与更新的语义，但没有 FFI，调用 C 必须先写并编译 C 模块，违背“极度简单”。
- **LuaJIT 静态内嵌**：分发少一个文件，但彻底丧失 Lua C 模块生态。

## Consequences

- 插件语义是 Lua 5.1（+ LuaJIT 扩展）：无 `//` 整除，UTF-8 工具由插件自带，64 位整数用 FFI `int64_t`。
- 构建将 LuaJIT 2.1 固定在 `third_party/luajit`，经 `msvcbuild.bat`（动态 UCRT `/MD`）产出 `lua51.dll`/`lua51.lib`；`.cargo/config.toml` 统一注入 `LUA_INC`、`LUA_LIB`、`LUA_LIB_NAME=lua51`、`LUA_LINK=dylib`。`island-script` 的构建脚本将 DLL 复制到 `island.exe` 旁和 `deps`，向 Cargo 注册链接搜索目录，测试不依赖全局 `PATH` 或 `pkg-config`。
- `island.exe`、`lua51.dll` 与插件 C 模块统一使用动态 UCRT（`/MD`），避免跨模块传递 `FILE*` 时 CRT 堆与句柄表分裂。
- mlua 默认的安全模式会禁止加载 C 模块与 `ffi`，必须用 `Lua::unsafe_new_with` 创建 VM（见 ADR-0003）。
