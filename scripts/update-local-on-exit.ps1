# One-shot local developer install. No termination, elevation, startup task or relaunch.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [ValidatePattern('^[0-9a-fA-F]{64}$')] [string] $CurrentHash,
    [Parameter(Mandatory)] [ValidatePattern('^[0-9a-fA-F]{64}$')] [string] $BuildHash,
    [Parameter(Mandatory)] [ValidateRange(1,999999)] [int] $BuildNumber,
    [int] $WaitForPid = 0,
    [long] $StartedUtcTicks = 0,
    [switch] $Check,
    [string] $Binary = (Join-Path $PSScriptRoot '..\dist\DASH.exe')
)

$ErrorActionPreference = 'Stop'
$directory = Join-Path $env:LOCALAPPDATA 'Programs\DashLauncher'
$installed = Join-Path $directory 'DASH.exe'
# A test build can live outside the directory containing the published release.
$build = (Get-Item -LiteralPath $Binary -Force).FullName

function Get-DashBinaryVersion([string] $Path, [string] $Expected) {
    $item = Get-Item -LiteralPath $Path -Force
    if ($item.FullName -ne $Path -or $item.PSIsContainer -or
        ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $item.VersionInfo.ProductName -cne 'DASH' -or
        $item.VersionInfo.OriginalFilename -cne 'DASH.exe' -or
        $item.VersionInfo.ProductVersion -notmatch '^[0-9]+\.[0-9]+\.[0-9]+$' -or
        $item.VersionInfo.FileVersion -cne $item.VersionInfo.ProductVersion -or
        $item.VersionInfo.IsDebug -or $item.VersionInfo.IsPreRelease -or
        (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -ne $Expected) {
        throw "Unexpected binary at $Path"
    }
    [version]$item.VersionInfo.ProductVersion
}

function Assert-DashInputs {
    foreach ($path in @((Split-Path -Parent $directory), $directory, (Split-Path -Parent $build))) {
        $folder = Get-Item -LiteralPath $path -Force
        if (!$folder.PSIsContainer -or $folder.FullName -ne $path -or
            ($folder.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Unexpected directory at $path"
        }
    }
    if ($CurrentHash -eq $BuildHash) { throw 'Same build' }
    $current = Get-DashBinaryVersion $installed $CurrentHash
    $next = Get-DashBinaryVersion $build $BuildHash
    # A local rebuild of the same version is valid if both hashes were supplied.
    if ($next -lt $current) { throw 'Refusing a downgrade' }
    $destination = Join-Path $directory "DASH-$current-pre-launch$BuildNumber.exe.bak"
    if (Test-Path -LiteralPath $destination) { throw 'Backup already exists' }
    $destination
}

function Assert-DashStopped {
    foreach ($app in @(Get-Process -Name DASH -ErrorAction SilentlyContinue)) {
        if (!$app.Path -or $app.Path -eq $installed) { throw 'DASH is still running' }
    }
    $handle = [IO.File]::Open($installed, 'Open', 'Read', 'None')
    $handle.Dispose()
}

$backup = Assert-DashInputs
if ($WaitForPid) {
    $owner = Get-Process -Id $WaitForPid
    # Pin the handle before inspecting identity. Get-Process can otherwise
    # lose ExitCode after the Windows process object has been released.
    [void]$owner.Handle
    if ($owner.Path -ne $installed -or $owner.StartTime.ToUniversalTime().Ticks -ne $StartedUtcTicks) {
        throw 'Original DASH process changed'
    }
    if ($Check) { return }
    # One wait on this specific process handle. Never follow a restarted app.
    if (!$owner.WaitForExit(7200000) -or $owner.ExitCode -ne 0) { return }
    $backup = Assert-DashInputs
}
Assert-DashStopped
if ($Check) { return }
$staged = Join-Path $directory ("DASH-" + [guid]::NewGuid().ToString('N') + '.tmp')
[IO.File]::Copy($build, $staged, $false)
try {
    [void](Get-DashBinaryVersion $staged $BuildHash)
    $backup = Assert-DashInputs
    Assert-DashStopped
    [IO.File]::Replace($staged, $installed, $backup)
    [void](Get-DashBinaryVersion $installed $BuildHash)
    [void](Get-DashBinaryVersion $backup $CurrentHash)
} finally {
    if (Test-Path -LiteralPath $staged) {
        [void](Get-DashBinaryVersion $staged $BuildHash)
        if (Test-Path -LiteralPath $installed) {
            Remove-Item -LiteralPath $staged
        }
    }
}
