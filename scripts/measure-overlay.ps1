# Use the fixture binary built with --features previews. No account or game
# required. The samples measure scene construction, not game or display FPS.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $PreviewBinary,
    [ValidateSet('overlay','overlay-chat','overlay-awards')]
    [string[]] $Scenes = @('overlay', 'overlay-chat', 'overlay-awards'),
    [ValidateRange(1,10)] [int] $Runs = 1,
    [ValidateSet('mixed', 'drag', 'drag-uncached')] [string] $Mode = 'mixed'
)

$ErrorActionPreference = 'Stop'
$file = Get-Item -LiteralPath $PreviewBinary
if ($file.PSIsContainer -or $file.Extension -ne '.exe') { throw 'Expected a DASH preview executable.' }
$root = Join-Path ([IO.Path]::GetTempPath()) ('dash-overlay-' + [guid]::NewGuid().ToString('N'))
for ($n = 1; $n -le $Runs; $n++) {
    foreach ($scene in $Scenes) {
        $out = [IO.Directory]::CreateDirectory((Join-Path $root "$n-$scene")).FullName
        $process = [Diagnostics.Process]::new()
        try {
            $info = $process.StartInfo
            $info.FileName = $file.FullName
            $info.WorkingDirectory = $out
            $info.Arguments = $scene
            $info.UseShellExecute = $false
            $info.WindowStyle = 'Hidden'
            $info.CreateNoWindow = $true
            $info.RedirectStandardError = $true
            foreach ($key in @($info.EnvironmentVariables.Keys)) {
                if ($key -like 'DASH_PREVIEW_*') { $info.EnvironmentVariables.Remove($key) }
            }
            $info.EnvironmentVariables['APPDATA'] = $out
            $info.EnvironmentVariables['LOCALAPPDATA'] = $out
            $info.EnvironmentVariables['DASH_SCAN_ISOLATED'] = '1'
            $info.EnvironmentVariables['DASH_PREVIEW_OVERLAY_REPLAY'] = $Mode
            [void]$process.Start()
            $log = $process.StandardError.ReadToEndAsync()
            if (!$process.WaitForExit(60000)) { throw "Preview timeout in $scene (PID $($process.Id))" }
            $image = Join-Path $out "$scene.png"
            $pattern = "(?m)^$scene draw us: n=320 p50=(\d+) p95=(\d+) p99=(\d+) max=(\d+)"
            if ($process.ExitCode -or !(Test-Path -LiteralPath $image) -or $log.Result -notmatch $pattern) {
                throw "No valid $scene replay. Use the fixture build with --features previews."
            }
            [pscustomobject]@{
                Scene = $scene
                Mode = $Mode
                Run = $n
                P50ms = [int]$Matches[1] / 1000
                P95ms = [int]$Matches[2] / 1000
                P99ms = [int]$Matches[3] / 1000
                MaxMs = [int]$Matches[4] / 1000
                Screenshot = $image
            }
        } finally {
            $process.Dispose()
        }
    }
}
