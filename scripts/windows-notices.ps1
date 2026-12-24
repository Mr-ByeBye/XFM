#requires -Version 7.4
[CmdletBinding()]
param([Parameter(Mandatory)][string]$OutputFile)
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    $target = 'x86_64-pc-windows-msvc'
    $tree = cargo tree --locked --offline -p xfm --target $target -e normal --prefix none --format '{p}'
    if ($LASTEXITCODE) { throw 'Cannot read dependency tree' }
    $used = @{}
    foreach ($line in $tree) {
        if ($line -match '^(\S+) v(\S+)') { $used["$($Matches[1])-$($Matches[2])"] = $true }
    }
    $metadata = cargo metadata --locked --offline --format-version 1 --filter-platform $target
    if ($LASTEXITCODE) { throw 'Cannot read dependency metadata' }
    $packages = ($metadata | ConvertFrom-Json -AsHashtable -Depth 80).packages
    $index = [Collections.Generic.List[string]]::new()
    $texts = [Collections.Generic.Dictionary[string,object]]::new([StringComparer]::Ordinal)
    function Add-NoticeText($label, $file) {
        $body = [IO.File]::ReadAllText($file).Replace("`r`n","`n").TrimEnd()
        if (!$body) { throw "Empty notice for $label" }
        if (!$texts.ContainsKey($body)) { $texts[$body] = [Collections.Generic.List[string]]::new() }
        $texts[$body].Add($label)
    }
    foreach ($pkg in $packages) {
        $id = "$($pkg.name)-$($pkg.version)"
        if (!$used.ContainsKey($id) -or $pkg.name -match '^xfm(-|$)') { continue }
        $root = Split-Path -LiteralPath $pkg.manifest_path
        $files = @(Get-ChildItem -LiteralPath $root -File | Where-Object Name -Match '^(licen[cs]e|copying|copyright|unlicense|notice)([-.].*)?$')
        $extra = "packaging/windows/licenses/$id.txt"
        if (Test-Path -LiteralPath $extra) { $files += Get-Item -LiteralPath $extra }
        if ($pkg.license_file) { $files += Get-Item -LiteralPath $pkg.license_file }
        if (!$files -and $pkg.name -in 'rust-i18n-macro','rust-i18n-support') {
            $files += Get-Item -LiteralPath ($packages | Where-Object { $_.name -eq 'rust-i18n' -and $_.version -eq $pkg.version } | ForEach-Object { Join-Path (Split-Path $_.manifest_path) LICENSE })
        }
        $credit = ''
        if (!$files) {
            $credit = " | $($pkg.authors -join ', ')"
            if ($pkg.license -eq 'MIT') {
                if ($id -notin 'convert_case-0.4.0','seahash-4.1.0') { throw "Review missing MIT notice for $id" }
                $credit += ' | MIT terms in LICENSE.txt'
            }
        }
        $index.Add("$id | $($pkg.license)$credit")
        foreach ($file in ($files | Sort-Object FullName -Unique)) { Add-NoticeText "$id / $($file.Name)" $file.FullName }
    }
    $index.Add('libjpeg-turbo-3.2.2 | IJG and BSD-3-Clause')
    $index.Add('This software is based in part on the work of the Independent JPEG Group.')
    foreach ($name in 'LICENSE.md','README.ijg') {
        Add-NoticeText "libjpeg-turbo-3.2.2 / $name" (Get-Item -LiteralPath "vendor/libjpeg-turbo/$name").FullName
    }
    $index.Sort([StringComparer]::Ordinal)
    $sections = foreach ($pair in $texts.GetEnumerator()) {
        $pair.Value.Sort([StringComparer]::Ordinal)
        ($pair.Value -join "`n") + "`n`n" + $pair.Key
    }
    [Array]::Sort($sections,[StringComparer]::Ordinal)
    $text = "XFM - Windows x64 third-party licenses and acknowledgments`n`n" + ($index -join "`n") + "`n`n" + ($sections -join "`n`n") + "`n"
    foreach ($required in 'gpui-0.2.2 / LICENSE-APACHE','vuio-media-info-0.1.8 / LICENSE-MIT','vuio-media-info-0.1.8 / NOTICE','pinyin-0.11.0 / LICENSE') {
        if (!$text.Contains($required)) { throw "Missing $required" }
    }
    [IO.File]::WriteAllText($OutputFile, $text)
    "Checked $($index.Count) packages and $($texts.Count) distinct notices"
} finally { Pop-Location }
