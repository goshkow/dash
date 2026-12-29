param([string]$Binary = "target\release\dash.exe", [string]$Out = "dist")
$ErrorActionPreference = 'Stop'
$Binary = (Resolve-Path -LiteralPath $Binary).Path
$app = [Diagnostics.FileVersionInfo]::GetVersionInfo($Binary)
if ($app.ProductName -ne 'DASH' -or $app.FileVersion -notmatch '^\d+\.\d+\.\d+$') {
    throw 'Expected a DASH executable with Windows version resources'
}
# The binary carries the package version from Cargo. Do not version the installer separately.
$version = "$($app.FileVersion).0"
$csc = "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$common = @('/nologo','/target:winexe','/optimize+','/codepage:65001','/win32icon:DASH.ico','/r:Microsoft.CSharp.dll','/platform:x64','/win32manifest:installer\Setup.manifest','/resource:installer\Setup.xaml,Setup.xaml',"/lib:$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\WPF",'/r:WindowsBase.dll','/r:PresentationCore.dll','/r:PresentationFramework.dll','/r:System.Xaml.dll')
$versionFile = Join-Path $Out ("AssemblyVersion-{0}.cs" -f [guid]::NewGuid())
try {
    ('[assembly:System.Reflection.AssemblyVersion("{0}")]' -f $version) | Set-Content -LiteralPath $versionFile -Encoding ascii
    & $csc @common "/out:$Out\Remove.exe" installer\Setup.cs $versionFile
    if ($LASTEXITCODE) {throw 'Uninstaller build failed'}
    & $csc @common "/out:$Out\DASH-Setup-x64.exe" "/resource:$Binary,DASH.exe" "/resource:$Out\Remove.exe,Remove.exe" installer\Setup.cs $versionFile
    if ($LASTEXITCODE) {throw 'Setup build failed'}
} finally {
    Remove-Item -LiteralPath $versionFile -ErrorAction SilentlyContinue
}
