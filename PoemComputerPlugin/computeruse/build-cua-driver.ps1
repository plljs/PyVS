# Builds the cua-driver release executable from a cua-driver Rust workspace.
#
# The driver source is bundled in cua\libs\cua-driver\rust. An alternate workspace can
# still be selected with -CuaRustDir.
#
# Requirements:
#   - Rust toolchain (cargo) on PATH.
#   - MSVC Spectre-mitigated libraries (Visual Studio component
#     Microsoft.VisualStudio.Component.VC.Runtimes.x86.x64.Spectre); the build fails without them.
#
# Compatible with Windows PowerShell 5.1.
#
# Usage:
#   .\build-cua-driver.ps1
#   .\build-cua-driver.ps1 -CuaRustDir <dir> -TargetDir D:\cargo-out\cua -OutDir D:\out

[CmdletBinding()]
param(
    [string]$CuaRustDir,
    [string]$TargetDir,
    [string]$OutDir,
    [switch]$Offline
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$Root = Split-Path -Parent $MyInvocation.MyCommand.Path
if (-not $CuaRustDir) { $CuaRustDir = Join-Path $Root 'cua\libs\cua-driver\rust' }
if (-not $TargetDir) { $TargetDir = Join-Path $Root 'target\cua-driver' }
if (-not $OutDir) { $OutDir = Join-Path $Root 'artifacts\cua-driver' }

if (-not (Test-Path -LiteralPath $CuaRustDir -PathType Container)) {
    throw "cua-driver Rust workspace not found: $CuaRustDir"
}
if (-not (Test-Path -LiteralPath (Join-Path $CuaRustDir 'Cargo.toml') -PathType Leaf)) {
    throw "no Cargo.toml in $CuaRustDir"
}

$ExeName = 'cua-driver.exe'
$BuiltExe = Join-Path $TargetDir (Join-Path 'release' $ExeName)

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw 'cargo was not found on PATH. Install the Rust toolchain first.'
}

Write-Host "Building cua-driver (release) in $CuaRustDir"
Write-Host "CARGO_TARGET_DIR=$TargetDir"

$previousTargetDir = $env:CARGO_TARGET_DIR
$env:CARGO_TARGET_DIR = $TargetDir
Push-Location -LiteralPath $CuaRustDir
try {
    if ($Offline) { & cargo build --release -p cua-driver --offline }
    else { & cargo build --release -p cua-driver }
    $cargoExit = $LASTEXITCODE
} finally {
    Pop-Location
    $env:CARGO_TARGET_DIR = $previousTargetDir
}

if ($cargoExit -ne 0) {
    throw "cargo build --release -p cua-driver failed with exit code $cargoExit. If the failure is a link error about Spectre-mitigated libraries, install the VS component Microsoft.VisualStudio.Component.VC.Runtimes.x86.x64.Spectre."
}

# Do not trust the exit code alone: verify the artifact exists.
if (-not (Test-Path -LiteralPath $BuiltExe -PathType Leaf)) {
    throw "cargo reported success but the executable is missing: $BuiltExe"
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$Dest = Join-Path $OutDir $ExeName
Copy-Item -LiteralPath $BuiltExe -Destination $Dest -Force
if (-not (Test-Path -LiteralPath $Dest -PathType Leaf)) {
    throw "copy failed; output missing: $Dest"
}

# Keep optional helper artifacts that the driver build emits next to the executable.
foreach ($Extra in @(Get-ChildItem -LiteralPath (Split-Path -Parent $BuiltExe) -File -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -eq 'cua-driver-uia.exe' -or $_.Extension -eq '.dll' })) {
    Copy-Item -LiteralPath $Extra.FullName -Destination (Join-Path $OutDir $Extra.Name) -Force
}

Write-Host "cua-driver built and copied to $Dest"
