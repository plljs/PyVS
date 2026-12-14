<#
  Builds SideX and packages it as a Poem plugin:  poem plugin install vscode-sidex-<version>.pvix

      plugin.json
      bin\SideX.exe          (+ extension-host\, shell-integration\ next to it)

  Usage:  .\build-pvix.ps1 -PoemRepo D:\poem\poemcomputer
#>
param(
    [Parameter(Mandatory = $true)][string]$PoemRepo,
    [string]$HostVersion = '1.1.0',
    [string]$Out = ''
)
$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $MyInvocation.MyCommand.Path
if (-not $Out) { $Out = Join-Path (Split-Path -Parent $Root) 'dist' }

Push-Location $Root
try {
    npm install --no-audit --no-fund;            if ($LASTEXITCODE -ne 0) { throw 'npm install failed' }
    npm run build;                                if ($LASTEXITCODE -ne 0) { throw 'frontend build failed' }
    Push-Location (Join-Path $Root 'src-tauri')
    try { cargo build --release --features custom-protocol; if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' } } finally { Pop-Location }
} finally { Pop-Location }

$Manifest = Get-Content -Raw -Encoding UTF8 (Join-Path $Root 'plugin.json') | ConvertFrom-Json
$Version = $Manifest.version
$Stage = Join-Path ([IO.Path]::GetTempPath()) ("vscode-sidex-stage-" + [guid]::NewGuid().ToString('N'))
$StageBin = Join-Path $Stage 'bin'
New-Item -ItemType Directory -Path $StageBin -Force | Out-Null
try {
    Copy-Item (Join-Path $Root 'plugin.json') $Stage
    $Target = Join-Path $Root 'src-tauri\target\release'
    Copy-Item (Join-Path $Target 'SideX.exe') $StageBin
    foreach ($Dir in 'extension-host', 'shell-integration') {
        Copy-Item (Join-Path $Root "src-tauri\$Dir") (Join-Path $StageBin $Dir) -Recurse
    }
    Copy-Item (Join-Path $Root 'LICENSE') $Stage
    Copy-Item (Join-Path $Root 'icon.png') $Stage
    New-Item -ItemType Directory -Path $Out -Force | Out-Null
    $Pvix = Join-Path $Out "vscode-sidex-$Version.pvix"
    if (Test-Path -LiteralPath $Pvix) { throw "Package already exists: $Pvix" }
    Push-Location $PoemRepo
    try { cargo run -q -p poem-plugins --example package_pvix -- $Stage $Pvix $HostVersion; if ($LASTEXITCODE -ne 0) { throw 'package_pvix failed' } } finally { Pop-Location }
    Write-Host "[vscode-sidex] wrote $Pvix"
} finally { Remove-Item -LiteralPath $Stage -Recurse -Force -ErrorAction SilentlyContinue }
