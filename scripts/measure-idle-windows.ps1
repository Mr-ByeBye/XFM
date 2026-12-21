#requires -Version 7.4
[CmdletBinding()]
param(
    [string]$Executable = 'target/release/XFM.exe',
    [ValidateRange(1,20)][int]$Rounds = 5,
    [ValidateRange(1,60)][int]$Seconds = 5,
    [switch]$Visible
)
$ErrorActionPreference = 'Stop'
$exe = Get-Item -LiteralPath $Executable
$originalProbe = $env:XFM_BROWSE_PROBE
$folder = [IO.Directory]::CreateTempSubdirectory('xfm-idle-')
$files = [Collections.Generic.List[string]]::new()
try {
    $env:XFM_BROWSE_PROBE = '1'
    foreach ($i in 1..1000) {
        $name = Join-Path $folder.FullName "$i.txt"
        [IO.File]::Open($name, [IO.FileMode]::CreateNew).Dispose()
        $files.Add($name)
    }
    foreach ($round in 0..$Rounds) {
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $style = if ($Visible) { 'Normal' } else { 'Hidden' }
        $app = Start-Process -FilePath $exe.FullName -WindowStyle $style -ArgumentList ('"'+$folder.FullName+'"') -PassThru
        try {
            if (!$app.WaitForInputIdle(12000)) { throw 'Input idle timeout' }
            $idle = $clock.ElapsedMilliseconds
            Start-Sleep -Seconds 2
            $app.Refresh()
            $before = $app.TotalProcessorTime
            $clock.Restart()
            Start-Sleep -Seconds $Seconds
            $app.Refresh()
            $elapsed = $clock.Elapsed.TotalSeconds
            $cpu = ($app.TotalProcessorTime - $before).TotalSeconds
            if ($app.HasExited) { throw 'Unexpected process exit' }
            [pscustomobject]@{
                Version = $exe.VersionInfo.ProductVersion
                Round = $round
                InputIdleMs = $idle
                PrivateMiB = [Math]::Round($app.PrivateMemorySize64 / 1MB,2)
                WorkingSetMiB = [Math]::Round($app.WorkingSet64 / 1MB,2)
                CpuPercent = [Math]::Round(100 * $cpu / $elapsed / [Environment]::ProcessorCount,4)
                CpuMs = [Math]::Round(1000 * $cpu,2)
            }
        } finally {
            if (!$app.HasExited) {
                $null = $app.CloseMainWindow()
                if (!$app.WaitForExit(1500)) { $app.Kill(); $app.WaitForExit() }
            }
            $app.Dispose()
        }
    }
} finally {
    $env:XFM_BROWSE_PROBE = $originalProbe
    $folder.Refresh()
    if ($folder.Exists -and !$folder.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) {
        foreach ($file in $files) { [IO.File]::Delete($file) }
        $folder.Delete($false)
    }
}
