# Run against the local installer from installer/build.ps1. Do not start setup.
param([string]$Installer = (Join-Path $PSScriptRoot '..\dist\DASH-Setup-x64.exe'))
$ErrorActionPreference = 'Stop'
$file = Get-Item -LiteralPath $Installer
$type = [Reflection.Assembly]::Load([IO.File]::ReadAllBytes($file.FullName)).GetType('Setup', $true)
$flags = [Reflection.BindingFlags]'NonPublic,Static'
$parse = $type.GetMethod('SteamProgress', $flags)
$valid = @(
    'packages 0 0', 'packages 3 18', 'packages 18 18',
    'bytes 0 5000000000', 'bytes 4294967296 5000000000', 'bytes 5000000000 5000000000',
    'unpack 0 18', 'unpack 17 18', 'applying 0 0'
)
$invalid = @(
    '', 'bytes', 'packages 1', 'packages 2 1', 'bytes 0 0', 'unpack 0 0',
    'bytes -1 2048', 'bytes +1 2048', 'bytes 2 3 extra', "bytes 2 3`0",
    'bytes 0 18446744073709551616', 'unpack 2 2147483648', 'packages 2 2147483648',
    'applying 1 1', 'unknown 0 1'
)
foreach ($line in $valid + $invalid) {
    $values = [object[]]@($line, $null, [uint64]0, [uint64]0)
    $accepted = $parse.Invoke($null, $values)
    if ($accepted -ne ($line -in $valid)) { throw "Unexpected parser result for '$line'" }
    if ($accepted -and ($values[1..3] -join ' ') -cne $line) { throw "Changed values for '$line'" }
}
$percent = $type.GetMethod('Percent', $flags)
foreach ($case in @(@(0, '0,0%'), @(0.00001, '<0,1%'), @(0.25, '25,0%'), @(0.99999, '>99,9%'), @(1, '100,0%'))) {
    $value = $percent.Invoke($null, [object[]]@([decimal]$case[0]))
    if ($value -ne $case[1]) { throw "Unexpected percentage $value" }
}
"Installer progress verified for $($valid.Count) valid messages, $($invalid.Count) invalid messages and 5 percentages."

# Inspect the recovery process definition without starting any process.
$marker = 'DASH_ROLLED_BACK_VERSION'
$original = [Environment]::GetEnvironmentVariable($marker)
$exe = 'C:\DASH fixture\DASH.exe'
$recovery = $type.GetMethod('RecoveryStart', $flags).Invoke($null, [object[]]@($exe))
$blocked = $type.GetMethod('RetryBlocked', $flags)
$version = $type.Assembly.GetName().Version.ToString(3)
if ($recovery.UseShellExecute -or $recovery.FileName -cne $exe -or $recovery.Arguments -or
    $recovery.EnvironmentVariables[$marker] -cne $version -or
    [Environment]::GetEnvironmentVariable($marker) -cne $original) {
    throw 'Recovery must mark only the relaunched DASH process'
}
if (!$blocked.Invoke($null, [object[]]@($recovery.EnvironmentVariables[$marker])) -or
    $blocked.Invoke($null, [object[]]@('')) -or
    $blocked.Invoke($null, [object[]]@("$version.1"))) {
    throw 'Only the failed installer version should be blocked after rollback'
}
$upgrade = $type.GetMethod('Upgrade', $flags)
if ($upgrade.Invoke($null, [object[]]@(-1, $version)) -ne 7) {
    throw 'A repeat after rollback must signal failure before opening the parent process'
}
"Rollback retry guard verified for DASH $version"

# Exercise the same replacement and rollback operations with disposable data.
# Neither the installed launcher nor a running process is touched.
$folder = Join-Path ([IO.Path]::GetTempPath()) ("DASH-rollback-" + [guid]::NewGuid().ToString('N'))
# Reflection on Windows PowerShell 5.1 needs unwrapped System.String values.
$target = [IO.Path]::Combine($folder, 'installed.txt')
$backup = [IO.Path]::Combine($folder, 'backup.txt')
$staged = [IO.Path]::Combine($folder, 'new.txt')
$remover = [IO.Path]::Combine($folder, 'Remove.exe')
$replace = $type.GetMethod('ReplaceWithRetry', $flags)
$restore = $type.GetMethod('RestoreBackup', $flags)
[void][IO.Directory]::CreateDirectory($folder)
try {
    [IO.File]::WriteAllText($target, 'old')
    [IO.File]::WriteAllText($staged, 'new')
    $replace.Invoke($null, [object[]]@($staged, $target, $backup))
    if ([IO.File]::ReadAllText($target) -cne 'new' -or [IO.File]::ReadAllText($backup) -cne 'old') {
        throw 'Installer did not preserve the old file'
    }
    $restore.Invoke($null, [object[]]@($target, $backup))
    if ([IO.File]::ReadAllText($target) -cne 'old' -or [IO.File]::Exists($backup)) {
        throw 'Failed startup did not restore the old file'
    }
    # File.Replace can also fail after moving the original to the backup.
    [IO.File]::Move($target, $backup)
    $restore.Invoke($null, [object[]]@($target, $backup))
    if ([IO.File]::ReadAllText($target) -cne 'old' -or [IO.File]::Exists($backup)) {
        throw 'Failed replacement left the old file stranded in the backup'
    }
    # Both new installations and in-place updates must receive this version's remover.
    $writeRemover = $type.GetMethod('InstallRemover', $flags)
    foreach ($existing in $false, $true) {
        if ($existing) { [IO.File]::WriteAllText($remover, 'old') }
        $writeRemover.Invoke($null, [object[]]@([string]$folder))
        if ([Reflection.AssemblyName]::GetAssemblyName($remover).Version -ne $type.Assembly.GetName().Version) {
            throw 'Mismatched uninstaller version'
        }
    }
} finally {
    foreach ($path in $target, $backup, $staged, $remover) { [IO.File]::Delete($path) }
    [IO.Directory]::Delete($folder)
}
"Uninstaller version, installer replacement and both rollback paths verified."

# Query the same close policy as the WPF window without running installation.
$canClose = $type.GetMethod('CanClose', $flags)
$phaseType = $canClose.GetParameters()[0].ParameterType
foreach ($phase in 'Choices', 'Installing', 'Removing', 'PreparingSteam', 'Finished') {
    $value = [Enum]::Parse($phaseType, $phase)
    $allowed = $phase -in 'Choices', 'PreparingSteam', 'Finished'
    if ($canClose.Invoke($null, [object[]]@($value)) -ne $allowed) {
        throw "Unexpected installer close policy during $phase"
    }
}
"Installer close policy verified for all five phases."
