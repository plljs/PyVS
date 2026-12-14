# PoemAI Buddy desktop notification final gate wiring.
# Dot-source this file in a real external E2E environment after configuring
# the Buddy notification probe env. This only wires POEM_E2E_* to the strict
# runner; it does not prove notification_loop=ok by itself.

$WorkspaceRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..")
$DefaultEvidencePath = Join-Path $WorkspaceRoot "target\buddy-desktop-notification-final-gate.json"

if (-not $env:POEM_E2E_BUDDY_DESKTOP_NOTIFICATION_LOOP_EVIDENCE_JSON) {
    $env:POEM_E2E_BUDDY_DESKTOP_NOTIFICATION_LOOP_EVIDENCE_JSON = $DefaultEvidencePath
}

$EvidencePath = $env:POEM_E2E_BUDDY_DESKTOP_NOTIFICATION_LOOP_EVIDENCE_JSON
$env:POEM_E2E_BUDDY_DESKTOP_NOTIFICATION_LOOP = "cargo run -p xtask -- buddy-desktop-notification-probe `"$EvidencePath`""

Write-Host "Configured POEM_E2E_BUDDY_DESKTOP_NOTIFICATION_LOOP"
Write-Host "Evidence: $EvidencePath"
Write-Host "Run preflight before audit: powershell.exe -NoProfile -ExecutionPolicy Bypass -File fixtures\e2e\buddy-desktop-notification-final-gate.preflight.ps1"
