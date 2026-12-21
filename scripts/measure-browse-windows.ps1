#requires -Version 7.4
[CmdletBinding()]
param([int[]]$Counts = @(1000, 10000, 100000))

$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $PSScriptRoot
$exe = (Resolve-Path -LiteralPath (Join-Path $project 'target/release/XFM.exe')).Path
$parent = New-Item -ItemType Directory -Force -Path (Join-Path $project '.xfm-local')
if ($parent.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) { throw 'Benchmark root cannot be a reparse point.' }
$root = New-Item -ItemType Directory -Path (Join-Path $parent.FullName ('browse-' + [guid]::NewGuid().ToString('N')))
$previousProbe = $env:XFM_BROWSE_PROBE
$env:XFM_BROWSE_PROBE = '1'
try {
    foreach ($count in $Counts) {
        if ($count -notin @(1000, 10000, 100000)) { throw "Unsupported fixture size: $count" }
        $dir = New-Item -ItemType Directory -Path (Join-Path $root.FullName "$count")
        for ($i = 1; $i -le $count; $i++) {
            [IO.File]::Create((Join-Path $dir.FullName ('file{0:D6}.txt' -f $i))).Dispose()
        }
        $stderr = Join-Path $root.FullName "$count.log"
        $start = @{
            FilePath = $exe
            WindowStyle = 'Normal'
            WorkingDirectory = $project
            ArgumentList = ('"' + $dir.FullName + '"')
            RedirectStandardError = $stderr
            PassThru = $true
        }
        $app = Start-Process @start
        try {
            $deadline = [DateTime]::UtcNow.AddSeconds(45)
            do {
                if ($app.HasExited) { throw (Get-Content -LiteralPath $stderr -Raw) }
                $lines = Get-Content -LiteralPath $stderr -Raw
                if ($lines -match "XFM_BROWSE ready_ms=(\d+) entries=$count max_ui_tick_ms=(\d+)") { break }
                if ([DateTime]::UtcNow -gt $deadline) { throw "No matching ready frame for $count entries. $lines" }
                Start-Sleep -Milliseconds 15
            } while ($true)
            $app.Refresh()
            $firstFrame = if ($lines -match 'XFM_START first_frame_ms=(\d+)') { [int]$Matches[1] } else { $null }
            $preview = if ($lines -match 'XFM_BROWSE preview_ms=(\d+)') { [int]$Matches[1] } else { $null }
            $null = $lines -match "ready_ms=(\d+) entries=$count max_ui_tick_ms=(\d+)"
            [pscustomobject]@{
                Entries = $count
                FirstFrameMs = $firstFrame
                PreviewMs = $preview
                ReadyMs = [int]$Matches[1]
                MaxUiTickMs = [int]$Matches[2]
                WorkingSetMiB = [math]::Round($app.WorkingSet64 / 1MB, 2)
                PrivateMiB = [math]::Round($app.PrivateMemorySize64 / 1MB, 2)
                Responding = $app.Responding
            }
        } finally {
            if (!$app.HasExited) {
                $null = $app.CloseMainWindow()
                if (!$app.WaitForExit(2000)) { $app.Kill(); $app.WaitForExit() }
            }
            $app.Dispose()
        }
    }
} finally {
    $env:XFM_BROWSE_PROBE = $previousProbe
    $resolved = Get-Item -LiteralPath $root.FullName
    if ($resolved.Parent.FullName -eq $parent.FullName -and $resolved.Name -match '^browse-[0-9a-f]{32}$' -and
        !$resolved.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) {
        Remove-Item -LiteralPath $resolved.FullName -Recurse -Force
    }
}
