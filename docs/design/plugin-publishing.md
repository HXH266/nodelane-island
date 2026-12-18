# NodeLane Island 插件包与发布契约

一个插件用一个短 ID，每个版本发布一份包。作者维护 Lua [Header](../plugin-api/header.md) 和可选展示资料，CLI 负责封装和签名。客户端行为见[商店与升级设计](updates-and-store.md)。

## 插件包契约

```text
quota-1.2.0.island                # 省略 NuGet 封装文件
├── quota.nuspec                  # NuGet 元数据与插件签名清单
├── content/plugin.zip            # 安装内容，入口为 init.lua
└── store/                        # 可选的商店资料
    ├── README.md
    └── icon.png
```

本地打包默认生成 `<id>-<版本>.island`，文件可改名，ID 和版本以已验签的包内清单为准。NuGet V3 下载名为 `<id>.<版本>.nupkg`，与原包字节相同。宿主只安装 `content/plugin.zip` 的内容。

### Header 与清单

以示例插件 `quota` 为例，CLI 从 Header 生成 [`.nuspec`](https://learn.microsoft.com/en-us/nuget/reference/nuspec) 和签名清单：

| 作者填写 | `.nuspec` | 约定 |
|---|---|---|
| `@id`、`@version` | `id`、`version` | 发布 ID 为 1–64 个字符，匹配 `^[a-z0-9]+(-[a-z0-9]+)*$`，`host` 为保留名。版本为三段非负整数，使用规范十进制表示 |
| `@name`、`@description` | `title`、`description` | 缺省描述时仅为 NuGet 填入名称 |
| `@author` | `authors` | 可选署名，缺省时仅为 NuGet 填入「未署名」。官方插件使用 `@author NodeLane`，所有作者适用相同的[验签和选版规则](updates-and-store.md#签名与凭据) |
| `@api`、可选 `@min_host` | 签名清单 | 内核 API 主版本、最低宿主版本（三段非负整数） |
| `@icon` | 签名清单 | 可选的插件图标 |
| `@tags` | `tags` | 可选，空格分隔；CLI 自动加入检索标签 `island` |
| `@license` | `license type="expression"` | 可选，SPDX 许可表达式 |
| `@source` | `repository` | 可选，HTTPS 仓库链接 |
| `quota.store/README.md`、`quota.store/icon.png` | `readme`、`icon` | 分别指向包内 `store/README.md`、`store/icon.png` |

CLI 写入 `<packageType name="IslandPlugin" />`。XML 声明后的 `<?island-release 签名串?>` 保存一份 [JWS Compact](https://www.rfc-editor.org/rfc/rfc7515#section-3.1)，使用 EdDSA / Ed25519，受保护头的 `jwk` 携带签名公钥。

签名正文示例（摘要缩写）：

```json
{
  "schema": 1, "role": "plugin", "id": "quota", "version": "1.2.0",
  "name": "配额", "author": "示例工作室", "description": "查看剩余配额",
  "tags": ["配额", "提醒"], "license": "MIT", "source": "https://example.org/team/quota", "min_host": "0.1.0",
  "icon": "Download", "api": 1, "size": 3120, "sha256": "…",
  "store": {
    "readme": { "path": "store/README.md", "size": 810, "sha256": "…" },
    "icon": { "path": "store/icon.png", "size": 2460, "sha256": "…" },
    "screenshots": [
      { "url": "https://img.example.org/quota/1.2.0/01.png", "alt": "剩余配额", "size": 31200, "sha256": "…" },
      { "url": "https://img.example.org/quota/1.2.0/02.png", "alt": "配额不足提醒", "size": 28400, "sha256": "…" }
    ]
  }
}
```

`schema` 标识清单版本。顶层 `size` 和 `sha256` 对应插件 ZIP，`store` 中的值对应各文件原始字节。展示字段均可省略，新增可选展示字段沿用当前 `schema`；安装或验签规则变更时升级 `schema`。

## 图标与截图

`quota.lua` 或 `quota/` 旁可放 `quota.store/`。用 UTF-8 的 `README.md` 写详细介绍。在线详情从所选源的 `/api/packages/{id}/{version}/assets` 读取 NuShelf 的 `readmeHtml`，转成静态文本展示。

**图标**：CLI 将 `quota.store/icon.png` 放入包内，写入 `<icon>store/icon.png</icon>`，并在 `store.icon` 中签入大小和摘要。NuShelf 发布时提取原图，客户端通过所选源的[图标接口](https://github.com/MCKanpolat/NuShelf/blob/v0.2.0/docs/package-pages.md)单独读取。以 `plugins` 源为例：

```http
GET /feeds/plugins/api/packages/quota/1.2.0/icon
```

接口路径为源前缀加 `/api/packages/{id}/{version}/icon`，根源前缀为空。签名清单顶层的 `icon` 保留 Header 的 `@icon` 值，语义名或单个字符可以直接绘制，相对路径指向插件运行目录。

**截图**：在 `quota.store/screenshots.json` 中按展示顺序填写稳定的公开 HTTPS 直链和替代文本：

```json
[
  { "url": "https://img.example.org/quota/1.2.0/01.png", "alt": "剩余配额" },
  { "url": "https://img.example.org/quota/1.2.0/02.png", "alt": "配额不足提醒" }
]
```

CLI 读取图片并补齐大小和摘要，包中只保留签名清单里的截图列表。链接须稳定返回相同字节；换图或改链接随新版发布。

## 插件源与归属

插件源采用 [NuShelf + PostgreSQL](https://github.com/MCKanpolat/NuShelf/blob/v0.2.0/docs/deployment.md)。**ID 归属由各源的服务端独立判定**。NuShelf [按 ID 在事务内确定归属](https://github.com/MCKanpolat/NuShelf/blob/v0.2.0/src/registry.rs#L159-L253)：同一源内第一个成功发布 `quota` 的账号拥有该 ID，并发首发只有一个赢家。所有者可追加或下架版本，已发布版本不可覆盖。改署名、轮换密钥或下架全部版本均保留归属。

管理员在 `/manage` 为每位作者创建独立的 Publisher profile，签发无包名前缀的 `package:push` 密钥，按需授予 `package:unlist`。主站、实验室等使用公开可读的[命名源](https://github.com/MCKanpolat/NuShelf/blob/v0.2.0/docs/feeds.md)，按源授予 `publisher`。

商店以 [NuGet V3 服务索引](https://learn.microsoft.com/en-us/nuget/api/service-index) 地址标识源，默认值见[插件源配置](updates-and-store.md#插件商店)。源地址使用 HTTPS，回环开发可用 HTTP。规范化后的完整地址用于去重。

| 服务索引资源 | 用途 |
|---|---|
| `Catalog/3.0.0` | 仅更新检测使用 `/v3/catalog/index.json` 的 ETag 和[提交时间](https://github.com/MCKanpolat/NuShelf/blob/v0.2.0/docs/catalog.md)，不含上游缓存填充 |
| `SearchQueryService` | 分页搜索，`totalDownloads` 为该源该插件全版本累计下载量 |
| `RegistrationsBaseUrl` | 读取各版本及其 `listed` 状态 |
| `PackageBaseAddress` | 读取 `quota/1.2.0/quota.nuspec`；安装时取 `quota/1.2.0/quota.1.2.0.nupkg` |
| `PackagePublish` | 在选定源发布或下架版本 |

## 打包与发布

作者工具 `island-cli.exe` 是独立二进制。在仓库根目录执行 `cargo build --locked -p island --bin island-cli`，生成 `target\debug\island-cli.exe`。命令格式：

```text
island-cli login --source URL
island-cli pack [PATH] [--key FILE] [--output FILE]
island-cli verify FILE
island-cli publish [PATH] --source URL [--key FILE]
island-cli unlist ID VERSION --source URL
```

在宿主仓库根目录执行，示例假设 `D:\dev\quota` 是已准备好的目录插件。将 `$source` 换为有发布权限的目标源索引。`pack` 只生成本地文件，发布时显式调用 `publish`：

```powershell
$source = 'https://packages.example.org/feeds/plugins/v3/index.json'
$cli = '.\target\debug\island-cli.exe'
& $cli pack D:\dev\quota --output .\quota.island
if ($LASTEXITCODE) { throw '打包失败' }
& $cli verify .\quota.island
if ($LASTEXITCODE) { throw '包校验失败' }
& $cli login --source $source
if ($LASTEXITCODE) { throw '登录失败' }
& $cli publish .\quota.island --source $source
```

- **登录与签名**：`login` 无回显输入 API 密钥，按源保存到 Windows 凭据管理器。首次签名默认自动生成 Ed25519 身份，存入同一凭据库并跨源复用。`--key FILE` 可改用恰好 32 字节的原始种子文件。私钥只放在仓库和打包目录之外，禁止提交、上传、打印或写入日志。
- **打包**：`PATH` 默认为当前目录。单个 `.lua` 文件在 ZIP 根命名为 `init.lua`；带附属文件时传含 `init.lua` 的目录，将原生模块和依赖一并放入该目录，保留相对路径。默认在当前目录新建 `<id>-<version>.island`，`--output` 指定输出文件，不覆盖已有文件。
- **离线校验**：`verify FILE` 验证本地 `.island` 的签名、内容和当前宿主兼容性，不执行插件。成功时标准输出仅一行 `<id>-<version>.island`；失败时错误写入标准错误，退出码非零。[宿主打包脚本](../distribution.md#构建输入)使用这条命令装配选定的插件。
- **发布**：传源码时先打包；传现成 `.island` 时验签并原样上传，不可用 `--key` 重签。上传后回读 `.nuspec`，验签并比对公钥、ID、版本、摘要和签名清单。重试命中同一发行包才算成功，内容变更须升版。
- **下架**：`unlist` 仅在指定源下架指定版本。已安装插件继续保留。
