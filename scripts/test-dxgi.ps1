#Requires -Version 5.1
# 仅在主屏连接到节能显卡的混合显卡电脑上使用。不给宿主或 Cargo 的原始测试程序设置偏好。
param(
    [switch]$UseTemporaryPowerSavingGpu,
    [ValidateRange(1, 10)][int]$Repeat = 1
)
$ErrorActionPreference = 'Stop'
if (-not $UseTemporaryPowerSavingGpu) {
    throw 'Specify -UseTemporaryPowerSavingGpu to set a GPU preference for a disposable test copy.'
}
$test = 'render::tests::theme_passes::desktop_texture_is_available_then_released_without_readback'
Push-Location -LiteralPath (Join-Path $PSScriptRoot '..')
try {
    $messages = cargo test --locked -p island-win --lib --no-run --message-format=json
    if ($LASTEXITCODE) { throw 'Could not build island-win tests.' }
    $programs = @($messages | ForEach-Object { ConvertFrom-Json -InputObject $_ } |
        Where-Object { $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'island_win' -and $_.profile.test -and $_.executable } |
        ForEach-Object { $_.executable })
    if ($programs.Count -ne 1) { throw 'Expected exactly one island-win test executable.' }
    $program = (Resolve-Path -LiteralPath $programs[0]).Path
    $listed = & $program --ignored --exact $test --list
    if ($LASTEXITCODE -or $listed -notcontains ($test + ': test')) { throw 'Desktop integration test not found.' }

    # 为同目录下的新副本指定当前用户的应用偏好，让 DXGI 在进程启动前匹配输出。
    $copy = Join-Path (Split-Path -Parent $program) ("dxgi-test-$([guid]::NewGuid()).exe")
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Software\Microsoft\DirectX\UserGpuPreferences', $true)
    if (-not $key) { throw 'Per-application GPU preferences are unavailable.' }
    $value = 'GpuPreference=1;'
    try {
        if ($key.GetValueNames() -contains $copy) { throw 'Unexpected existing application preference.' }
        [IO.File]::Copy($program, $copy, $false)
        try {
            $key.SetValue($copy, $value, [Microsoft.Win32.RegistryValueKind]::String)
            for ($i = 0; $i -lt $Repeat; $i++) {
                & $copy --ignored --exact $test --nocapture
                if ($LASTEXITCODE) { throw "DXGI test failed on run $($i + 1)." }
            }
        }
        finally {
            try {
                if ($key.GetValue($copy) -ceq $value) { $key.DeleteValue($copy) }
                if ($key.GetValueNames() -contains $copy) { throw 'The temporary GPU preference was changed externally.' }
            }
            finally { [IO.File]::Delete($copy) }
        }
    }
    finally { $key.Dispose() }
}
finally { Pop-Location }
