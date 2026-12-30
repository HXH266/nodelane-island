# 发行 ZIP 的第三方声明

在仓库根执行 `powershell.exe -NoProfile -ExecutionPolicy RemoteSigned -File scripts/notices.ps1 -OutputFile .\dist\THIRD-PARTY-NOTICES.txt`，将文件放进 ZIP 根。离线前备齐 `rust-toolchain.toml` 指定的工具链，执行 `git submodule update --init -- third_party/luajit` 和 `cargo fetch --locked --target x86_64-pc-windows-msvc`。生成时不编译、不下载。

`cargo tree` 取 `island` 和 `island-preferences` 的 Windows x64 `normal` 边（含过程宏及其依赖，按包名和版本去重）；`metadata` 只提供路径和元数据。清单没填作者时列项目，版权以原文为准。`OR`（含旧式 `/`）优先取 MIT，否则取 BSD、Boost 或 CC0；`AND` 及独立声明都保留。`option-ext` 的 MPL-2.0 原文、源码、构建清单与获取地址一并交付。

通过 `-Plugins` 附带的插件包各自携带依赖。核对其第三方声明时，以包内实际交付的文件为准。

侧栏和「关于」中的 QQ 企鹅取自 [QQ 官网下载页](https://im.qq.com/download/)的[原图](https://qzonestyle.gtimg.cn/qzone/qzact/act/external/tiqq/logo.png)，仅用于标识 QQ 交流群。QQ 标志归腾讯所有。

## 锁定版补件

以 `Cargo.lock` 中 SHA-256 对应的 `.crate` 为准，用包内 `.cargo_vcs_info.json` 的 `git.sha1` 定位上游。MIT 正文与 `adler2` 的 `LICENSE-MIT` 逐词相同时只存一份，署名单列。

- `qrcodegen 1.8.0` 的完整 MIT 声明及 Project Nayuki 署名在包内 `src/lib.rs` 第 1–22 行，直接取原文。
- `mlua-sys`、`rust-i18n-{macro,support}`、`gpui-kit-assets` 分别复用同提交的 `mlua`、`rust-i18n`、`gpui-component` 许可。图标以 `default-icons.txt` 为准，另附完整 `LICENSE-LUCIDE`（含 Feather）。GPUI 测试字体和示例图片不随包。
- [AccessKit](https://github.com/AccessKit/accesskit) 三包：根 `LICENSE-MIT`、`LICENSE.chromium` 和源码署名。[lyon](https://github.com/nical/lyon) 两包、[profiling](https://github.com/aclysma/profiling) 两包取根 `LICENSE-MIT`；[svg_fmt](https://github.com/nical/rust_debug)、[Taffy](https://github.com/DioxusLabs/taffy) 取根 `LICENSE`；[zune-inflate](https://github.com/etemesi254/zune-image/blob/69502ce83fdfecdd0beefd677e2abb3781b29d98/LICENSE.md) 取根声明、源码头和标准 MIT。
- [mac](https://github.com/reem/rust-mac) 与 [seahash](https://gitlab.redox-os.org/redox-os/seahash/-/tree/94b632aeac099031c373599313d5b5f0acbbaec0) 未提供独立许可文件；按发布清单明示的 MIT 附标准全文和清单作者，不补造版权人或年份。
- GPUI 的 DirectWrite 和着色器移植另取 [Windows Terminal](https://github.com/microsoft/terminal/blob/1283c0f5b99a2961673249fa77c6b986efb5086c/LICENSE)、[Slug](https://github.com/EricLengyel/Slug/blob/be3c13eb7d63f9e8aa5c583e42d92c374cb91d98/LICENSE-MIT)。数据另核对 [Unicode](https://www.unicode.org/license.txt)、[IANA tz 2026f](https://github.com/eggert/tz/blob/2026f/LICENSE)。Rust 标准库依据工具链 `share/doc/rust/COPYRIGHT-library.html` 与 `licenses/`。
- `spdx 0.13.8` 随附 Apache-2.0 和[标识符、例外表的来源](https://github.com/EmbarkStudios/spdx/blob/40df589f5cab505d1efa4fd07649ce283fdbc8e6/src/identifiers.rs#L1-L13)（SPDX License List 3.29.0）。仅启用默认特性；启用 `text` 或 `detection` 时脚本要求重新审计，避免依赖图不变却多带许可全文或检测代码。
- `zip 9.9.0`（MIT）使用 `deflate-flate2-zlib-rs`。保留 `zlib-rs` 的 Zlib 原文和 AVX2 实现的来源说明；`constant_time_eq` 随附 CC0 与 MIT-0 原文。
- `ring 0.17.14` 的 `git.dirty` 为 `true`，按[锁定发布包](https://crates.io/api/v1/crates/ring/0.17.14/download)核对 Apache-2.0 **及** ISC。除根目录三份许可外，另收录 `once_cell`、`slice.rs`、`third_party/fiat` 的声明及 Rust、C、头文件和汇编生成器署名。`untrusted` 的源码署名年份也不同于根许可。
- 宿主、偏好进程和插件共用 libcurl 与 Windows 系统根证书。`curl` 的 Windows 依赖 `schannel` 另收录 Microsoft 声明。
- `curl 0.4.51` 和 `curl-sys 0.4.91+curl-8.22.0` 的绑定取各自的 MIT。Windows 以 `static-curl`、`ssl` 编译 libcurl 和 Schannel 后端，另取 `curl/COPYING`、`curl/lib/curlx/inet_ntop.c` 和 `inet_pton.c` 各自的 ISC 原文，以及编入的 C 源码署名。`socket2 0.6.7` 取 MIT，另列 Rust Project Developers 署名。
- [curl-rust 的子模块](https://github.com/sagebind/curl-rust/tree/b4f5eeebb6e4746224fb73078aa4af47bc70dd84/curl-sys)与 [curl-8_22_0](https://github.com/curl/curl/releases/tag/curl-8_22_0) 同指 `01346829096c61b372692f6dc43ffa778c6caccd`。与[正式归档](https://curl.se/download/curl-8.22.0.tar.xz)比对，`lib/` 和 `include/` 下的 `.c`、`.h` 仅 `curlver.h` 的版本和日期不同：[发布脚本](https://github.com/curl/curl/blob/01346829096c61b372692f6dc43ffa778c6caccd/scripts/maketgz#L77-L103)把 `8.22.0-DEV`、`[unreleased]` 改为 `8.22.0`、`2026-09-02`。后续修复按 [8.22.0 公告](https://curl.se/docs/vuln-8.22.0.html)核对。
- `libz-sys 1.1.33` 的绑定取 MIT。`.cargo/config.toml` 设置 `VCPKGRS_NO_ZLIB`，让 MSVC 静态编译包内 zlib 1.4；另取 `src/zlib/zlib.h` 的 Zlib 原文和 `trees.c` 的署名。脚本将 `curl-sys`、`libz-sys` 的发行特性纳入指纹，切换原生库时须复核。
- `rusqlite 0.44.0` 和 `libsqlite3-sys 0.41.0` 使用包内 MIT 许可。`bundled` 静态编译 [SQLite 3.55.0](https://sqlite.org/copyright.html)，另取 `sqlite3/sqlite3.c` 的公有领域声明，原生库特性纳入指纹。

脚本校验已审计输入的 SHA-256，缺件或变化会在写入前失败。先排除缓存不全和子模块版本错误；升级时复核变更包的许可、源码内声明、资源与源码交付要求，再更新脚本中的输入指纹。发行文件或内嵌资源变化也须复核，依赖图无法发现手工复制的文件。

## VC++ 运行库

安装程序用 Inno Setup 6 生成。`-RuntimeCab` 路径使用 Microsoft Visual C++ 14.51.36247 官方 x64 Redistributable 的 `vcRuntimeMinimum_amd64/cab1.cab`，CAB 的 SHA-256 固定在 `package.ps1`。随附的 `vcruntime140.dll` 版本为 `14.51.36247.0`，SHA-256 为 `D1F4225DF2CD877DBF130D5668A021DCE3F94118455FF5EC952061C30AFC9CE7`。

再分发责任在发行方。按所用版本和版本类型核实 [Microsoft Software License Terms](https://visualstudio.microsoft.com/license-terms/) 的 **Distributable Code** 及对应 REDIST.TXT（[VS 2026](https://learn.microsoft.com/visualstudio/releases/2026/redistribution) / [VS 2022](https://learn.microsoft.com/visualstudio/releases/2022/redistribution) 的 **Visual C++ Runtime Files**）。只取获准的正式版 `VC\Redist\MSVC\<版本>\x64\Microsoft.VC*.CRT\` 中所需原始 DLL；排除 Preview、`debug_nonredist` 和系统目录副本。保留来源、版本、哈希和授权依据，落实相应分发条款。声明文件本身不授予再分发权。
