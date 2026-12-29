# Local inventory only. Keeps the caller's environment and the signed-in DASH session intact.
[CmdletBinding()]
param(
    [string] $Binary = (Join-Path $PSScriptRoot '..\dist\DASH-2.0.0-neon-x64.exe'),
    [ValidateRange(1, 25)] [int] $Runs = 4
)

$ErrorActionPreference = 'Stop'
$file = Get-Item -LiteralPath $Binary
if ($file.PSIsContainer -or $file.Extension -ne '.exe') { throw 'Expected a DASH executable.' }

for ($sample = 1; $sample -le $Runs; $sample++) {
    $job = [Diagnostics.Process]::new()
    try {
        $job.StartInfo.FileName = $file.FullName
        $job.StartInfo.WorkingDirectory = $file.DirectoryName
        $job.StartInfo.Arguments = '--check-library'
        $job.StartInfo.UseShellExecute = $false
        $job.StartInfo.CreateNoWindow = $true
        $job.StartInfo.WindowStyle = 'Hidden'
        $job.StartInfo.RedirectStandardOutput = $true
        $job.StartInfo.RedirectStandardError = $true
        $job.StartInfo.EnvironmentVariables['DASH_SCAN_TIMINGS'] = '1'
        $before = [DateTime]::UtcNow
        $watch = [Diagnostics.Stopwatch]::StartNew()
        if (!$job.Start()) { throw 'Could not start the inventory check.' }
        $stdout = $job.StandardOutput.ReadToEndAsync()
        $stderr = $job.StandardError.ReadToEndAsync()
        if (!$job.WaitForExit(60000)) { throw 'Inventory check is still running after 60 seconds.' }
        $watch.Stop()
        if ($job.ExitCode -ne 0) { throw "Inventory check failed with code $($job.ExitCode)." }
        $log = $stdout.GetAwaiter().GetResult() + "`n" + $stderr.GetAwaiter().GetResult()
        $fields = @{}
        foreach ($hit in [regex]::Matches($log, '\b([A-Za-z_]+)_us=([0-9]+)\b')) {
            $fields[$hit.Groups[1].Value] = [long]$hit.Groups[2].Value / 1000
        }
        if (!$fields.ContainsKey('Scan')) { throw 'This build does not provide scan timings.' }
        # Native process creation and the stopwatch measure different parts of startup.
        # Do not infer the cause of the delay or record local paths and account data.
        $start = $job.StartTime.ToUniversalTime()
        $end = $job.ExitTime.ToUniversalTime()
        [pscustomobject]@{
            Run = $sample
            TotalMs = [math]::Round($watch.Elapsed.TotalMilliseconds, 2)
            BeforeProcessMs = [math]::Round(($start - $before).TotalMilliseconds, 2)
            ProcessMs = [math]::Round(($end - $start).TotalMilliseconds, 2)
            BeforeMainMs = $fields.Before_main
            MainMs = $fields.Main
            DetectMs = $fields.Detect
            ScanMs = $fields.Scan
            PrepareMs = $fields.Prepare
            SteamMs = $fields.Steam
            EpicMs = $fields.Epic
            AccountsMs = $fields.Accounts
            InstallsAndPrefsMs = $fields.Installs_and_prefs
            DiscoveryMs = $fields.Discovery
            FinalizeMs = $fields.Finalize
        }
    } finally {
        $job.Dispose()
    }
}
