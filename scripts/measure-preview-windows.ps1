#requires -Version 7.4
param([ValidateRange(1,9999)][int]$Baseline=17,[ValidateRange(1,9999)][int]$Candidate=18)
$ErrorActionPreference='Stop'
$project=Split-Path -Parent $PSScriptRoot
$parent=Get-Item -LiteralPath (Join-Path $project '.xfm-local')
if($parent.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)){throw 'Benchmark directory is a link'}
$root=New-Item -ItemType Directory -Path (Join-Path $parent.FullName ('preview-bench-'+[guid]::NewGuid().ToString('N')))
$dir=New-Item -ItemType Directory -Path (Join-Path $root.FullName 'samples')
$probe=$env:XFM_BROWSE_PROBE
try {
    $env:XFM_BROWSE_PROBE='1'
    foreach($i in 1..1000){[IO.File]::Create((Join-Path $dir.FullName "$i.txt")).Dispose()}
    foreach($round in 0..5){
        $order=if($round%2){$Candidate,$Baseline}else{$Baseline,$Candidate}
        foreach($version in $order){
            $exe=(Resolve-Path -LiteralPath (Join-Path $project "target/versions/0.0.$version/XFM.exe")).Path
            $log=Join-Path $root.FullName "$version-$round.log"
            $watch=[Diagnostics.Stopwatch]::StartNew()
            $child=Start-Process -FilePath $exe -WorkingDirectory $project -WindowStyle Hidden -ArgumentList ('"'+$dir.FullName+'"') -RedirectStandardError $log -PassThru
            try {
                # 隐藏窗口不会稳定地产生下一帧回调. 仅测量输入队列首次空闲, 不把它当作首帧耗时
                if(!$child.WaitForInputIdle(12000)){throw 'Probe did not reach input idle'}
                $elapsed=$watch.ElapsedMilliseconds
                Start-Sleep -Milliseconds 1000
                if($child.HasExited){throw 'Probe exited unexpectedly'}
                $child.Refresh()
                [pscustomobject]@{Version=$version; Round=$round; InputIdleMs=$elapsed; PrivateMiB=[Math]::Round($child.PrivateMemorySize64/1MB,2)}
            } finally {
                if(!$child.HasExited) {
                    $null=$child.CloseMainWindow()
                    if(!$child.WaitForExit(500)){$child.Kill();$child.WaitForExit()}
                }
                $child.Dispose()
            }
        }
    }
} finally {
    $env:XFM_BROWSE_PROBE=$probe
    $result=Get-Item -LiteralPath $root.FullName
    if($result.Parent.FullName -eq $parent.FullName -and $result.Name -match '^preview-bench-[0-9a-f]{32}$' -and !$result.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)){
        Remove-Item -LiteralPath $result.FullName -Force -Recurse
    }
}
