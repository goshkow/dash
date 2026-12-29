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
