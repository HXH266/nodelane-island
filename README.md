<p align="center">
  <a href="https://island.nodelane.net/">
    <picture>
      <source media="(prefers-reduced-motion: no-preference)" srcset="docs/images/dock.webp">
      <img src="docs/images/banner.webp" width="880" alt="NodeLane Island — Windows 11 / 10 桌面灵动岛，音乐、倒计时和天气并排显示">
    </picture>
  </a>
</p>

<div align="center">
  <p>
    <a href="https://github.com/Wy2926/nodelane-island/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/Wy2926/nodelane-island?style=for-the-badge&amp;labelColor=1f2937&amp;color=3b82f6"></a>
    <a href="https://github.com/Wy2926/nodelane-island/releases"><img alt="GitHub Downloads" src="https://img.shields.io/github/downloads/Wy2926/nodelane-island/total?style=for-the-badge&amp;labelColor=1f2937&amp;color=16a34a"></a>
    <a href="#安装"><img alt="Windows 11 / 10 x64" src="https://img.shields.io/badge/Windows-11%20%2F%2010%20x64-0078d6?style=for-the-badge&amp;labelColor=1f2937"></a>
    <a href="#从源码构建"><img alt="Rust" src="https://img.shields.io/badge/Rust-c85222?style=for-the-badge&amp;logo=rust&amp;logoColor=white"></a>
    <a href="#插件开发"><img alt="LuaJIT 2.1" src="https://img.shields.io/badge/LuaJIT-2.1-3157be?style=for-the-badge&amp;labelColor=1f2937&amp;logo=lua&amp;logoColor=white"></a>
    <a href="docs/plugin-api/index.md"><img alt="Plugin API v1" src="https://img.shields.io/badge/Plugin%20API-v1-8b5cf6?style=for-the-badge&amp;labelColor=1f2937"></a>
  </p>

**NodeLane Island 是 Windows 桌面上的灵动岛，把音乐、计时和天气收进一条胶囊。**

点击展开，拖出单独停放，拖回就能融合。内容由插件提供，可在[插件商店](https://island.nodelane.net/#plugins)按需安装。

[**下载**](https://github.com/Wy2926/nodelane-island/releases/latest) | [官网](https://island.nodelane.net/) | [使用指南](docs/usage.md) | [插件开发](#插件开发) | [反馈](https://github.com/Wy2926/nodelane-island/issues) | [Code signing policy](#code-signing-policy)

</div>

## 界面预览

点歌名展开播放控制，点气温看逐时预报。装好「划词翻译」后，选中文字，点光标旁的「译」查看译文。

![插件界面：正在播放的媒体控制、天气的逐时预报、计时器的暂停与加时、划词翻译的原文和译文](docs/images/plugins.webp)

把计时器拖到手边，它的提醒也会跟过来。计时器和停靠区的音乐可以同时展开。想放回去时，拖近停靠区，看到两者相连后松手。[在官网试试拖动与融合 →](https://island.nodelane.net/#liquid)

## 安装

**Windows 11 x64 或 Windows 10 22H2 x64（Build 19045）。** 仅为当前用户安装，无需管理员权限。

1. 从[官网](https://island.nodelane.net/#get)或 [GitHub Releases](https://github.com/Wy2926/nodelane-island/releases/latest) 下载并核对 SHA-256。运行 `*-setup.exe`，或解压[免安装版](docs/distribution.md#免安装版zip)后启动 `island.exe`。
2. 点击系统托盘的黑白 **N**，进入「插件商店」，找到需要的插件并点击「安装」。安装版全新安装后首次启动还可勾选多个插件，点击「安装所选」。已有本地插件包时，可将一个或多个 `.island` 文件拖到岛上或偏好窗口，确认后安装。
3. 到「已安装插件」调整设置。支持快捷命令的插件可在详情的「快捷键」页设置组合键。

![插件商店首次安装示例：勾选计时器和专注时钟，点击右下角的「安装所选」](docs/images/discover.webp)

在「关于」检查应用更新，在「已安装插件 → 可更新」管理插件更新。要保留某个插件的当前版本，可在该插件的设置中关闭「自动更新」。详见[安装、升级与卸载](docs/distribution.md)和[隐私政策](https://island.nodelane.net/policy.html#privacy)。

## 常用操作

- **移动**：左键拖出单个活动，右键或 `Alt` + 左键拖动整条胶囊。停靠区和拖出的胶囊都能自由停放，也可吸附到屏幕边缘或底部任务栏。
- **展开与收起**：点击活动展开，点击岛外收起。可在「快捷键」中为常用活动设置组合键。
- **减少打扰**：在「首页」设置自动隐藏、全屏避让和截图中隐藏，在「通知与提醒」调整提醒音。
- **[切换主题](docs/usage.md#切换主题)**：安装主题插件后，在「首页 → 交互与动效 → 主题」选择使用的外观，随时可以切回内置主题。

[停靠与隐藏](docs/usage.md#调整停靠区) · [快捷键](docs/usage.md#快捷键) · [提醒声音](docs/usage.md#提醒声音) · [插件管理](docs/usage.md#安装与更新插件)

## Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org).

目前仅在 [GitHub Actions](https://github.com/Wy2926/nodelane-island/actions/workflows/signpath.yml) 中测试 Windows 代码签名。**v0.4.13 正式下载包未使用 Windows 代码签名。** 应用内更新独立使用 Ed25519 验签。

[@Wy2926](https://github.com/Wy2926) 负责代码提交、审核外部贡献和手动批准正式签名。详见[代码签名政策](https://island.nodelane.net/policy.html)及[隐私政策](https://island.nodelane.net/policy.html#privacy)。

## 插件开发

一个 [`.lua` 文件](https://github.com/Wy2926/nodelane-island-plugin/blob/main/sdk/examples/my-status.lua)就能写插件，宿主负责布局和动效。在宿主仓库根目录运行：

```powershell
git clone https://github.com/Wy2926/nodelane-island-plugin.git ..\island-plugins
```

按[运行第一个插件](https://github.com/Wy2926/nodelane-island-plugin/blob/main/docs/guide/index.md)启动「我的状态」，把「显示文字」从「就绪」改成「忙碌」，桌面和预览会一起更新。

教程假定宿主目录名为 `island`。如果使用默认克隆目录 `nodelane-island`，请将教程命令中的 `..\island` 换成 `..\nodelane-island`，并将插件仓库 `.luarc.json` 中的宿主 SDK 路径改为 `../nodelane-island/sdk/lua`。

- [开发指南](https://github.com/Wy2926/nodelane-island-plugin/blob/main/docs/index.md) · [可运行示例](https://github.com/Wy2926/nodelane-island-plugin/blob/main/docs/examples/index.md) · [随包模块](https://github.com/Wy2926/nodelane-island-plugin/blob/main/docs/modules/index.md) · [打包与发布](docs/design/plugin-publishing.md#打包与发布)
- [插件 API 参考](docs/plugin-api/index.md) · [主题与自定义 HLSL](docs/plugin-api/theme.md) · [HTTP 请求](docs/plugin-api/http.md) · [呈现模板](docs/plugin-api/views/presentation.md) · [偏好表单](docs/plugin-api/preferences/forms.md) · [Lua 声明](sdk/lua/island.d.lua) · [原生 ABI](sdk/include/island.h)

仅 Debug 或启用 `dev-tools` 的构建支持 `island --dev-plugins DIR`。指定[开发目录](docs/plugin-api/runtime.md#开发目录)后，保存源码即可热重载。正式版使用 `island-cli.exe` 打包后导入。

官方插件源公网只读。受邀开发者从[开发者平台下载 CLI](https://island-dev.nodelane.net/apps/island-cli)，按[提审流程](docs/design/plugin-publishing.md#开发者平台提审)提交新插件或新版，审核通过后由平台上架。

<details>
<summary>插件兼容性与 Windows 通知</summary>

插件沿用 `@api 1`。[临时岛](docs/plugin-api/publication.md#transient)的指针旁胶囊和[画布循环滚动](docs/plugin-api/views/canvas.md#循环滚动)要求 `@min_host 0.2.0`。使用[全幅背景](docs/plugin-api/views/canvas.md#全幅背景)或[滚动正文](docs/plugin-api/views/content.md#滚动正文)时声明 `@min_host 0.3.0`。使用[胶囊主体背景](docs/plugin-api/views/canvas.md#主体背景)或临时岛的可选锚点、直接展开和单根 View 时声明 `@min_host 0.4.10`。

使用[颜色引用与局部底面](docs/plugin-api/views/index.md#颜色与局部底面)、模板图、[`plain` 按钮](docs/plugin-api/views/controls.md#按钮)或[主题色板与适配规则](docs/plugin-api/theme.md#色板与适配规则)时声明 `@min_host 0.4.15`。业务插件只声明内容及颜色用途，宿主按主题和系统外观解析。

使用[整框按钮](docs/plugin-api/views/controls.md#整框按钮)、[网格分页](docs/plugin-api/views/navigation.md#网格分页)、[主题 `controls.button.bounds`](docs/plugin-api/theme-controls.md#整框按钮外观) 或 [HLSL 输入 `expanded_shape_mask`](docs/plugin-api/theme.md#动态输入与外观参数)时声明 `@min_host 0.4.16`，仍用 `@api 1`。省略 `coverage` 和 `grid` 时沿用普通按钮和手排页。

插件可用 [`island.notifications.watch`](docs/plugin-api/notifications.md) 接收指定应用的 Windows 通知变化。自 `0.4.7` 起也可订阅所有应用，自动跳过已有专属适配或指定接收方的来源。在「已安装插件」的插件设置中可切换接收范围。实验性监听不拦截系统横幅。

</details>

## 从源码构建

本仓库包含宿主、通用 SDK 和独立的 `island-cli.exe`，可以独立构建、测试和[分发](docs/distribution.md)。在 Windows 11 x64 上安装 Rustup、Visual Studio x64 C++ 工具与 Windows SDK，首次检出后在仓库根目录运行：

```powershell
git submodule update --init -- third_party/luajit
```

原地更换工具链时，先清理 `target/<profile>/build/island-luajit` 下的旧构建产物。

### 正式宿主

```powershell
cargo build --release --locked -p island -p island-preferences --bin island --bin island-preferences
```

`island.exe` 支持无参数启动、`--stats`（帧统计覆盖层）或传入一个本机 `.island` 文件的绝对路径。同目录放置 `lua51.dll` 和同一构建的 `island-preferences.exe`。后者仅在打开偏好时启动，关窗退出。

正式模式只按安装记录加载受管插件。发行包默认不带插件；发行方可通过 [`-Plugins`](docs/distribution.md#构建输入) 随附本地签名包，仅首次导入，卸载后不会自动装回。

## 本地开发与 CI

```powershell
cargo build --workspace --locked
cargo run --locked -p island -- --stats
cargo run --locked -p island -- --demo
```

在 `--demo` 中展开「便签」，点击[正文编辑框](docs/plugin-api/views/content.md#正文编辑框)即可输入。`Enter` 换行，「完成」或 `Ctrl+Enter` 提交并收起；正文只保留到本次演示结束。

提交前执行以下检查。核对 `island-core` 无依赖，`island-win` 与 `island-script` 互不依赖，宿主不依赖插件仓库。

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo tree --locked --workspace -e normal --depth 1 --no-dedupe
```

默认测试在 Windows 桌面会话中直接启动 `island.exe`：`desktop` 检查真实绘制、Placement 恢复与静止零帧，`plugins` 用隔离的 AppData 检查插件加载、Presentation 回调、热重载和卸载。两项都无需另加 feature。另见 [GPUI 偏好窗口测试与截图](docs/qa-checklist.md#nodelane-island-插件与偏好)。

`theme` 在隔离的子进程中加载[暮汐](docs/plugin-api/theme-example.md)，验证透明度、命中、展开与收起、停帧和撤销，另检查 HLSL 动态合成、纹理、多 Pass 与历史帧。设置 `ISLAND_EXPORT_THEME_FRAMES` 为输出目录后执行 `cargo test --locked -p island --test theme -- --nocapture` 可导出暮汐与内置主题的对比截图。

默认测试用合成的 D3D11 纹理验证桌面取样的裁切、复用与释放。`cargo test --locked -p island-win --lib desktop_texture_is_available_then_released_without_readback -- --ignored` 在允许 DXGI 桌面复制的交互式会话验证真实桌面纹理的取得和释放，不回读桌面像素。混合显卡设备若返回 [`DXGI_ERROR_UNSUPPORTED`（0x887A0004）](https://learn.microsoft.com/en-us/troubleshoot/windows-client/shell-experience/error-when-dda-capable-app-is-against-gpu)，请让测试进程运行在主屏实际连接的显卡上。

如果主屏由节能显卡驱动，可运行 `./scripts/test-dxgi.ps1 -UseTemporaryPowerSavingGpu -Repeat 3`。脚本只给测试程序的临时副本写入当前用户的图形偏好，测试结束或报错时删除这条偏好和副本。宿主和原始测试程序的显卡选择保持不变。

## Release 自检与测量

在 `--` 前加 `--features dev-tools`。测试偏好前先按正式构建命令生成配套进程。开发版与正式版默认写入同一个 `target/release/island.exe`，制作发行包前应重新运行正式构建命令。

```powershell
cargo run --release --locked -p island --features dev-tools -- --demo
cargo run --release --locked -p island --features dev-tools -- --self-test --idle-seconds 600
cargo run --release --locked -p island --features dev-tools -- --stats --dump-frames target/frames
cargo run --release --locked -p island --features dev-tools -- --cluster-spike
cargo run --release --locked -p island --features dev-tools -- --hit-test-spike
cargo test --release --locked -p island --features dev-tools --test desktop --test plugins
```

`--hit-test-spike` 需要可交互桌面，测量时保持鼠标静止。无 feature 的 Release 测试改为验证宿主拒绝开发参数；要在 Release 跑真实桌面和插件夹具，使用上面的测试命令。

## 开源协议

NodeLane Island 采用 [GNU 通用公共许可证第 3 版（GPL-3.0-only）](LICENSE) 发布。第三方组件和资源保留各自的许可，详见[第三方声明](docs/third-party.md)。

## Star History

<a href="https://www.star-history.com/?repos=wy2926%2Fnodelane-island&type=date&legend=top-left">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=wy2926/nodelane-island&type=date&theme=dark&legend=top-left" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=wy2926/nodelane-island&type=date&legend=top-left" />
   <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=wy2926/nodelane-island&type=date&legend=top-left" />
 </picture>
</a>
