#requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$BaselineProbe,
    [Parameter(Mandatory)][string]$CandidateProbe,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [ValidateRange(1,20)][int]$Rounds = 5
)
$ErrorActionPreference = 'Stop'
if (!$IsWindows) { throw 'Windows only' }
$probes = @{
    Baseline = (Get-Item -LiteralPath $BaselineProbe).FullName
    Candidate = (Get-Item -LiteralPath $CandidateProbe).FullName
}
$root = (New-Item -ItemType Directory -Path $OutputDirectory).FullName
$saved = @{}
foreach ($key in 'XFM_SESSION_DIR','XFM_PREVIEW_FIXTURE','XFM_PREVIEW_CASE') {
    $saved[$key] = [Environment]::GetEnvironmentVariable($key)
}
try {
    $env:XFM_SESSION_DIR = Join-Path $root 'profile'
    $env:XFM_PREVIEW_FIXTURE = Join-Path $root 'xfm-preview-samples'
    & $probes.Baseline --exact preview::probe::fixtures --ignored --nocapture > (Join-Path $root 'fixtures.log') 2>&1
    if ($LASTEXITCODE) { throw 'Cannot create preview samples' }
    $checksums = @{}
    $rows = foreach ($round in 1..$Rounds) {
        $order = if ($round % 2) { 'Baseline','Candidate' } else { 'Candidate','Baseline' }
        foreach ($name in 'short.txt','large.txt','crlf.log','code.rs','notes.md','photo.jpg','screen.png','icon.svg','many.zip') {
            $env:XFM_PREVIEW_CASE = $name
            foreach ($tag in $order) {
                $log = Join-Path $root "$tag-$round-$name.log"
                & $probes[$tag] --exact preview::probe::request_timing --ignored --nocapture > $log 2>&1
                if ($LASTEXITCODE) { throw "Preview probe failed, see $log" }
                $lines = Get-Content -LiteralPath $log
                $times = @($lines | Where-Object { $_ -like "TIMING $name *" })
                $memory = @($lines | Where-Object { $_ -like "MEMORY $name *" })
                if ($times.Count -ne 12 -or $memory.Count -ne 1) { throw "Incomplete results in $log" }
                $values = $memory[0].Split(' ')
                $sha = $memory[0].Split('[')[1] -replace '[^0-9a-f]', ''
                if ($sha.Length -ne 64 -or ($checksums.ContainsKey($name) -and $sha -cne $checksums[$name])) {
                    throw "Preview content mismatch in $log"
                }
                $checksums[$name] = $sha
                $data = [ordered]@{
                    Label = $tag
                    Round = $round
                    File = $name
                    Bytes = (Get-Item -LiteralPath (Join-Path $env:XFM_PREVIEW_FIXTURE $name)).Length
                    IdlePrivate = [long]$values[2]
                    HeldPrivate = [long]$values[3]
                    ReleasedPrivate = [long]$values[4]
                    PeakCommit = [long]$values[5]
                    PeakWorkingSet = [long]$values[6]
                    OutputSHA256 = $sha
                }
                foreach ($i in 0..11) {
                    if (!$times[$i].StartsWith("TIMING $name $i ")) { throw "Invalid timing in $log" }
                    $data["Request${i}Us"] = [long]$times[$i].Split(' ')[3]
                }
                [pscustomobject]$data
            }
        }
        Write-Verbose "Finished round $round"
    }
    $rows | Export-Csv -LiteralPath (Join-Path $root 'content.csv') -NoTypeInformation
} finally {
    foreach ($key in $saved.Keys) { [Environment]::SetEnvironmentVariable($key, $saved[$key]) }
}
