<#
  Builds the plugin and packages it as a .pvix that Poem can install:

      poem plugin install computer-use-<version>.pvix

  Package layout (the server looks for its helpers next to its own executable):

      plugin.json
      bin\poem-computer-use.exe
      bin\computer-use-permission.ps1
      bin\cua-driver\cua-driver.exe        (+ cua-driver-uia.exe / *.dll when the build emits them)
      web\index.html

  The cua-driver comes from -CuaDriverExe (an already built executable) or is built from
  -CuaRustDir with build-cua-driver.ps1. Use -SkipDriver to package without a driver; the server
  then needs POEMAI_COMPUTER_USE_CUA_DRIVER or the Python bridge to be configured by the user.

  Usage:
    .\build-pvix.ps1 -PoemRepo D:\poem\poemcomputer
    .\build-pvix.ps1 -PoemRepo D:\poem\poemcomputer -CuaDriverExe D:\drivers\cua-driver.exe
    .\build-pvix.ps1 -PoemRepo D:\poem\poemcomputer -SkipDriver
#>
param(
    [Parameter(Mandatory = $true)][string]$PoemRepo,
    [string]$HostVersion = '1.1.0',
    [string]$Out = '',
    [string]$CuaRustDir = '',
    [string]$CuaDriverExe = '',
    [switch]$SkipDriver,
    [switch]$Offline
)
$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $MyInvocation.MyCommand.Path
if (-not $CuaRustDir) { $CuaRustDir = Join-Path $Root 'cua\libs\cua-driver\rust' }
if (-not $Out) { $Out = Join-Path (Split-Path -Parent $Root) 'computer-use-dist' }

Write-Host '[computer-use] cargo build --release'
Push-Location $Root
try {
    if ($Offline) { cargo build --release --offline }
    else { cargo build --release }
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
} finally { Pop-Location }

# --- driver -------------------------------------------------------------------------------------
$DriverDir = $null
if (-not $SkipDriver) {
    if ($CuaDriverExe) {
        if (-not (Test-Path -LiteralPath $CuaDriverExe -PathType Leaf)) { throw "cua-driver not found: $CuaDriverExe" }
        $DriverDir = Split-Path -Parent (Resolve-Path -LiteralPath $CuaDriverExe).Path
    } elseif ($CuaRustDir) {
        $DriverOut = Join-Path $Root 'artifacts\cua-driver'
        $driverArgs = @('-NoProfile', '-File', (Join-Path $Root 'build-cua-driver.ps1'), '-CuaRustDir', $CuaRustDir, '-OutDir', $DriverOut)
        if ($Offline) { $driverArgs += '-Offline' }
        & powershell.exe @driverArgs
        if ($LASTEXITCODE -ne 0) { throw 'cua-driver build failed' }
        $DriverDir = $DriverOut
    } else {
        throw 'Provide -CuaRustDir or -CuaDriverExe, or pass -SkipDriver to package without a driver.'
    }
    if (-not (Test-Path -LiteralPath (Join-Path $DriverDir 'cua-driver.exe') -PathType Leaf)) {
        throw "cua-driver.exe is missing from $DriverDir"
    }
}

$Manifest = Get-Content -Raw -Encoding UTF8 (Join-Path $Root 'plugin.json') | ConvertFrom-Json
$Version = $Manifest.version
$Stage = Join-Path ([IO.Path]::GetTempPath()) ("computer-use-stage-" + [guid]::NewGuid().ToString('N'))
$StageBin = Join-Path $Stage 'bin'
New-Item -ItemType Directory -Path $StageBin, (Join-Path $Stage 'web') -Force | Out-Null
try {
    Copy-Item (Join-Path $Root 'plugin.json') $Stage
    Copy-Item (Join-Path $Root 'target\release\poem-computer-use.exe') $StageBin
    Copy-Item (Join-Path $Root 'computer-use-permission.ps1') $StageBin
    Copy-Item (Join-Path $Root 'web\*') (Join-Path $Stage 'web') -Recurse
    foreach ($Doc in 'README.md', 'LICENSE') {
        $Path = Join-Path $Root $Doc
        if (Test-Path -LiteralPath $Path) { Copy-Item $Path $Stage }
    }
    $CuaLicense = Join-Path $Root 'cua\LICENSE.md'
    if (Test-Path -LiteralPath $CuaLicense -PathType Leaf) {
        Copy-Item -LiteralPath $CuaLicense -Destination (Join-Path $Stage 'LICENSE-cua.md')
    }
    if ($DriverDir) {
        $StageDriver = Join-Path $StageBin 'cua-driver'
        New-Item -ItemType Directory -Path $StageDriver -Force | Out-Null
        Copy-Item (Join-Path $DriverDir 'cua-driver.exe') $StageDriver
        foreach ($Extra in @(Get-ChildItem -LiteralPath $DriverDir -File |
                Where-Object { $_.Name -eq 'cua-driver-uia.exe' -or $_.Extension -eq '.dll' })) {
            Copy-Item $Extra.FullName $StageDriver
        }
    } else {
        Write-Warning '[computer-use] -SkipDriver: the package has no cua-driver.'
    }

    New-Item -ItemType Directory -Path $Out -Force | Out-Null
    $Pvix = Join-Path $Out "computer-use-$Version.pvix"
    if (Test-Path -LiteralPath $Pvix) { throw "Package already exists; choose another output path: $Pvix" }
    Push-Location $PoemRepo
    try {
        cargo run -q -p poem-plugins --example package_pvix -- $Stage $Pvix $HostVersion
        if ($LASTEXITCODE -ne 0) { throw 'package_pvix failed' }
    } finally { Pop-Location }
    Write-Host "[computer-use] wrote $Pvix ($([math]::Round((Get-Item $Pvix).Length / 1MB, 1)) MB)"
} finally {
    Remove-Item -LiteralPath $Stage -Recurse -Force -ErrorAction SilentlyContinue
}
