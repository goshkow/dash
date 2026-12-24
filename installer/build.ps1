param([string]$Binary = "target\release\dash.exe", [string]$Out = "dist")
$ErrorActionPreference = 'Stop'
$csc = "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$common = @('/nologo','/target:winexe','/optimize+','/codepage:65001','/win32icon:DASH.ico','/r:Microsoft.CSharp.dll','/platform:x64','/win32manifest:installer\Setup.manifest','/resource:installer\Setup.xaml,Setup.xaml',"/lib:$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\WPF",'/r:WindowsBase.dll','/r:PresentationCore.dll','/r:PresentationFramework.dll','/r:System.Xaml.dll')
& $csc @common "/out:$Out\Remove.exe" installer\Setup.cs
if ($LASTEXITCODE) {throw 'Uninstaller build failed'}
& $csc @common "/out:$Out\DASH-Setup-x64.exe" "/resource:$Binary,DASH.exe" "/resource:$Out\Remove.exe,Remove.exe" installer\Setup.cs
if ($LASTEXITCODE) {throw 'Setup build failed'}
