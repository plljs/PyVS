<#
  Builds the plugin and packages it as a .pvix:   poem plugin install test-<version>.pvix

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
try { cargo build --release; if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' } } finally { Pop-Location }

$Manifest = Get-Content -Raw -Encoding UTF8 (Join-Path $Root 'plugin.json') | ConvertFrom-Json
$Version = $Manifest.version
$Stage = Join-Path ([IO.Path]::GetTempPath()) ("test-stage-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path (Join-Path $Stage 'bin') -Force | Out-Null
try {
    Copy-Item (Join-Path $Root 'plugin.json') $Stage
    Copy-Item (Join-Path $Root 'web') (Join-Path $Stage 'web') -Recurse
    Copy-Item (Join-Path $Root 'target\release\poem-test.exe') (Join-Path $Stage 'bin')
    New-Item -ItemType Directory -Path $Out -Force | Out-Null
    $Pvix = Join-Path $Out "test-$Version.pvix"
    if (Test-Path -LiteralPath $Pvix) { throw "Package already exists; choose another output path: $Pvix" }
    Push-Location $PoemRepo
    try {
        cargo run -q -p poem-plugins --example package_pvix -- $Stage $Pvix $HostVersion
        if ($LASTEXITCODE -ne 0) { throw 'package_pvix failed' }
    } finally { Pop-Location }
    Write-Host "[test] wrote $Pvix"
} finally {
    Remove-Item -LiteralPath $Stage -Recurse -Force -ErrorAction SilentlyContinue
}
