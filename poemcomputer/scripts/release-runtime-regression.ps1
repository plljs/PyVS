param([string]$CompatibleRuntime, [string]$IncompatibleRuntime)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$Builder = Join-Path $PSScriptRoot 'build-release-runtime.ps1'
foreach ($Sdk in @($false, $true)) {
    $Plan = & $Builder -PlanOnly -IncludeSdk:$Sdk
    foreach ($Required in @('-p poem-cli', '-p poem-gui', '--lib --bins', 'poem-gui/custom-protocol', '--locked')) {
        if (-not $Plan.Contains($Required)) { throw "Unified build plan is missing $Required" }
    }
    if ($Sdk -and -not $Plan.Contains('poem-agent-bridge/standalone-services')) { throw 'SDK services escaped the unified build graph.' }
}
foreach ($Script in @('package-all.ps1', 'package-gui.ps1')) {
    $Source = Get-Content -LiteralPath (Join-Path $PSScriptRoot $Script) -Raw
    if ($Source -match 'cargo build --release -p poem-(agent|cli|gui)' -or $Source -match 'tauri.cmd') {
        throw "$Script contains a separate Rust runtime build"
    }
    if (-not $Source.Contains('verify-release-runtime.ps1')) { throw "$Script does not verify staged runtime DLLs" }
}
$Verifier = Join-Path $PSScriptRoot 'verify-release-runtime.ps1'
foreach ($Script in @($Builder, $Verifier, (Join-Path $PSScriptRoot 'install-release-runtime.ps1'), (Join-Path $PSScriptRoot 'package-all.ps1'), (Join-Path $PSScriptRoot 'package-gui.ps1'))) {
    $Tokens = $null; $Errors = $null
    $null = [Management.Automation.Language.Parser]::ParseFile($Script, [ref]$Tokens, [ref]$Errors)
    if ($Errors.Count -ne 0) { throw "PowerShell syntax errors in $Script" }
}
if ($IncompatibleRuntime) {
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $Verifier -Directory $IncompatibleRuntime
    if ($LASTEXITCODE -eq 0) { throw 'The runtime gate accepted the known incompatible DLL set.' }
    Write-Host 'PASS incompatible DLL set rejected'
}
if ($CompatibleRuntime) {
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $Verifier -Directory $CompatibleRuntime
    if ($LASTEXITCODE -ne 0) { throw 'The runtime gate rejected the compatible DLL set.' }
    Write-Host 'PASS compatible DLL set accepted'
}
Write-Host 'PASS unified CLI/GUI/SDK build plans, packaging gates and PowerShell syntax'
