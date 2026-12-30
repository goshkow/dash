# One-shot local developer install. No termination, elevation, startup task or relaunch.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [ValidatePattern('^[0-9a-fA-F]{64}$')] [string] $CurrentHash,
    [Parameter(Mandatory)] [ValidatePattern('^[0-9a-fA-F]{64}$')] [string] $BuildHash,
    [Parameter(Mandatory)] [ValidateRange(1,999999)] [int] $BuildNumber,
    [int] $WaitForPid = 0,
    [long] $StartedUtcTicks = 0,
    [switch] $Check
)

$ErrorActionPreference = 'Stop'
$directory = Join-Path $env:LOCALAPPDATA 'Programs\DashLauncher'
$installed = Join-Path $directory 'DASH.exe'
$build = Join-Path (Split-Path -Parent $PSScriptRoot) 'dist\DASH.exe'
$backup = Join-Path $directory "DASH-2.0.0-pre-launch$BuildNumber.exe.bak"

function Assert-DashBinary([string] $Path, [string] $Expected) {
    $version = if ($Expected -eq $CurrentHash) { '2.0.0' } else { '2.0.1' }
    $item = Get-Item -LiteralPath $Path -Force
    if ($item.FullName -ne $Path -or $item.PSIsContainer -or
        ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $item.VersionInfo.ProductName -ne 'DASH' -or
        $item.VersionInfo.ProductVersion -ne $version -or
        (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -ne $Expected) {
        throw "Unexpected binary at $Path"
    }
}

function Assert-DashInputs {
    foreach ($path in @((Split-Path -Parent $directory), $directory, (Split-Path -Parent $build))) {
        $folder = Get-Item -LiteralPath $path -Force
        if (!$folder.PSIsContainer -or $folder.FullName -ne $path -or
            ($folder.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Unexpected directory at $path"
        }
    }
    if ($CurrentHash -eq $BuildHash -or (Test-Path -LiteralPath $backup)) {
        throw 'Same build or backup already exists'
    }
    Assert-DashBinary $installed $CurrentHash
    Assert-DashBinary $build $BuildHash
}

function Assert-DashStopped {
    foreach ($app in @(Get-Process -Name DASH -ErrorAction SilentlyContinue)) {
        if (!$app.Path -or $app.Path -eq $installed) { throw 'DASH is still running' }
    }
    $handle = [IO.File]::Open($installed, 'Open', 'Read', 'None')
    $handle.Dispose()
}

Assert-DashInputs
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
    Assert-DashInputs
}
Assert-DashStopped
if ($Check) { return }
$staged = Join-Path $directory ("DASH-" + [guid]::NewGuid().ToString('N') + '.tmp')
[IO.File]::Copy($build, $staged, $false)
try {
    Assert-DashBinary $staged $BuildHash
    Assert-DashInputs
    Assert-DashStopped
    [IO.File]::Replace($staged, $installed, $backup)
    Assert-DashBinary $installed $BuildHash
    Assert-DashBinary $backup $CurrentHash
} finally {
    if (Test-Path -LiteralPath $staged) {
        Assert-DashBinary $staged $BuildHash
        if (Test-Path -LiteralPath $installed) {
            Remove-Item -LiteralPath $staged
        }
    }
}
