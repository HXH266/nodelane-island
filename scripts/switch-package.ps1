#Requires -Version 5.1
[CmdletBinding(DefaultParameterSetName = 'Signed')]
param(
    [Parameter(Mandatory)][string]$Archive,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-fA-F]{64}$')][string]$Sha256,
    [Parameter(Mandatory)][string]$Destination,
    [Parameter(ParameterSetName = 'Signed')][ValidatePattern('^[0-9a-fA-F]{40}$')][string]$CertificateThumbprint,
    [Parameter(ParameterSetName = 'Unsigned')][switch]$Unsigned
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem

function Get-CheckedDirectory($Path) {
    # 先解析相对路径；拒绝设备路径和各级尾点、尾空格，避免比较和改名指向不同目录。
    $full = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path).TrimEnd('\')
    if ($full -notmatch '^[a-z]:\\[^:*?"<>|]+$' -or $full -match '[. ](\\|$)' -or
        !$full.Equals([IO.Path]::GetFullPath($full), 'OrdinalIgnoreCase')) {
        throw 'Ambiguous directory path.'
    }
    # 末级尚不存在时 GetFullPath 不一定展开祖先的 8.3 短名。逐级查实际长名，不穿过重解析点。
    $dir = [IO.DirectoryInfo]::new([IO.Path]::GetPathRoot($full))
    foreach ($name in $full.Substring($dir.FullName.Length).Split('\')) {
        $children = $dir.GetDirectories($name)
        if (!$children.Length) { break }
        if ($children.Length -ne 1 -or !$children[0].Name.Equals($name, 'OrdinalIgnoreCase')) {
            throw 'Ambiguous directory path.'
        }
        $dir = $children[0]
        if ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Directory path contains a reparse point.' }
    }
    $full
}

function Get-VolumePath($Path) {
    # 同一卷可能有多个盘符。只接受真实卷根，拒绝 SUBST 指向子目录的别名。
    $volume = & "$env:SystemRoot\System32\mountvol.exe" ([IO.Path]::GetPathRoot($Path)) /L
    if ($LASTEXITCODE -or !$volume -or !$volume.Trim().StartsWith('\\?\Volume{')) {
        throw 'Expected a local volume root.'
    }
    $volume.Trim() + $Path.Substring(3)
}

# 只切换专用程序目录。保留同一绝对路径，Run 项和 AppData 均不需要迁移。
$target = Get-CheckedDirectory $Destination
$parent = [IO.Path]::GetDirectoryName($target)
if (!$parent -or ![IO.Directory]::Exists($parent)) { throw 'Destination must have an existing parent directory.' }
$program = Get-VolumePath $target
foreach ($base in @($env:APPDATA, $env:LOCALAPPDATA)) {
    $data = Get-VolumePath (Get-CheckedDirectory (Join-Path $base 'Island'))
    if ($program -eq $data -or $program.StartsWith("$data\", 'OrdinalIgnoreCase') -or
        $data.StartsWith("$program\", 'OrdinalIgnoreCase')) { throw 'Keep the program and user data directories separate.' }
}
$replace = Test-Path -LiteralPath $target
if ($replace) {
    $old = Get-Item -LiteralPath $target -Force
    if (!$old.PSIsContainer -or ![IO.File]::Exists("$target\island.exe") -or ![IO.File]::Exists("$target\lua51.dll") -or
        ![IO.File]::Exists("$target\manifest.json")) { throw 'Destination is not a dedicated NodeLane Island installation.' }
    foreach ($name in 'config.toml', 'state', 'logs', 'shadow', 'packages', 'storage', 'store-cache') {
        if (Test-Path -LiteralPath "$target\$name") { throw 'Destination contains NodeLane Island user data.' }
    }
    if ($Unsigned) {
        # 无 Windows 代码签名时不得覆盖已签宿主，即便旧清单被改成 UNSIGNED。
        $installed = [IO.File]::ReadAllText("$target\manifest.json") | ConvertFrom-Json
        if ($installed.signer -isnot [string] -or $installed.signer -cne 'UNSIGNED' -or
            (Get-AuthenticodeSignature -LiteralPath "$target\island.exe").Status -ne 'NotSigned') {
            throw 'Unsigned packages cannot replace a signed installation.'
        }
    }
}

$package = Get-Item -LiteralPath $Archive
$signer = 'UNSIGNED'
if (!$Unsigned) {
    if (!$CertificateThumbprint) { throw 'Specify the trusted publisher certificate thumbprint.' }
    # Windows PowerShell 5.1 校验目录时要独占读 ZIP，必须在 OpenRead 之前完成。
    $catalogPath = "$($package.FullName).cat"
    if (![IO.File]::Exists($catalogPath)) { throw 'Missing ZIP catalog.' }
    $catalog = Test-FileCatalog -Path $package.FullName -CatalogFilePath $catalogPath -Detailed
    $items = $catalog.CatalogItems
    if ($catalog.HashAlgorithm -ne 'SHA256' -or $items.Count -ne 1 -or $package.Name -cnotin $items.Keys) {
        throw 'Expected a single SHA-256 catalog entry named for the ZIP.'
    }
    if ($catalog.Status -ne 'Valid') { throw 'ZIP does not match its catalog.' }
    if ($items[$package.Name] -ne $Sha256) { throw 'ZIP SHA-256 mismatch.' }
    if ($catalog.Signature.Status -ne 'Valid') { throw "Invalid ZIP catalog signature: $($catalog.Signature.Status)" }
    if ($catalog.Signature.SignerCertificate.Thumbprint -ne $CertificateThumbprint) { throw 'ZIP catalog publisher mismatch.' }
    $signer = $CertificateThumbprint
}

$token = [guid]::NewGuid().ToString('N')
$stage = Join-Path $parent ".Island-stage-$token"
$backup = "$target.previous-$token"
# 再用独立取得的摘要绑定同一只读流，防止目录验签与打开 ZIP 之间文件被替换。
$stream = [IO.File]::OpenRead($package.FullName)
try {
    if ((Get-FileHash -InputStream $stream -Algorithm SHA256).Hash -ne $Sha256) { throw 'ZIP SHA-256 mismatch.' }
    $stream.Position = 0
    $zip = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Read)
    try {
        [IO.Compression.ZipFileExtensions]::ExtractToDirectory($zip, $stage)
    } finally {
        $zip.Dispose()
    }
    $manifest = [IO.File]::ReadAllText("$stage\manifest.json") | ConvertFrom-Json
    # 拆分前的签名清单没有 layout，允许按原布局回退。新布局必须成对安装两个同版 EXE。
    $required = @('island.exe', 'lua51.dll', 'vcruntime140.dll', 'THIRD-PARTY-NOTICES.txt')
    if ($manifest.PSObject.Properties['layout']) {
        if ($manifest.layout -ne 2) { throw 'Unsupported package layout.' }
        $required += 'island-preferences.exe'
    }
    # 无发行类型的旧包仍可用于手动回退；新版必须是完整的 ZIP 发行包。
    if ($manifest.PSObject.Properties['distribution']) {
        if ($manifest.distribution -cne 'zip' -or $manifest.layout -ne 2) { throw 'Unsupported package layout.' }
        $required += 'island-updater.exe'
    }
    if ($manifest.target -ne 'x86_64-pc-windows-msvc' -or $manifest.signer -ne $signer -or !$manifest.version) {
        throw 'Package version, architecture or publisher mismatch.'
    }
    $listed = @($manifest.sha256.PSObject.Properties.Name)
    foreach ($name in $required) {
        if ($name -cnotin $listed) { throw "Missing package file: $name" }
        if ($name -like '*.exe' -and $manifest.version -cne [Diagnostics.FileVersionInfo]::GetVersionInfo("$stage\$name").ProductVersion) {
            throw 'Package version, architecture or publisher mismatch.'
        }
    }
    # 只从实际目录枚举路径；清单中的路径不可用来访问暂存目录以外的文件。
    $payload = @(Get-ChildItem -LiteralPath $stage -Recurse -File -Force | Where-Object FullName -ne "$stage\manifest.json")
    if ($listed.Count -ne $payload.Count) { throw 'Package file count mismatch.' }
    $ids = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    $number = '(0|[1-9][0-9]{0,9})'
    $pluginPath = "\Aplugins/([a-z0-9]+(?:-[a-z0-9]+)*)-$number\.$number\.$number\.island\z"
    foreach ($file in $payload) {
        $name = $file.FullName.Substring($stage.Length + 1).Replace('\','/')
        if ($name -cnotin $listed -or !$file.Length -or
            (Get-FileHash -LiteralPath $file.FullName).Hash -ne $manifest.sha256.$name) {
            throw "Package file mismatch: $name"
        }
        # 插件可选，只接受 plugins/ 直属的规范包名；同一 ID 不能随附多个版本。
        if ($name -cmatch $pluginPath) {
            $id = $Matches[1]
            # 安装机无需 SDK。与包格式对齐：版本每段为 u32，ID 不能占用宿主或 Windows 设备名。
            if ($id.Length -gt 64 -or [uint64]$Matches[2] -gt [uint32]::MaxValue -or
                [uint64]$Matches[3] -gt [uint32]::MaxValue -or [uint64]$Matches[4] -gt [uint32]::MaxValue -or
                $id -cmatch '\A(host|con|prn|aux|nul|com[0-9]|lpt[0-9])\z') { throw "Invalid bundled plugin name: $name" }
            if (!$ids.Add($id)) { throw "Duplicate bundled plugin ID: $id" }
            continue
        }
        $crt = $name -match '^(vcruntime|msvcp|concrt|vccorlib|vcomp)\d+\w*\.dll$'
        if (!$crt -and $name -cnotin $required) { throw "Unexpected package file: $name" }
        if ($file.Extension -in '.exe','.dll') {
            # 安装机不要求开发工具。沿 DOS 头的 e_lfanew 核对 PE 签名与 AMD64 机器类型。
            $reader = [IO.BinaryReader]::new($file.OpenRead())
            try {
                if ($reader.ReadUInt16() -ne 0x5A4D) { throw "Invalid DOS header: $name" }
                $reader.BaseStream.Position = 0x3c
                $reader.BaseStream.Position = $reader.ReadUInt32()
                if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
                    throw "Expected an x64 PE: $name"
                }
            } finally { $reader.Dispose() }
            if ($Unsigned) { continue }
            # 动态 CRT 保留 Microsoft 签名，宿主和 LuaJIT 使用发布者签名。
            $sig = Get-AuthenticodeSignature -LiteralPath $file.FullName
            if ($sig.Status -ne 'Valid' -or ($crt -and $sig.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation,') -or
                (!$crt -and $sig.SignerCertificate.Thumbprint -ne $signer)) { throw "Invalid Authenticode signature: $name" }
        }
    }
    if ($replace) {
        # 已运行的映像不允许独占打开；绝不替用户结束进程或混合两版 DLL。
        foreach ($exe in 'island.exe', 'island-preferences.exe', 'island-updater.exe') {
            if ($exe -eq 'island.exe' -or [IO.File]::Exists("$target\$exe")) {
                [IO.File]::Open("$target\$exe", 'Open', 'ReadWrite', 'None').Dispose()
            }
        }
        [IO.Directory]::Move($target, $backup)
    }
    try {
        [IO.Directory]::Move($stage, $target)
    } catch {
        if ($replace) { [IO.Directory]::Move($backup, $target) }
        throw
    }
    if ($replace) { Write-Output "Previous package: $backup" }
    Write-Output "Active package: $target"
} finally {
    $stream.Dispose()
    if ([IO.Directory]::Exists($stage)) { [IO.Directory]::Delete($stage, $true) }
}
