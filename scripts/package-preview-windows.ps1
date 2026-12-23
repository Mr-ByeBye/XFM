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
    Copy-Item -LiteralPath LICENSE -Destination "$stage/LICENSE.txt"
    Copy-Item -LiteralPath vendor/gpui/LICENSE-APACHE -Destination "$stage/GPUI-LICENSE.txt"
    & "$PSScriptRoot/windows-notices.ps1" -OutputFile "$stage/ThirdParty.txt"
    $files = [ordered]@{
        'XFM/XFM.exe' = (Resolve-Path -LiteralPath $Executable).Path
        'XFM/LICENSE.txt' = "$stage/LICENSE.txt"
        'XFM/GPUI-LICENSE.txt' = "$stage/GPUI-LICENSE.txt"
        'XFM/ThirdParty.txt' = "$stage/ThirdParty.txt"
    }
    $archive = [IO.Compression.ZipFile]::Open("$temp/preview.zip", [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($name in $files.Keys) {
            if (!(Get-Item -LiteralPath $files[$name]).Length) { throw "Empty file: $name" }
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive,
                $files[$name], $name, [IO.Compression.CompressionLevel]::SmallestSize)
        }
    } finally { $archive.Dispose() }
    $archive = [IO.Compression.ZipFile]::OpenRead("$temp/preview.zip")
    try {
        if (Compare-Object -CaseSensitive @($files.Keys) @($archive.Entries.FullName)) {
            throw 'Unexpected ZIP contents'
        }
    } finally { $archive.Dispose() }
    Expand-Archive -LiteralPath "$temp/preview.zip" -DestinationPath "$temp/check"
    foreach ($name in $files.Keys) {
        if ((Get-FileHash -LiteralPath "$temp/check/$name").Hash -ne (Get-FileHash -LiteralPath $files[$name]).Hash) {
            throw "ZIP verification failed for $name"
        }
    }
    [IO.File]::Move("$temp/preview.zip",$zip)
    "ZIP: $zip"
    "Test copy: $temp/check/XFM/XFM.exe"
} finally {
    Pop-Location
}
