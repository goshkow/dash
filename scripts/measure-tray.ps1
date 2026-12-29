# Passive sampling only. Do not start a client, send messages to its window,
# or change its working set. CPU is expressed as a percentage of one core.
[CmdletBinding()]
param(
    [ValidateRange(1, 2147483647)] [int] $LauncherProcessId,
    [ValidateRange(1, 3600)] [int] $Seconds = 30,
    [ValidateRange(1, 30)] [int] $Interval = 2
)

$ErrorActionPreference = 'Stop'
if (!$PSBoundParameters.ContainsKey('LauncherProcessId')) {
    $instances = @(Get-Process -Name DASH -ErrorAction SilentlyContinue)
    if ($instances.Count -ne 1) { throw 'Specify a single running DASH PID with -LauncherProcessId.' }
    $LauncherProcessId = $instances[0].Id
}
$app = [Diagnostics.Process]::GetProcessById($LauncherProcessId)
try {
    if ($app.ProcessName -notmatch '^DASH(?:-[0-9][\w.-]*)?$') { throw 'Expected a running DASH process.' }
    if (!('DashDiagnostics.TrayState' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
namespace DashDiagnostics {
    public static class TrayState {
        private delegate bool Visit(IntPtr hwnd, IntPtr data);
        [DllImport("user32.dll")] private static extern bool EnumWindows(Visit visit, IntPtr data);
        [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
        [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern IntPtr GetProp(IntPtr hwnd, string key);
        [DllImport("user32.dll")] private static extern bool IsIconic(IntPtr hwnd);
        [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hwnd);

        // Same per-window markers as src/instance.rs and src/instance/tray.rs.
        // An overlay or messenger window must never count as a restored launcher.
        public static string Read(uint pid) {
            string state = "Unavailable";
            EnumWindows(delegate(IntPtr hwnd, IntPtr unused) {
                uint owner;
                if (GetWindowThreadProcessId(hwnd, out owner) == 0 || owner != pid ||
                    GetProp(hwnd, "DASH.Launcher.MainWindow.6ee008ff") != hwnd) return true;
                bool visible = IsWindowVisible(hwnd);
                bool tray = GetProp(hwnd, "DASH.Launcher.Tray.6ee008ff") == hwnd;
                state = tray ? (visible ? "Transition" : "Tray")
                             : !visible ? "Hidden" : IsIconic(hwnd) ? "Minimized" : "Window";
                return false;
            }, IntPtr.Zero);
            return state;
        }
    }
}
'@
    }
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $last = $null
    while ($true) {
        $app.Refresh()
        if ($app.HasExited) { break }
        try {
            $mode = [DashDiagnostics.TrayState]::Read($app.Id)
            $now = $watch.Elapsed.TotalSeconds
            $cpu = $app.TotalProcessorTime.TotalSeconds
            $resident = $app.WorkingSet64
            $privateBytes = $app.PrivateMemorySize64
        } catch {
            if ($app.HasExited) { break }
            throw
        }
        # Skip CPU for the first sample and any interval spanning a mode change.
        $load = if ($last -and $last.Mode -eq $mode -and $now -gt $last.Time) {
            [Math]::Round(100 * ($cpu - $last.Cpu) / ($now - $last.Time), 2)
        }
        [pscustomobject]@{
            Seconds = [Math]::Round($now, 2)
            Mode = $mode
            ResidentMiB = [Math]::Round($resident / 1MB, 2)
            PrivateMiB = [Math]::Round($privateBytes / 1MB, 2)
            CorePercent = $load
        }
        $last = @{ Mode = $mode; Time = $now; Cpu = $cpu }
        $wait = [Math]::Min([double]$Interval, $Seconds - $now)
        if ($wait -le 0 -or $app.WaitForExit([int][Math]::Ceiling($wait * 1000))) { break }
    }
    if ($app.HasExited) {
        [pscustomobject]@{
            Seconds = [Math]::Round($watch.Elapsed.TotalSeconds, 2)
            Mode = 'Exited'
            ResidentMiB = $null
            PrivateMiB = $null
            CorePercent = $null
        }
    }
} finally {
    $app.Dispose()
}
