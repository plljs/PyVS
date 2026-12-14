# PoemAI release signed publish final gate wiring.
# Dot-source this file after configuring release platform report and aggregation
# env. This only wires POEM_E2E_* to the strict aggregation runner.

$WorkspaceRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..")
$DefaultEvidencePath = Join-Path $WorkspaceRoot "target\release-signed-publish-final-gate.json"

if (-not $env:POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH_EVIDENCE_JSON) {
    $env:POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH_EVIDENCE_JSON = $DefaultEvidencePath
}

$EvidencePath = $env:POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH_EVIDENCE_JSON
$env:POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH = "cargo run -p xtask -- release-signed-publish-evidence-from-reports `"$EvidencePath`""

Write-Host "Configured POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH"
Write-Host "Evidence: $EvidencePath"
Write-Host "Run preflight before audit: powershell.exe -NoProfile -ExecutionPolicy Bypass -File fixtures\release\release-signed-publish-final-gate.preflight.ps1"
