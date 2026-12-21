#requires -Version 7.4
[CmdletBinding()]
param([switch]$Apply)
$ErrorActionPreference = 'Stop'
$manifest = Join-Path (Split-Path -Parent $PSScriptRoot) 'Cargo.toml'
$content = [IO.File]::ReadAllText($manifest)
$pattern = [regex]'(?m)^version = "(?<year>\d{4})\.(?<day>\d{3,4})\.(?<seq>\d{1,2})"(?=\r?$)'
$matchesFound = $pattern.Matches($content)
if ($matchesFound.Count -ne 1) { throw 'Expected one date version in Cargo.toml' }
$old = $matchesFound[0].Groups
$inv = [Globalization.CultureInfo]::InvariantCulture
$previous = [DateTime]::ParseExact(('{0}{1:D4}' -f $old['year'].Value, [int]$old['day'].Value), 'yyyyMMdd', $inv)
$today = [DateTimeOffset]::UtcNow.ToOffset([TimeSpan]::FromHours(8)).Date
if ($previous -gt $today) { throw 'Version date is in the future' }
$seq = if ($previous -eq $today) { [int]$old['seq'].Value + 1 } else { 1 }
if ($seq -gt 99) { throw 'Daily sequence exhausted' }
$version = '{0}.{1}.{2}' -f $today.Year, ($today.Month * 100 + $today.Day), $seq
$label = 'v' + $today.ToString('yyyyMMdd', $inv) + $seq.ToString('00', $inv)
if ($Apply) {
    $updated = $pattern.Replace($content, ('version = "' + $version + '"'))
    Push-Location (Split-Path -Parent $manifest)
    try {
        [IO.File]::WriteAllText($manifest, $updated)
        cargo metadata --format-version 1 --offline --filter-platform x86_64-pc-windows-msvc | Out-Null
        if ($LASTEXITCODE) { throw 'Cargo metadata failed' }
    } catch {
        [IO.File]::WriteAllText($manifest, $content)
        throw
    } finally { Pop-Location }
}
Write-Output $label
