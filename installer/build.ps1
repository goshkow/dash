param([string]$Binary = "target\release\dash.exe", [string]$Out = "dist")
$ErrorActionPreference = 'Stop'
$csc = "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$common = @('/nologo','/target:winexe','/optimize+','/codepage:65001','/win32icon:DASH.ico','/r:Microsoft.CSharp.dll','/r:System.Windows.Forms.dll','/r:System.Drawing.dll')
& $csc @common "/out:$Out\Remove.exe" installer\Setup.cs
if ($LASTEXITCODE) {throw 'Uninstaller build failed'}
& $csc @common "/out:$Out\DASH-Setup.exe" "/resource:$Binary,DASH.exe" "/resource:$Out\Remove.exe,Remove.exe" installer\Setup.cs
if ($LASTEXITCODE) {throw 'Setup build failed'}
