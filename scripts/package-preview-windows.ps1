#requires -Version 7.4
[CmdletBinding()]
param([string]$Executable = 'target/release/XFM.exe')
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    $version = (Get-Content Cargo.toml | Select-String '^version = "(\d{4})\.(\d{3,4})\.(\d{1,2})"$').Matches[0].Groups
    $tag = 'v{0}{1:D4}{2:D2}' -f $version[1].Value,[int]$version[2].Value,[int]$version[3].Value
    if ((Get-Item -LiteralPath $Executable).VersionInfo.FileVersion -ne $tag) { throw 'Release version mismatch' }
    $dir = New-Item -ItemType Directory -Force -Path "target/preview/$tag"
    # 只有过渡版为旧更新器保留带序号的附件名
    $legacy = Get-Content packaging/legacy-asset-prefix.txt -TotalCount 1
    $prefix = if ($legacy -cmatch "^XFM-Preview-[1-9][0-9]*-$tag$") { $legacy } else { "XFM-$tag" }
    $zip = Join-Path $dir.FullName "$prefix-Windows-x64.zip"
    $temp = New-Item -ItemType Directory -Force -Path "target/preview-build/work-$([guid]::NewGuid().ToString('N'))"
    $stage = New-Item -ItemType Directory -Path "$temp/XFM"
    Copy-Item -LiteralPath $Executable -Destination "$stage/XFM.exe"
    Copy-Item -LiteralPath LICENSE -Destination "$stage/LICENSE.txt"
    Copy-Item -LiteralPath packaging/Preview.txt -Destination "$stage/Readme.txt"
    Copy-Item -LiteralPath vendor/gpui/LICENSE-APACHE -Destination "$stage/GPUI-LICENSE.txt"
    $licenses = cargo tree --locked --offline -p xfm --target x86_64-pc-windows-msvc -e normal --prefix none --format '{p} | {l}'
    if ($LASTEXITCODE -ne 0) { throw 'Cannot read license information' }
    $licenses -replace ' \([^)]*\)','' | Where-Object { $_ -notmatch '^xfm' } |
        Sort-Object -Unique | Set-Content "$stage/ThirdParty.txt" -Encoding utf8
    foreach ($notice in 'LICENSE-MIT', 'NOTICE') {
        $body = Get-Content -Raw -LiteralPath "vendor/vuio-media-info/$notice"
        if ([string]::IsNullOrWhiteSpace($body)) { throw "Empty vuio-media-info $notice" }
        Add-Content -LiteralPath "$stage/ThirdParty.txt" -Encoding utf8 -Value @('', "vuio-media-info / $notice", $body)
    }
    # 只在打包时提高标准 Deflate 压缩等级, 保留顶层 XFM 目录和可执行文件原始字节
    [IO.Compression.ZipFile]::CreateFromDirectory($stage.FullName, "$temp/preview.zip",
        [IO.Compression.CompressionLevel]::SmallestSize, $true)
    Expand-Archive -LiteralPath "$temp/preview.zip" -DestinationPath "$temp/check"
    $expected = 'LICENSE.txt','GPUI-LICENSE.txt','Readme.txt','ThirdParty.txt','XFM.exe'
    if (Compare-Object $expected (Get-ChildItem "$temp/check/XFM" -Force -Recurse).Name) { throw 'Unexpected ZIP contents' }
    foreach ($name in $expected) {
        $source = if ($name -eq 'XFM.exe') { $Executable } else { Join-Path $stage.FullName $name }
        if ((Get-FileHash -LiteralPath "$temp/check/XFM/$name").Hash -ne (Get-FileHash -LiteralPath $source).Hash) {
            throw "ZIP verification failed for $name"
        }
    }
    [IO.File]::Move("$temp/preview.zip",$zip)
    "ZIP: $zip"
    "Test copy: $temp/check/XFM/XFM.exe"
} finally {
    Pop-Location
}
