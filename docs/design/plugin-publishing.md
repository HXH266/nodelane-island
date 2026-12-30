# NodeLane Island 插件包与发布契约

## 打包与发布

首发和更新时，`@tags` 必须从以下商店分类中**至少选一个**：消息、效率、系统、影音、生活、开发、AI、网络、设备、财经、游戏、资讯、主题。提供[桌面主题](../plugin-api/theme.md)的插件可写 `@tags 系统 主题`，商店会突出显示「主题」标签。

**仓库插件**：按 `island-plugins` 的 [docs/guide/publish.md](https://github.com/Wy2926/nodelane-island-plugin/blob/main/docs/guide/publish.md) 执行，提交 `packages/` 中联测通过的原包。

### 开发者平台提审

官方源只读。首发选未占用的 [ID](#header-与清单)；更新沿用原账号、ID 和最新上架版签名，提高 `@version`。

[下载 CLI](https://island-dev.nodelane.net/apps/island-cli)（`--help` 须含 `submit`）。替换路径，PowerShell 逐步执行，失败即停。

```powershell
$cli = "$HOME\Downloads\island-cli.exe"
$pkg = 'D:\dev\quota-1.2.0.island'
```

| 顺序 | 执行 |
|---|---|
| 首次登录 | 7 天内通过邀请设密。[创建 Publish and read 令牌](https://island-dev.nodelane.net/account)，执行 `& $cli login` 时按提示输入 |
| 检查 | `& $cli status`。同 ID 待审核、待确认上架或目标版已上架时停止 |
| [截图](#图标与截图)（可选） | 建 `D:\dev\quota.store`，执行 `& $cli screenshot D:\dev\expanded.png "剩余配额" --output D:\dev\quota.store\new.json`。成功后用 `new.json` 替换同目录的 `screenshots.json` |
| 更新日志（可选） | 打包前在 `D:\dev\quota.store\release-notes.md` 中只写本版改动。每次发版替换内容，无需手动汇总历史 |
| 独立源码 | `& $cli pack D:\dev\quota --output $pkg`。已有签名包可直接验签 |
| 验签 | `& $cli verify $pkg`，核对输出的 ID、版本。只打包到此为止 |

提审原包：[网页上传](https://island-dev.nodelane.net/publish)或执行下方命令。可附源码 ZIP，放在插件目录外，与原包合计 ≤ 64 MiB，仅投稿人和审核员可登录下载，只有原包上架。

附源码时，用 `& $cli submit $pkg --source-zip D:\dev\source.zip` 替换下方首行（CLI `0.4.9-portal.2` 起）。

```powershell
& $cli submit $pkg
if ($LASTEXITCODE) { throw '提审未确认，先查 status' }
& $cli status
```

`submit` 核对提交号、ID、版本、原包及附件的 SHA-256 和待审状态。每版由另一人审核。退回须升版重提；上架失败由审核员重试。平台回读原包摘要及 `listed` 后才显示**已上架**。

### 直接发布到自管插件源

仅限有直推权限的源。`$source` 为 NuGet V3 服务索引。`login --source` 使用源 API 密钥，与平台令牌隔离。

```powershell
& $cli login --source $source
if ($LASTEXITCODE) { throw '登录失败' }
& $cli publish $pkg --source $source
```

`publish` 回读 `.nuspec` 验签，比对公钥、ID、版本、摘要和签名清单。同版只能重试原包。`unlist ID VERSION --source URL` 仅下架指定版本，已安装插件保留。

### CLI 约定

- 构建：按[构建准备](../../README.md#从源码构建)初始化 LuaJIT，再运行 `cargo build --locked -p island --bin island-cli`，使用 `.\target\debug\island-cli.exe`。
- `pack`：输入 `.lua`（包内名 `init.lua`）或含 `init.lua` 的运行目录（含所需 DLL）。默认当前目录；`--output` 不覆盖已有文件。
- `verify`：离线校验签名、内容及兼容性，不执行插件。[宿主打包脚本](../distribution.md#构建输入)读取成功输出的 `<id>-<version>.island`；失败退出码非零。
- `submit` / `publish`：传源码则本地打包；传 `.island` 则原样上传，禁用 `--key`。
- 签名：默认在 Windows 凭据管理器生成并复用 Ed25519 身份。`--key FILE` 只读 32 字节原始种子。私钥放在仓库和打包目录外，禁止上传或记录。
- `login` 按平台根地址或源索引保存凭据，`logout` 仅清除对应登录。自建平台每条平台命令加 `--portal URL`。

## 插件包契约

```text
quota-1.2.0.island                # 省略 NuGet 封装文件
├── quota.nuspec                  # NuGet 元数据与插件签名清单
├── content/plugin.zip            # 安装内容，入口为 init.lua
└── store/                        # 可选的商店资料
    ├── README.md
    └── icon.png
```

默认文件名 `<id>-<版本>.island`；NuGet 下载名 `<id>.<版本>.nupkg`，字节相同。ID、版本以签名清单为准。[宿主](updates-and-store.md)只安装 `content/plugin.zip`。若 Header 的 `@icon` 指向 `<id>.store/icon.png`、ZIP 未携带该文件且包内提供已验签的 `store/icon.png`，安装时用商店图标补入插件目录，使插件内资源与商店图标一致；插件自带同名文件优先，其他缺失资源不会被替换。

### Header 与清单

CLI 从 [Header](../plugin-api/header.md) 生成 [`.nuspec`](https://learn.microsoft.com/en-us/nuget/reference/nuspec) 和签名清单：

| 作者填写 | `.nuspec` | 约定 |
|---|---|---|
| `@id`、`@version` | `id`、`version` | 发布 ID 为 1–64 个字符，匹配 `^[a-z0-9]+(-[a-z0-9]+)*$`，避开 `host` 和 Windows 保留名。官方平台另保留 `island-cli`。版本为三段非负整数，使用规范十进制表示 |
| `@name`、`@description` | `title`、`description` | 缺省描述时仅为 NuGet 填入名称 |
| `@author` | `authors` | 可选署名，缺省时仅为 NuGet 填入「未署名」。官方插件使用 `@author NodeLane`，所有作者适用相同的[验签和选版规则](updates-and-store.md#签名与凭据) |
| `@api`、可选 `@min_host` | 签名清单 | 内核 API 主版本、最低宿主版本（三段非负整数） |
| `@icon` | 签名清单 | 可选的插件图标 |
| `@tags` | `tags` | [发布时必填](#打包与发布)，用空格分隔，可追加自定义标签。CLI 自动加入的 `island` 仅用于检索 |
| `@license` | `license type="expression"` | 可选，SPDX 许可表达式 |
| `@source` | `repository` | 可选，HTTPS 仓库链接 |
| `quota.store/README.md`、`quota.store/icon.png` | `readme`、`icon` | 分别指向包内 `store/README.md`、`store/icon.png` |
| `quota.store/release-notes.md` | `releaseNotes` | UTF-8 Markdown，最多 16 KiB。打包时同时写入签名清单可选字段 `store.release_notes`，不另附文件。缺省或空白表示本版未提供说明 |

包类型 `IslandPlugin`。XML 声明后仅一份 `<?island-release 签名串?>`：[JWS Compact](https://www.rfc-editor.org/rfc/rfc7515#section-3.1)，EdDSA / Ed25519，受保护头 `jwk` 携带公钥。

清单 `schema: 1`、`role: "plugin"`。顶层 `size`、`sha256` 对应插件 ZIP；`store` 中的 `size`、`sha256` 对应各资源原件。展示字段可选；仅安装或验签规则改变时升级 `schema`。

## 图标与截图

先确定输入名。`quota.lua` 或 `quota/` 旁建 `quota.store/`，改名时同步改名。可放：

- `README.md`：UTF-8。在线从源前缀下 `/api/packages/{id}/{version}/assets` 读取 `readmeHtml`，转静态文本展示。
- `release-notes.md`：只写本次改动，例如 `- 修复暂停后剩余时间显示不准的问题`。[历史更新](updates-and-store.md#插件商店)取自每个旧版本自己的签名清单。
- `icon.png`：打包为 `store/icon.png`，在线取同版本的 `catalogEntry.iconUrl`，缺省取[图标接口](https://github.com/MCKanpolat/NuShelf/blob/v0.2.0/docs/package-pages.md) `/api/packages/{id}/{version}/icon`。顶层 `icon` 仍用 Header 的 `@icon`。
- `screenshots.json`：按展示顺序列出 `url`、`alt`，首图作封面。打包时读取原图，签入链接、说明、大小和摘要，不内嵌原图。

打包前用投稿账号[上传截图](https://island-dev.nodelane.net/publish)（最多 16 张静态 PNG，每张 ≤ 8 MiB，上传即公开）。截图直链可跨域，打包和审核时直接读取该地址。官方提审按大小和 SHA-256 核对本账号托管的原图。截图链接已签入插件包，勿使用短期有效的地址。

## 插件源与归属

- [NuShelf + PostgreSQL](https://github.com/MCKanpolat/NuShelf/blob/v0.2.0/docs/deployment.md) 按源[判定归属](https://github.com/MCKanpolat/NuShelf/blob/v0.2.0/src/registry.rs#L159-L253)：首发成功者拥有 ID，版本不可覆盖。改署名、换密钥、全部下架均不改变归属。
- 官方平台首次提审自动建条目。管理员在 `/manage` 为作者配置独立 Publisher，平台按账号保管仅含 `package:push` 的密钥。下架由源管理员处理。[命名源](https://github.com/MCKanpolat/NuShelf/blob/v0.2.0/docs/feeds.md)按源授予 `publisher`。
- [商店](updates-and-store.md#插件商店)按规范化的 [NuGet V3 服务索引](https://learn.microsoft.com/en-us/nuget/api/service-index)完整地址去重。使用 HTTPS，仅回环可用 HTTP。

| 服务索引资源 | 用途 |
|---|---|
| `Catalog/3.0.0` | 仅更新检测使用 `/v3/catalog/index.json` 的 ETag 和[提交时间](https://github.com/MCKanpolat/NuShelf/blob/v0.2.0/docs/catalog.md)，不含上游缓存填充 |
| `SearchQueryService` | 按 [NuShelf 排序](updates-and-store.md#插件商店)分页搜索，`totalDownloads` 为该源该插件全版本累计下载量 |
| `RegistrationsBaseUrl` | 读取各版本及其 `listed` 状态 |
| `PackageBaseAddress` | 可跨域的包目录，读取 `quota/1.2.0/quota.nuspec` 和 `quota/1.2.0/quota.1.2.0.nupkg` |
| `PackagePublish` | 在选定源发布或下架版本 |

只分发插件包时，在注册页为对应版本提供 `packageContent` 直链。跳过 NuShelf 默认原站地址，先读版本条目，再读 `catalogEntry`，缺省按 `PackageBaseAddress` 取包。兼容旧版宿主时保留原服务索引，仅调整注册页。

同版 `catalogEntry` 可用 `iconUrl` 和按签名清单顺序排列的 `screenshotUrls` 数组分发图片，缺少截图镜像时使用签名中的原地址。插件包和图片直链可跨域、可带查询参数，不携带发布凭据。镜像必须保留原文件字节，不能转码、压缩图片或重打包。
