#Requires -Version 7
param([switch]$Installer)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:VERSION -notmatch '^\d+\.\d+\.\d+$') {
    throw '仅供 GitHub 托管的 Windows 测试签名任务使用。'
}
$stem = "Island-$env:VERSION-windows-x64-TEST"
$zip = "$stem.zip"
$setup = "$stem-setup.exe"
$files = if ($Installer) { "signed\$setup" } else {
    'payload\island.exe', 'payload\island-preferences.exe', 'payload\island-updater.exe'
}

# 自签证书没有公共信任链。先固定证书原文，再仅在临时 runner 验签期间信任它。
$cert = (Get-AuthenticodeSignature -LiteralPath @($files)[0]).SignerCertificate
if (!$cert -or $cert.GetCertHashString('SHA256') -ne '49F5DA44558D4CA0172311ADB5B400F610AF9DEB6B00A39DD5AC06218DDDB0E4') {
    throw '签名证书与 SignPath 测试证书不符。'
}
$kits = Get-ItemPropertyValue 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots' KitsRoot10
$tool = Get-Item "$kits\bin\*\x64\signtool.exe" | Sort-Object { [version]$_.Directory.Parent.Name } -Descending | Select-Object -First 1
$store = [Security.Cryptography.X509Certificates.X509Store]::new('Root', 'LocalMachine')
$store.Open('ReadWrite')
try {
    $store.Add($cert)
    foreach ($file in $files) {
        & $tool.FullName verify /pa /tw /sha1 $cert.Thumbprint $file
        if ($LASTEXITCODE) { throw "签名或时间戳无效：$file" }
        $info = (Get-Item -LiteralPath $file).VersionInfo
        if ($info.ProductName.Trim() -cne 'NodeLane Island' -or $info.ProductVersion.Trim() -cne $env:VERSION) {
            throw "产品名或版本不符：$file"
        }
    }
} finally {
    $store.Remove($cert)
    $store.Dispose()
}

if ($Installer) {
    # 只在一次性 runner 静默安装；逐文件比对验签后的载荷，防止装入旧版 EXE 或 ZIP 更新程序。
    $silent = '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP-'
    $install = Start-Process "signed\$setup" -ArgumentList "$silent /DIR=`"$PWD\installed`"" -Wait -PassThru
    if ($install.ExitCode) { throw "测试安装失败：$($install.ExitCode)" }
    foreach ($file in Get-ChildItem checked -File) {
        if ((Get-FileHash "installed\$($file.Name)").Hash -ne (Get-FileHash $file.FullName).Hash) {
            throw "安装内容不符：$($file.Name)"
        }
    }
    # Inno 另附卸载程序及其数据文件，除此之外不应有清单外的载荷。
    $extra = Get-ChildItem installed\* -File -Exclude unins000.exe, unins000.dat, unins000.msg | Where-Object {
        !(Test-Path -LiteralPath "checked\$($_.Name)" -PathType Leaf)
    }
    if ($extra) { throw "安装包包含额外文件：$extra" }
    $uninstall = Start-Process installed\unins000.exe -ArgumentList $silent -Wait -PassThru
    if ($uninstall.ExitCode -or (Test-Path installed\*.exe) -or (Test-Path installed\*.dll)) { throw '测试卸载失败。' }
    Move-Item "staging\$zip" signed
    foreach ($name in $zip, $setup) {
        $hash = (Get-FileHash "signed\$name").Hash
        [IO.File]::WriteAllText("$PWD\signed\$name.sha256", "$hash  $name`n")
        Write-Host "$hash  $name"
    }
    return
}

# 测试 ZIP 保留 UNSIGNED，不能被识别为可更新的正式发行版。只重算签过名的三个 EXE。
$manifest = Get-Content payload\manifest.json -Raw | ConvertFrom-Json
if ($manifest.signer -cne 'UNSIGNED' -or $manifest.version -cne $env:VERSION -or $manifest.distribution -cne 'zip') {
    throw '需要本次构建的本地验收包。'
}
foreach ($file in $files) {
    $name = Split-Path $file -Leaf
    $manifest.sha256.$name = (Get-FileHash $file).Hash
}
$manifest | ConvertTo-Json | Set-Content payload\manifest.json -Encoding utf8NoBOM
New-Item staging -ItemType Directory | Out-Null
Compress-Archive payload\* "staging\$zip"
# 复用切换脚本回读 ZIP，检查文件集合、版本及所有摘要，再从验过的副本制作安装包。
$hash = (Get-FileHash "staging\$zip").Hash
& .\scripts\switch-package.ps1 -Archive "staging\$zip" -Sha256 $hash -Unsigned -Destination "$PWD\checked"
Remove-Item checked\island-updater.exe
$manifest.sha256.PSObject.Properties.Remove('island-updater.exe')
$manifest.distribution = 'setup'
$manifest | ConvertTo-Json | Set-Content checked\manifest.json -Encoding utf8NoBOM
& .\inno\ISCC.exe /Q "/O$PWD\staging" "/F$stem-setup" "/DVersion=$env:VERSION" "/DPayload=$PWD\checked" "/DChinese=$PWD\ChineseSimplified.isl" scripts\island.iss
if ($LASTEXITCODE) { throw '生成安装程序失败。' }
