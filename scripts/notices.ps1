#requires -Version 5.1
param([Parameter(Mandatory)][ValidateNotNullOrEmpty()][string]$OutputFile)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$utf8 = [Text.UTF8Encoding]::new($false, $true)
$target = 'x86_64-pc-windows-msvc'

# Windows PowerShell 按控制台代码页解码管道，会损坏作者、仓库路径中的非 ASCII 字符。
function Read-Tool($program, $arguments) {
    $start = [Diagnostics.ProcessStartInfo]::new($program, $arguments)
    $start.WorkingDirectory = $root
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $start.StandardOutputEncoding = $utf8
    $process = [Diagnostics.Process]::Start($start)
    try {
        $output = $process.StandardOutput.ReadToEnd()
        $process.WaitForExit()
        if ($process.ExitCode) { throw "$program $arguments failed ($($process.ExitCode))" }
        return $output.TrimEnd()
    } finally {
        $process.Dispose()
    }
}

function Read-Text($path) {
    $text = [IO.File]::ReadAllText($path, $utf8).Replace("`r`n", "`n")
    if ([string]::IsNullOrWhiteSpace($text)) { throw "Empty input: $path" }
    return $text.TrimEnd()
}

# metadata 的工作区特性包含测试依赖。仅用它定位源码；发行图取两个 EXE 的 normal 边。
$tree = Read-Tool cargo "tree --offline --locked --color never --target $target -e normal --prefix none --format `"{p} [{f}]`" -p island -p island-preferences"
$wanted = @{}
$nativeFeatures = [Collections.Generic.SortedSet[string]]::new([StringComparer]::Ordinal)
foreach ($line in $tree -split '\r?\n') {
    if (!$line) { continue }
    # spdx 的 text 会内嵌许可全文，却不增加依赖；不能只靠包名和版本发现这项变化。
    if ($line -cmatch '^spdx v\S+ \[.*\b(text|detection)\b') { throw "Review embedded SPDX data: $line" }
    # 同一锁定版也能切换 SQLite、libcurl、TLS 后端或 zlib；将实际特性纳入指纹。
    if ($line -cmatch '^(curl-sys|libz-sys|libsqlite3-sys) v\S+ \[[^]]*\]') { [void]$nativeFeatures.Add($Matches[0]) }
    if ($line -notmatch '^([\w-]+ v\S+)(?: .*)?$') { throw "Unexpected cargo tree line: $line" }
    $wanted[$Matches[1]] = $true
}
$metadata = Read-Tool cargo "metadata --offline --locked --format-version 1 --filter-platform $target" | ConvertFrom-Json
$packages = [Collections.Generic.SortedDictionary[string,object]]::new([StringComparer]::Ordinal)
foreach ($p in $metadata.packages) {
    $id = "$($p.name) v$($p.version)"
    if (!$wanted.ContainsKey($id)) { continue }
    if (!$wanted[$id]) { throw "Ambiguous package: $id" }
    $wanted[$id] = $false
    if ($metadata.workspace_members -contains $p.id -and $p.name -in 'island', 'island-core', 'island-http', 'island-script', 'island-win', 'island-preferences') { continue }
    if ($p.source -ne 'registry+https://github.com/rust-lang/crates.io-index' -or !$p.license) {
        throw "Review package source and license: $id"
    }
    $packages.Add($id, $p)
}
if ($wanted.ContainsValue($true)) { throw 'Incomplete cargo metadata for the release graph' }

$index = [Collections.Generic.List[string]]::new()
$texts = [Collections.Generic.List[string]]::new()
$audit = [Collections.Generic.List[string]]::new()
$audit.AddRange($nativeFeatures)
$mit = Read-Text "$(Split-Path $packages['adler2 v2.0.1'].manifest_path)\LICENSE-MIT"
$mitWords = $mit -creplace '\s+', ' '
$rustDoc = "$(Read-Tool rustc '--print sysroot')\share\doc\rust"
$apache = Read-Text "$rustDoc\licenses\Apache-2.0.txt"
$apacheWords = $apache -creplace '\s+', ' '
$terms = ($apacheWords -csplit ' APPENDIX:', 2)[0]

function Get-TextRef($text) {
    $n = $texts.IndexOf($text)
    if ($n -lt 0) {
        $n = $texts.Count
        $texts.Add($text)
    }
    return "[T$($n + 1)]"
}

function Add-Notice([string]$label, [string]$text) {
    if ([string]::IsNullOrWhiteSpace($text)) { throw "Empty notice: $label" }
    $text = $text.Replace("`r`n", "`n")
    $audit.Add("$label`n$text")
    # 只共享逐词相同的正文。保留署名、额外条件及非标准变体，复合许可（如 Lucide）整份保留。
    if ($text -cmatch '(?s)^((?:(?:Copyright |(?:The )?MIT License)[^\n]*\n+)*)(Permission is hereby granted, .+)$' -and
        ($Matches[2] -creplace '\s+', ' ') -ceq $mitWords) {
        $credit = $Matches[1].Trim() -replace '\n+', ' / '
        if ($credit) { $label += " - $credit" }
        $text = $mit
    } elseif ($text -cmatch '(?ms)\A(.*?)^ *(Apache License\n *Version 2\.0, .+)$' -and
              ($Matches[2] -creplace '\s+', ' ') -cin ($terms, $apacheWords)) {
        # 上游有的只附条款 1–9；统一引用含附录的完整版，文件前的独立声明另列。
        $preface = $Matches[1].TrimEnd()
        if ($preface) { $label += " $(Get-TextRef $preface)" }
        $text = $apache
    }
    $index.Add("  $label $(Get-TextRef $text)")
}

# 以下行段为锁定版文件内独立的授权声明。内容变动（包括行号偏移）须复核。
function Add-Excerpt($file, $first, $last) {
    $lines = (Read-Text "$dir\$file").Split("`n")
    Add-Notice "${file}:$first-$last" ($lines[($first - 1)..($last - 1)] -join "`n")
}

# 发布包未收录仓库根许可。同提交的兄弟包直接复用原件；其余上游出处见 docs/third-party.md。
$siblings = @{
    'mlua-sys'          = 'mlua v0.12.3/LICENSE'
    'rust-i18n-macro'   = 'rust-i18n v4.2.4/LICENSE'
    'rust-i18n-support' = 'rust-i18n v4.2.4/LICENSE'
    'gpui-kit-assets'   = 'gpui-component v0.13.0/LICENSE-APACHE'
}
$upstreamMit = @{
    'lyon_geom'            = 'Copyright (c) 2013 Nicolas Silva'
    'lyon_path'            = 'Copyright (c) 2013 Nicolas Silva'
    'svg_fmt'              = 'Copyright (c) 2019 Nicolas Silva'
    'profiling'            = 'Copyright (c) 2020 Philip Degarmo and other contributors'
    'profiling-procmacros' = 'Copyright (c) 2020 Philip Degarmo and other contributors'
    'taffy'                = "Copyright (c) 2018 Visly Inc.`nCopyright (c) 2026 Taffy Authors"
    'zune-inflate'         = 'Copyright (c) 2022 zune-image developers'
}

# 这些包的源码另有署名（含 Chromium、Android、Skia 等），根许可未覆盖所有年份和作者。
$sourceCredits = @(
    'accesskit', 'accesskit_consumer', 'accesskit_windows', 'arrayvec', 'enum-iterator', 'enum-iterator-derive',
    'euclid', 'flate2', 'float-cmp', 'html5ever', 'icu_provider', 'idna', 'image', 'kurbo', 'lock_api', 'log',
    'moxcms', 'nohash-hasher', 'num-traits', 'parking_lot', 'parking_lot_core', 'polycool', 'pxfm', 'rand',
    'rand_chacha', 'rand_core', 'resvg', 'ring', 'ryu', 'simplecss', 'socket2', 'spin', 'string_cache', 'svgtypes', 'tiny-skia',
    'tiny-skia-path', 'toml', 'triomphe', 'unicode-bidi', 'unicode-id', 'unicode-script', 'unicode-segmentation',
    'unicode-width', 'untrusted', 'url', 'usvg', 'xml5ever', 'zerocopy', 'zerocopy-derive'
)

foreach ($id in $packages.Keys) {
    $p = $packages[$id]
    $dir = Split-Path $p.manifest_path
    $credit = if ($p.authors.Count) { "Authors: $($p.authors -join '; ')" }
              elseif ($p.repository) { "Project: $($p.repository)" }
              else { "Project: https://crates.io/crates/$($p.name)/$($p.version)" }
    $entry = "$id | $($p.license) | $credit"
    $index.Add($entry)
    $audit.Add($entry)
    $before = $index.Count
    $files = [IO.Directory]::GetFiles($dir)
    [Array]::Sort($files, [StringComparer]::Ordinal)
    foreach ($path in $files) {
        $file = [IO.Path]::GetFileName($path)
        if ($file -notmatch '^((UN)?LICEN[CS]E|COPYRIGHT|COPYING|NOTICE|AUTHORS|THIRD[-_]PARTY)([-._]|$)') { continue }
        # OR 分支优先随附 MIT、BSD 或 Boost；AND 分支及独立声明须全部保留。
        if ($file -like 'LICENSE-APACHE*' -and $p.license -ne 'Apache-2.0') {
            $audit.Add($file)
            continue
        }
        Add-Notice $file (Read-Text $path)
    }
    if ($siblings.ContainsKey($p.name)) {
        $sibling, $file = $siblings[$p.name].Split('/')
        Add-Notice $siblings[$p.name] (Read-Text "$(Split-Path $packages[$sibling].manifest_path)\$file")
    }
    if ($upstreamMit.ContainsKey($p.name)) {
        Add-Notice 'Upstream MIT' "$($upstreamMit[$p.name])`n`n$mit"
    }
    switch -Regex ($p.name) {
        '^(mac|seahash)$' {
            # 上游只有清单授权，不把作者推定成版权持有人。
            Add-Notice 'MIT per Cargo.toml (standard text; no upstream license file)' $mit
        }
        '^accesskit(_consumer|_windows)?$' {
            Add-Notice 'Upstream LICENSE-MIT' $mit
            Add-Notice 'Chromium - LICENSE.chromium' (Read-Text "$PSScriptRoot\licenses\accesskit-LICENSE.chromium")
        }
        '^gpui-kit-assets$' {
            $icons = (Read-Text "$dir\default-icons.txt").Split("`n")
            foreach ($icon in $icons) { $null = Read-Text "$dir\assets\$icon" }
            $lucide = (Read-Text "$dir\lucide.json" | ConvertFrom-Json).version
            Add-Notice "GPUI Kit Assets ($($icons.Count) SVGs; Lucide $lucide / Feather and GPUI Kit)" ($icons -join "`n")
            $index.Add('  GitHub mark (icons/github.svg): GitHub, Inc. https://github.com/logos')
        }
        '^gpui-pre(-d3d11)?$' {
            Add-Notice 'Windows Terminal - DirectWrite adaptations (MIT)' (Read-Text "$PSScriptRoot\licenses\windows-terminal-LICENSE")
        }
        '^gpui-pre-d3d11$' {
            Add-Notice 'Slug - SlugPixelShader.hlsl adaptation (MIT)' "Copyright (c) 2017 Eric Lengyel`n`n$mit"
        }
        '^color_quant$'     { Add-Excerpt 'src/lib.rs' 1 51 }
        '^curl-sys$' {
            # 根 LICENSE 只覆盖绑定。两个 ISC 文件的署名和条款措辞不同，分别保留。
            Add-Notice 'curl/COPYING' (Read-Text "$dir\curl\COPYING")
            Add-Excerpt 'curl/lib/curlx/inet_ntop.c' 1 18
            Add-Excerpt 'curl/lib/curlx/inet_pton.c' 1 19
            Add-Excerpt 'curl/lib/curlx/inet_pton.c' 59 60
            # Windows 静态构建另有独立署名；多个文件共用的署名只取一次。
            Add-Excerpt 'curl/lib/conncache.c' 8 8
            Add-Excerpt 'curl/lib/curl_sha512_256.c' 8 8
            Add-Excerpt 'curl/lib/curl_sha512_256.c' 296 299
            Add-Excerpt 'curl/lib/mqtt.c' 9 9
            Add-Excerpt 'curl/lib/sha256.c' 8 8
            Add-Excerpt 'curl/lib/socks_sspi.c' 9 9
            Add-Excerpt 'curl/lib/system_win32.c' 8 8
            Add-Excerpt 'curl/lib/vtls/schannel.c' 9 10
            Add-Excerpt 'curl/lib/vtls/schannel.h' 10 10
        }
        '^futures-channel$' { Add-Excerpt 'src/mpsc/queue.rs' 1 26 }
        '^granit-parser$' {
            foreach ($name in 'ChenYuheng-MIT', 'ChenYuheng-Apache', 'Ethiraric-MIT', 'Ethiraric-Apache') {
                Add-Notice ".licenses/$name" (Read-Text "$dir\.licenses\$name")
            }
        }
        '^image$' {
            $index.Add('  This software is based in part on the work of the Independent JPEG Group.')
            Add-Excerpt 'src/codecs/jpeg/transform.rs' 1 52
        }
        '^jiff-tzdb$' {
            if ((Read-Text "$dir\tzname.rs") -notmatch 'VERSION: .*?"(2026f)"') { throw "Review $id tzdata" }
            Add-Notice 'IANA Time Zone Database 2026f (data only), https://www.iana.org/time-zones' @'
Unless specified below, all files in the tz code and data (including
this LICENSE file) are in the public domain.

If the files date.c, newstrftime.3, and strftime.c are present, they
contain material derived from BSD and use the BSD 3-clause license.
'@
        }
        '^libm$' {
            Add-Excerpt 'src/math/acos.rs' 2 11
            Add-Excerpt 'src/math/pow.rs' 2 10
            Add-Excerpt 'src/math/k_tanf.rs' 2 10
            Add-Excerpt 'src/math/exp2f.rs' 3 25
            Add-Excerpt 'src/math/cbrt.rs' 1 5
        }
        '^libsqlite3-sys$' { Add-Excerpt 'sqlite3/sqlite3.c' 33 40 }
        '^libz-sys$' {
            # MSVC 会先查 vcpkg，即使启用了 static。只有随包 zlib 才对应以下声明。
            if ((Read-Text "$root\.cargo\config.toml") -cnotmatch '(?m)^VCPKGRS_NO_ZLIB\s*=') { throw "Review $id zlib source" }
            Add-Excerpt 'src/zlib/zlib.h' 1 29
            Add-Excerpt 'src/zlib/trees.c' 3 3
        }
        '^option-ext$' {
            # MPL 2.0 §3.2：直接附上可构建的源码，离线收件人也能取得原件。
            $index.Add("  Unmodified source under MPL-2.0 below; archive: https://crates.io/api/v1/crates/option-ext/$($p.version)/download")
            foreach ($file in 'Cargo.toml.orig', 'README.md', 'src/lib.rs', 'src/impl.rs') {
                Add-Notice "option-ext/$($file -replace '\.orig$', '')" (Read-Text "$dir\$file")
            }
        }
        '^qrcodegen$'    { Add-Excerpt 'src/lib.rs' 1 22 }
        '^read-fonts$'   { Add-Excerpt 'data/glyphlist.txt' 1 38 }
        '^regex-syntax$' { Add-Notice 'Unicode tables' (Read-Text "$dir\src\unicode_tables\LICENSE-UNICODE") }
        '^ring$' {
            foreach ($file in 'src/polyfill/once_cell/LICENSE-APACHE', 'src/polyfill/once_cell/LICENSE-MIT', 'third_party/fiat/LICENSE') {
                Add-Notice $file (Read-Text "$dir\$file")
            }
            Add-Excerpt 'src/polyfill/slice.rs' 1 23
        }
        '^schannel$'     { Add-Excerpt 'src/link.rs' 1 1 }
        '^schemars$'     { Add-Excerpt 'src/_private/regex_syntax.rs' 3 30 }
        '^serde_json$'   { Add-Excerpt 'src/lexical/mod.rs' 1 9 }
        '^spdx$'         { Add-Excerpt 'src/identifiers.rs' 2 2 }
        '^tracing-core$' { Add-Notice 'src/spin/LICENSE' (Read-Text "$dir\src\spin\LICENSE") }
        '^zlib-rs$'      { Add-Excerpt 'src/adler32/avx2.rs' 32 32 }
        '^zune-inflate$' { Add-Excerpt 'src/lib.rs' 1 5 }
    }
    if ($index.Count -eq $before) { throw "No license for $id in $dir" }

    if ($p.name -in $sourceCredits) {
        $credits = [Collections.Generic.SortedSet[string]]::new([StringComparer]::Ordinal)
        $sources = [IO.Directory]::GetFiles("$dir\src", '*.rs', 'AllDirectories')
        if ($p.name -eq 'ring') {
            # C 代码及预生成汇编的独立署名还散见于头文件和 Perl 生成器。
            $sources += [IO.Directory]::GetFiles("$dir\include", '*.h', 'AllDirectories')
            $sources += [IO.Directory]::GetFiles("$dir\crypto", '*', 'AllDirectories') -cmatch '\.(c|h|inl|S|pl)$'
        }
        foreach ($file in $sources) {
            foreach ($match in [regex]::Matches((Read-Text $file), '(?m)^[ \t/*!#]+((?:Portions )?Copyright (?:\(c\) |[12]).+)$')) {
                [void]$credits.Add(($match.Groups[1].Value.Trim() -creplace ' See the( COPYRIGHT)?$', ''))
            }
        }
        Add-Notice "$id source file notices" ($credits -join "`n")
    }
}

$lua = Read-Tool git '-C third_party/luajit rev-parse HEAD'
if ($lua -ne (Read-Tool git 'rev-parse HEAD:third_party/luajit')) { throw 'Initialize the pinned LuaJIT submodule' }
$audit.Add($lua)
$index.Add("`nLuaJIT 2.1 ($lua) - lua51.dll | MIT; includes Lua and dlmalloc")
Add-Notice 'LuaJIT COPYRIGHT' (Read-Text "$root\third_party\luajit\COPYRIGHT")
$index.Add("`nUnicode data (including CLDR, ICU4X and Unicode tables)")
Add-Notice 'https://www.unicode.org/license.txt' (Read-Text "$PSScriptRoot\licenses\Unicode-3.0.txt")

# rustc 随附的 COPYRIGHT-library.html 还包括其他平台与工具；仅取 Windows 标准库相关声明。
$rust = Read-Tool rustc '--version'
$audit.Add($rust)
$index.Add("`nRust standard library ($rust) | Apache-2.0 OR MIT")
$index.Add('  The Rust Project Developers (https://thanks.rust-lang.org); backtrace: 2014 Alex Crichton; mpmc: 2019 The Crossbeam Project Developers')
$index.Add('  Compiler builtins: 2003-2019 University of Illinois at Urbana-Champaign (Apache-2.0 WITH LLVM-exception)')
Add-Notice 'MIT' $mit
Add-Notice 'Apache-2.0' $apache
foreach ($license in 'LLVM-exception', 'Unicode-3.0') {
    Add-Notice $license (Read-Text "$rustDoc\licenses\$license.txt")
}
$library = Read-Text "$rustDoc\COPYRIGHT-library.html"
foreach ($crate in 'cfg-if-1.0.4', 'hashbrown-0.17.1', 'rustc-demangle-0.1.28', 'windows-link-0.2.1') {
    $section = [regex]::Match($library, "(?s)$([regex]::Escape($crate))</h3>.*?(?=<h3>|</body>)")
    $license = [regex]::Match($section.Value, '(?is)<code>license-mit</code></summary>\s*<pre>(.*?)</pre>')
    Add-Notice "$crate (MIT)" ([Net.WebUtility]::HtmlDecode($license.Groups[1].Value).Trim())
}

# 漏掉附加声明也必须中断。指纹只取已审计的发行依赖、原生库特性、声明和原文，不含本机路径或测试依赖。
$sha = [Security.Cryptography.SHA256]::Create()
try {
    $digest = [BitConverter]::ToString($sha.ComputeHash($utf8.GetBytes($audit -join "`0"))).Replace('-', '')
} finally {
    $sha.Dispose()
}
if ($digest -ne '7D09F44EE27FBE2DB67CC039EC87EFAF38713AC0CBB676E13AAA4A0E3D296530') {
    throw "Release dependencies or notices changed. Check missing files and review docs/third-party.md. Input SHA256: $digest"
}

# ZIP 更新只接受约定的文件名，项目许可与第三方声明共用随包文件。
$header = @"
NodeLane Island is licensed under the GNU General Public License version 3 only (GPL-3.0-only).
Source code: https://github.com/Wy2926/nodelane-island/tree/$(Read-Tool git 'rev-parse HEAD')

$(Read-Text "$root\LICENSE")

NodeLane Island - Third-party notices

$target | island
$($packages.Count) third-party Cargo packages (normal dependencies, including proc macros).
The index gives upstream license declarations and authors or project links.
[Tn] refers to the full text below. For alternative licenses, MIT is used
where offered, otherwise BSD, Boost or CC0 where offered. Additional notices apply.

Microsoft Visual C++ Runtime (including VCRUNTIME140.dll, if bundled)
© Microsoft Corporation. All rights reserved.
The distributor must verify its rights under the Microsoft Software License Terms
and Visual Studio Distributable Code list for the applicable edition and version.
Source for unmodified release DLLs: VC\Redist\MSVC\<version>\x64\Microsoft.VC*.CRT
This notice grants no redistribution rights.
https://visualstudio.microsoft.com/license-terms/
https://learn.microsoft.com/visualstudio/releases/2026/redistribution

QQ penguin logo (sidebar and About page): Tencent, used to identify the QQ group.
https://qzonestyle.gtimg.cn/qzone/qzact/act/external/tiqq/logo.png

Index
=====
"@
$body = for ($i = 0; $i -lt $texts.Count; $i++) { "===== [T$($i + 1)] =====`n$($texts[$i])" }
$output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputFile)
[void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($output))
$content = "$header`n$($index -join "`n")`n`n$($body -join "`n`n")`n"
[IO.File]::WriteAllText($output, $content.Replace("`r`n", "`n"), $utf8)
Write-Host "$($packages.Count) crates, $($icons.Count) default SVGs, $($texts.Count) distinct texts -> $output"
