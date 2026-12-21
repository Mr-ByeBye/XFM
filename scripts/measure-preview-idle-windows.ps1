#requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Baseline,
    [Parameter(Mandatory)][string]$Candidate,
    [string]$PreviewSamples,
    [switch]$Stress,
    [ValidateRange(1,20)][int]$Rounds = 5
)
$ErrorActionPreference = 'Stop'
if (!$IsWindows) { throw 'This benchmark requires Windows' }
if ($Stress -and !$PreviewSamples) { throw '-Stress needs -PreviewSamples' }
$repeats = if ($Stress) { 20 } else { 1 }
$delay = if ($Stress) { 370 } else { 900 }
$steps = @('a.jpg') + (@('b.png','a.jpg') * $repeats) + @('')

# 窗口在独立桌面正常布局, 不切换桌面, 不操作用户键鼠. 创建失败时禁止回退
if (!('XfmIdleDesktop' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Collections;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;

public sealed class XfmIdleDesktop : IDisposable {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct StartupInfo {
        public int Size;
        public string Reserved, Desktop, Title;
        public uint X, Y, Width, Height, Columns, Rows, Fill, Flags;
        public ushort Show, ExtraSize;
        public IntPtr Extra, Input, Output, Error;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct ProcessInfo {
        public IntPtr Process, Thread;
        public int Pid, Tid;
    }
    [DllImport("user32", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr CreateDesktopW(string name, IntPtr device, IntPtr mode, uint flags, uint access, IntPtr security);
    [DllImport("user32")] static extern bool CloseDesktop(IntPtr desktop);
    delegate bool Visitor(IntPtr window, IntPtr data);
    [DllImport("user32")] static extern bool EnumDesktopWindows(IntPtr desktop, Visitor visit, IntPtr data);
    [DllImport("user32")] static extern int GetWindowThreadProcessId(IntPtr window, out int pid);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32")] static extern bool PostMessageW(IntPtr window, uint message, IntPtr w, IntPtr l);
    [DllImport("kernel32", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CreateProcessW(string exe, StringBuilder command, IntPtr processSecurity, IntPtr threadSecurity,
        bool inherit, uint flags, byte[] env, string cwd, ref StartupInfo info, out ProcessInfo result);
    [DllImport("kernel32")] static extern bool CloseHandle(IntPtr handle);

    readonly string name = "xfm-idle-" + Guid.NewGuid().ToString("N");
    IntPtr desktop;
    public XfmIdleDesktop() {
        // READOBJECTS | CREATEWINDOW | CREATEMENU | ENUMERATE | WRITEOBJECTS
        desktop = CreateDesktopW(name, IntPtr.Zero, IntPtr.Zero, 0, 0xC7, IntPtr.Zero);
        if (desktop == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error());
    }
    public void Dispose() {
        if (desktop != IntPtr.Zero) CloseDesktop(desktop);
        desktop = IntPtr.Zero;
    }
    public Process Start(string exe, string samples, string profile) {
        if (desktop == IntPtr.Zero) throw new ObjectDisposedException(name);
        var env = new SortedDictionary<string,string>(StringComparer.OrdinalIgnoreCase);
        foreach (DictionaryEntry item in Environment.GetEnvironmentVariables()) {
            string key = (string)item.Key;
            if (!key.StartsWith("XFM_", StringComparison.OrdinalIgnoreCase)) env[key] = (string)item.Value;
        }
        env["XFM_BROWSE_PROBE"] = "1";
        env["XFM_SESSION_DIR"] = profile;
        var block = new StringBuilder();
        foreach (var pair in env) block.Append(pair.Key).Append('=').Append(pair.Value).Append('\0');
        var bytes = Encoding.Unicode.GetBytes(block.Append('\0').ToString());
        var startup = new StartupInfo { Size = Marshal.SizeOf<StartupInfo>(), Desktop = name };
        var command = new StringBuilder("\"" + exe + "\" \"" + samples + "\"");
        // CREATE_UNICODE_ENVIRONMENT | BELOW_NORMAL_PRIORITY_CLASS, 不继承调用者的桌面句柄
        if (!CreateProcessW(exe, command, IntPtr.Zero, IntPtr.Zero, false, 0x4400, bytes,
                            profile, ref startup, out var child))
            throw new Win32Exception(Marshal.GetLastWin32Error());
        try {
            var process = Process.GetProcessById(child.Pid);
            _ = process.Handle;
            return process;
        } finally {
            CloseHandle(child.Thread);
            CloseHandle(child.Process);
        }
    }
    public IntPtr Window(int pid) {
        if (desktop == IntPtr.Zero) throw new ObjectDisposedException(name);
        IntPtr found = IntPtr.Zero;
        EnumDesktopWindows(desktop, (hwnd, _) => {
            if (GetWindowThreadProcessId(hwnd, out int owner) != 0 && owner == pid && IsWindowVisible(hwnd)) {
                // 排除同一进程创建的无标题辅助窗口
                var title = new StringBuilder(256);
                if (GetWindowTextW(hwnd, title, title.Capacity) > 0 && !title.ToString().EndsWith("XFM 快速预览"))
                    found = hwnd;
            }
            return found == IntPtr.Zero;
        }, IntPtr.Zero);
        return found;
    }
    [DllImport("user32", CharSet=CharSet.Unicode)]
    static extern int GetWindowTextW(IntPtr hwnd, StringBuilder text, int count);
    public IntPtr Preview(int pid, string file) {
        if (desktop == IntPtr.Zero) throw new ObjectDisposedException(name);
        IntPtr found = IntPtr.Zero;
        EnumDesktopWindows(desktop, (hwnd, _) => {
            if (GetWindowThreadProcessId(hwnd, out int owner) != 0 && owner == pid && IsWindowVisible(hwnd)) {
                var title = new StringBuilder(256);
                GetWindowTextW(hwnd, title, title.Capacity);
                if (title.ToString().EndsWith("XFM 快速预览") &&
                    (String.IsNullOrEmpty(file) || title.ToString().StartsWith(file + " - "))) found = hwnd;
            }
            return found == IntPtr.Zero;
        }, IntPtr.Zero);
        return found;
    }
    // 只投递至本桌面中已验证的测试进程, 不切换前台, 不注入真实输入
    public void Key(Process child, IntPtr window, int vk) {
        if (desktop == IntPtr.Zero || window == IntPtr.Zero || child.HasExited)
            throw new InvalidOperationException("Test window closed");
        bool valid = false;
        EnumDesktopWindows(desktop, (hwnd, _) => {
            valid = hwnd == window && GetWindowThreadProcessId(hwnd, out int owner) != 0 && owner == child.Id;
            return !valid;
        }, IntPtr.Zero);
        if (!valid || !PostMessageW(window, 0x100, (IntPtr)vk, (IntPtr)1)
                   || !PostMessageW(window, 0x101, (IntPtr)vk, (IntPtr)(-1073741823)))
            throw new InvalidOperationException("Input target not found");
    }
    public void Stop(Process process) {
        using (process) {
            if (process.HasExited) return;
            var window = Window(process.Id);
            if (window != IntPtr.Zero) PostMessageW(window, 0x0010, IntPtr.Zero, IntPtr.Zero); // WM_CLOSE
            if (!process.WaitForExit(1500)) { process.Kill(); process.WaitForExit(); }
        }
    }
}
'@
}

$files = @{Baseline = Get-Item -LiteralPath $Baseline; Candidate = Get-Item -LiteralPath $Candidate}
$desktop = [XfmIdleDesktop]::new()
$root = $null
try {
    $root = [IO.Directory]::CreateTempSubdirectory('xfm-preview-idle-')
    $samples = $root.CreateSubdirectory('samples').FullName
    if ($PreviewSamples) {
        Copy-Item -LiteralPath (Join-Path $PreviewSamples 'photo.jpg') -Destination "$samples/a.jpg"
        Copy-Item -LiteralPath (Join-Path $PreviewSamples 'screen.png') -Destination "$samples/b.png"
    } else {
        foreach ($i in 1..1000) { [IO.File]::Open("$samples/$i.txt", [IO.FileMode]::CreateNew).Dispose() }
    }
    # 第 0 轮预热, 后续各轮交替顺序. 连续切换仅观察进程内趋势, 不预热
    foreach ($round in ([int][bool]$Stress)..$Rounds) {
        $order = if ($round % 2) { 'Candidate','Baseline' } else { 'Baseline','Candidate' }
        foreach ($label in $order) {
            $file = $files[$label]
            $profile = $root.CreateSubdirectory("$label-$round").FullName
            $watch = [Diagnostics.Stopwatch]::StartNew()
            $app = $desktop.Start($file.FullName, $samples, $profile)
            try {
                if (!$app.WaitForInputIdle(12000)) { throw 'Input idle timeout' }
                $idle = $watch.ElapsedMilliseconds
                while ($desktop.Window($app.Id) -eq [IntPtr]::Zero) {
                    if ($app.HasExited -or $watch.ElapsedMilliseconds -gt 15000) { throw "No isolated XFM window for $label" }
                    Start-Sleep -Milliseconds 50
                }
                Start-Sleep -Seconds 2
                $points = foreach ($i in 1..5) {
                    Start-Sleep -Milliseconds 200
                    $app.Refresh()
                    if ($app.HasExited) { throw "Unexpected exit for $label" }
                    $app.PrivateMemorySize64
                }
                if ($app.Path -ne $file.FullName -or $desktop.Window($app.Id) -eq [IntPtr]::Zero) {
                    throw 'Process or isolated desktop window changed'
                }
                $workingSet = $app.WorkingSet64
                $sequence = [ordered]@{}
                if ($PreviewSamples) {
                    $main = $desktop.Window($app.Id)
                    $desktop.Key($app, $main, 0x24) # Home
                    Start-Sleep -Milliseconds 200
                    $desktop.Key($app, $main, 0x20) # Space
                    $window = [IntPtr]::Zero
                    foreach ($step in $steps) {
                        if ($window -ne [IntPtr]::Zero) {
                            $key = switch ($step) { 'b.png' { 0x27 } 'a.jpg' { 0x25 } default { 0x20 } }
                            $desktop.Key($app, $window, $key)
                        }
                        $deadline = $watch.ElapsedMilliseconds + 3000
                        do {
                            Start-Sleep -Milliseconds 40
                            $window = $desktop.Preview($app.Id, $step)
                            if ($watch.ElapsedMilliseconds -gt $deadline -or $app.HasExited) {
                                throw "Preview transition failed for $label at '$step'"
                            }
                        } while ([bool]$step -ne ($window -ne [IntPtr]::Zero))
                        Start-Sleep -Milliseconds $delay
                        $app.Refresh()
                        if ($app.HasExited -or $window -ne $desktop.Preview($app.Id, $step)) { throw 'Unstable preview window' }
                        $field = if ($Stress) { "Step$($sequence.Count)" } else {
                            @('JpegMiB','PngMiB','RevisitMiB','ClosedMiB')[$sequence.Count]
                        }
                        $sequence[$field] = [math]::Round($app.PrivateMemorySize64 / 1MB, 3)
                    }
                }
                $result = [ordered]@{
                    Label = $label
                    Version = $file.VersionInfo.FileVersion
                    Round = $round
                    InputIdleMs = $idle
                    PrivateMiB = [math]::Round(($points | Sort-Object)[2] / 1MB, 3)
                    WorkingSetMiB = [math]::Round($workingSet / 1MB, 3)
                }
                [pscustomobject]($result + $sequence)
            } finally { $desktop.Stop($app) }
        }
    }
} finally {
    $desktop.Dispose()
    if ($null -ne $root) {
        $item = Get-Item -LiteralPath $root.FullName
        if ($item.Parent.FullName -eq [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetTempPath()) -and
            $item.Name -like 'xfm-preview-idle-*' -and !$item.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) {
            Remove-Item -LiteralPath $item.FullName -Recurse -Force
        }
    }
}
