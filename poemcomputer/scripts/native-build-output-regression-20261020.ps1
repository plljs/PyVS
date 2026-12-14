param([switch]$RealTauri)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Source = Get-Content -LiteralPath (Join-Path $Root 'scripts\package-gui.ps1') -Raw
$Start = $Source.IndexOf('                $TauriCli =')
$Last = $Source.IndexOf('$BuildOutput | Tee-Object -FilePath $BuildLog', $Start)
if ($Start -lt 0 -or $Last -lt 0) { throw 'Native build block not found' }
$Block = [scriptblock]::Create($Source.Substring($Start, $Last - $Start + '$BuildOutput | Tee-Object -FilePath $BuildLog'.Length))
$FixtureRoot = Join-Path ([IO.Path]::GetTempPath()) ('poem-native-output-' + [Guid]::NewGuid().ToString('N'))
foreach ($Expected in @(0, 7)) {
    $GuiDir = Join-Path $FixtureRoot ('case-' + $Expected)
    $UiDir = Join-Path $GuiDir 'ui'
    $Bin = Join-Path $UiDir 'node_modules\.bin'
    New-Item -ItemType Directory -Force -Path $Bin | Out-Null
    @('@echo off', 'echo fixture stdout', 'echo fixture diagnostic 1>&2', ('exit /b ' + $Expected)) | Set-Content -LiteralPath (Join-Path $Bin 'tauri.cmd') -Encoding ASCII
    $BuildStdout = Join-Path $GuiDir 'stdout.log'
    $BuildStderr = Join-Path $GuiDir 'stderr.log'
    $BuildLog = Join-Path $GuiDir 'build.log'
    . $Block | Out-Null
    if ($BuildExitCode -ne $Expected) { throw "Wrong native exit: $BuildExitCode, expected $Expected" }
    if ((Get-Content -LiteralPath $BuildLog -Raw) -notmatch 'fixture diagnostic') { throw 'stderr was lost' }
}
Write-Host 'PASS Windows native stderr and nonzero exit regression'
if ($RealTauri) {
    $GuiDir = Join-Path $Root 'crates\poem-gui'
    $UiDir = Join-Path $GuiDir 'ui'
    $BuildStdout = Join-Path $Root ('artifacts\build-tauri-stdout-20261020-' + $PID + '.log')
    $BuildStderr = Join-Path $Root ('artifacts\build-tauri-stderr-20261020-' + $PID + '.log')
    $BuildLog = Join-Path $Root ('artifacts\build-tauri-after-20261020-' + $PID + '.log')
    . $Block
    if ($BuildExitCode -ne 0) { throw "Real Tauri build failed: $BuildExitCode" }
    if (-not (Test-Path -LiteralPath (Join-Path $Root 'target\release\poem-gui-app.exe'))) { throw 'New GUI binary missing' }
}
