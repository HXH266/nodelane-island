#Requires -Version 5.1
$ErrorActionPreference = 'Stop'
$id = "IslandSetupTest$([guid]::NewGuid().ToString('N'))"
$root = Join-Path ([IO.Path]::GetTempPath()) $id
$iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
$source = [IO.File]::ReadAllText("$PSScriptRoot\island.iss")
$source = $source.Replace('{userappdata}\Island', '{src}\Roaming').Replace('{localappdata}\Island', '{src}\Local')
# 初始化阶段还没有选择安装目录；用临时目录检查首次安装和保留数据重装的自启策略。
$source = $source.Replace('"{app}\island.exe"', '"{src}\island.exe"')
$source = $source.Replace('{autodesktop}', '{src}')
$links = 'link', 'Local\packages\link'

# 只复用脚本函数，初始化时测试后立即退出。路径均相对临时 EXE，凭据只测目标名，不访问凭据库。
$test = @"
[Setup]
AppId=$id
AppName=$id
AppVersion=1
PrivilegesRequired=lowest
CreateAppDir=no
Uninstallable=no
$($source.Substring($source.IndexOf('[Code]')))

function InitializeSetup: Boolean;
var
  Origin: String;
begin
  Result := False;
  Origin := 'Test-key-' + StringOfChar('a', 64);
  if OfferDesktopIcon
    and SaveStringToFile(ExpandConstant('{src}\$id.lnk'), 'existing', False) and not OfferDesktopIcon
    and PluginTarget(Origin + ':demo:account:1', 'Test-key-')
    and not PluginTarget(Origin + ':demo:', 'Test-key-')
    and not PluginTarget('Test-publisher:cli:ed25519', 'Test-key-')
    and not PluginTarget('Test-key-neighbor:cli:slot', 'Test-key-')
    and ClearFolder('{src}\Roaming', False) and not FirstInstall
    and ClearFolder('{src}\Local', True) and FirstInstall and DefaultAutostart
    and CreateDir(ExpandConstant('{src}\Local\state')) and not FirstInstall and not DefaultAutostart
    and ClearFolder('{src}\Local', True) and FirstInstall
    and SaveStringToFile(ExpandConstant('{src}\Roaming\config.toml'), 'test', False)
    and not FirstInstall and ClearFolder('{src}\Roaming', False)
    and not ClearFolder('{src}\Ambiguous', True)
    and not PlainDirectory(ExpandConstant('{src}\link\shadow'))
    and not ClearFolder('{src}\link', True) then
    SaveStringToFile(ExpandConstant('{src}\passed'), 'ok', False);
end;
"@
try {
    $keep = 'Roaming\plugins\user.lua', 'Local\other.txt', 'outside\logs\keep', 'Ambiguous\LOGS\keep'
    $remove = 'Roaming\config.toml', 'Roaming\.island-write-1-2.tmp', 'Local\packages\index.toml', 'Local\storage\demo\data.db'
    foreach ($file in $keep + $remove) {
        [void][IO.Directory]::CreateDirectory((Split-Path "$root\$file"))
        [IO.File]::WriteAllText("$root\$file", 'test')
    }
    foreach ($link in $links) {
        $null = New-Item -ItemType Junction -Path "$root\$link" -Target "$root\outside"
    }
    [IO.File]::WriteAllText("$root\test.iss", $test, [Text.Encoding]::UTF8)
    & $iscc /Q "/O$root" /Ftest "$root\test.iss"
    if ($LASTEXITCODE) { throw 'ISCC failed' }
    Start-Process "$root\test.exe" -Wait -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES'
    foreach ($file in $keep + 'passed') {
        if (![IO.File]::Exists("$root\$file")) { throw "Missing: $file" }
    }
    foreach ($file in $remove) {
        if ([IO.File]::Exists("$root\$file")) { throw "Not removed: $file" }
    }
} finally {
    # .NET Framework 递归删除联接时可能尝试卸载卷；先逐个移除联接本身。
    foreach ($link in $links) {
        if ([IO.Directory]::Exists("$root\$link")) { [IO.Directory]::Delete("$root\$link") }
    }
    if ([IO.Directory]::Exists($root)) { [IO.Directory]::Delete($root, $true) }
}
