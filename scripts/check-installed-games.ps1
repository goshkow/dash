# Run the opt-in Rust tests against existing files. No login, game launch or update.
# Pass the dash-<hash>.exe unit-test executable built with --features previews.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $TestBinary,
    [string] $SteamPackages,
    [string] $EpicArtifact,
    [string] $EpicManifest,
    [string] $SteamExecutable,
    [string] $SteamConnectionLog
)

$ErrorActionPreference = 'Stop'
$file = Get-Item -LiteralPath $TestBinary
if ($file.PSIsContainer -or $file.Name -notmatch '^dash-[a-f0-9]{16}\.exe$') {
    throw 'Expected a DASH Rust test binary, not a launcher or installer.'
}
if (!$SteamPackages -and !$EpicArtifact -and !$SteamExecutable -and !$SteamConnectionLog) {
    throw 'Specify at least one local installation or fixture.'
}
if ($EpicManifest -and !$EpicArtifact) { throw 'Specify the installed Epic artifact as well.' }

$checks = @()
$vars = @{}
# Each Steam check is opt-in. The log fixture must contain a known rejection,
# so an ordinary successful login never makes the file checks fail.
function Get-LaunchFixtureFile([string] $FilePath, [string] $ExpectedName) {
    if ($FilePath -notmatch '^[a-z]:[\\/]') { throw 'Expected an absolute local path.' }
    $item = Get-Item -LiteralPath $FilePath
    if ($item.PSIsContainer -or $item.Name -ne $ExpectedName -or !$item.Length -or
        ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Expected a local $ExpectedName file."
    }
    for ($parent = $item.Directory; $parent; $parent = $parent.Parent) {
        if ($parent.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Redirected folder.' }
    }
    $item.FullName
}
if ($SteamExecutable) {
    $vars['DASH_RUNTIME_STEAM_EXE'] = Get-LaunchFixtureFile $SteamExecutable 'steam.exe'
    $checks += 'native::steam_client::tests::managed_launch_accepts_signed_runtime_executable'
}
if ($SteamConnectionLog) {
    $vars['DASH_CONNECTION_FIXTURE'] = Get-LaunchFixtureFile $SteamConnectionLog 'connection_log.txt'
    $checks += 'native::steam_client::startup::tests::connection_failure_matches_the_runtime_format'
}
if ($SteamPackages) {
    $package = Get-Item -LiteralPath $SteamPackages
    if (!$package.PSIsContainer -or ($package.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Expected a local Steam package directory.'
    }
    foreach ($name in 'steam_client_win64.manifest','steam_client_win64.installed') {
        if (!(Test-Path -LiteralPath (Join-Path $package.FullName $name) -PathType Leaf)) {
            throw "Missing $name in package directory."
        }
    }
    $vars['DASH_RUNTIME_FIXTURE'] = $package.FullName
    $checks += 'native::steam_runtime::tests::valve_cache_roundtrip_matches_native_files'
    $checks += 'native::steam_runtime::vz::tests::local_valve_vzip_packages_match_manifest'
}
if ($EpicArtifact) {
    $journal = Join-Path $env:LOCALAPPDATA 'com.epicgames.eglv2\installations.jsonl'
    # Filter by identity before checking completion. An incomplete last row
    # invalidates a previously complete installation of the same artifact.
    $row = Get-Content -LiteralPath $journal -Encoding UTF8 |
        Where-Object { $_.Trim() } | ForEach-Object { $_ | ConvertFrom-Json } |
        Where-Object { $_.artifactId -ceq $EpicArtifact -and $_.platform -eq 'Windows' } |
        Select-Object -Last 1
    if ($row.complete -ne $true -or !$row.namespace -or !$row.itemId -or !$row.version -or
        $row.dir -notmatch '^[a-z]:[\\/]') {
        throw 'No complete local EGLv2 Windows installation found.'
    }
    $folder = Get-Item -LiteralPath (Join-Path $row.dir '.egstore')
    if (!$folder.PSIsContainer -or ($folder.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Expected a local .egstore directory.'
    }
    $candidates = @(Get-ChildItem -LiteralPath $folder.FullName -Filter '*.manifest' -File -Force)
    if ($EpicManifest) {
        $path = (Get-Item -LiteralPath $EpicManifest).FullName
        $candidates = @($candidates | Where-Object { $_.FullName -eq $path })
    }
    if ($candidates.Count -ne 1 -or ($candidates[0].Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Select exactly one local .egstore file with -EpicManifest.'
    }
    $vars['DASH_TEST_EPIC_APP'] = $EpicArtifact
    $vars['DASH_EPIC_MANIFEST'] = $candidates[0].FullName
    $vars['DASH_EPIC_DIR'] = $row.dir
    $vars['DASH_EPIC_BUILD_VERSION'] = $row.version
    $vars['DASH_EPIC_APP'] = @($row.namespace,$row.itemId,$row.artifactId) -join ':'
    if ($null -ne $row.tags) { $vars['DASH_EPIC_TAGS'] = ConvertTo-Json -InputObject @($row.tags) -Compress }
    $checks += 'library::epic::installed_epic_metadata'
    $checks += 'library::epic::recovery::tests::local_epic_buildpatch_manifest_recovery'
    $checks += 'install::epic::tests::local_epic_buildpatch_manifest'
    $checks += 'install::epic::launch::descriptor::tests::local_epic_buildpatch_manifest_launch_plan'
    $checks += 'install::epic::delivery::tests::local_epic_manifest_download_budget'
}

$job = [Diagnostics.Process]::new()
try {
    $info = $job.StartInfo
    $info.FileName = $file.FullName
    $info.Arguments = '--ignored --exact --test-threads 1 --nocapture ' + ($checks -join ' ')
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.WindowStyle = 'Hidden'
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.EnvironmentVariables.Remove('DASH_EPIC_TAGS')
    foreach ($key in $vars.Keys) { $info.EnvironmentVariables[$key] = $vars[$key] }
    [void]$job.Start()
    $output = $job.StandardOutput.ReadToEndAsync()
    $errors = $job.StandardError.ReadToEndAsync()
    $job.WaitForExit()
    $output.Result.Trim()
    $errors.Result.Trim()
    $expected = "test result: ok. $($checks.Count) passed; 0 failed;"
    if ($job.ExitCode -or !$output.Result.Contains($expected)) {
        throw "Expected $($checks.Count) successful fixture checks."
    }
} finally {
    $job.Dispose()
}
