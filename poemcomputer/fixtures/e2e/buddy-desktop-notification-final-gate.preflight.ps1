param(
    [string]$OutputPath = "target\buddy-desktop-notification-final-gate.preflight.json"
)

function Add-IfMissing {
    param([System.Collections.Generic.List[string]]$Blockers, [string]$Name)
    $value = [Environment]::GetEnvironmentVariable($Name)
    if ([string]::IsNullOrWhiteSpace($value)) {
        $Blockers.Add("missing_env:$Name")
    }
}

function Add-IfObviousFakeCommand {
    param([System.Collections.Generic.List[string]]$Blockers, [string]$Name)
    $value = [Environment]::GetEnvironmentVariable($Name)
    if ([string]::IsNullOrWhiteSpace($value)) {
        return
    }
    $normalized = $value.Trim().Trim('"').Trim("'").ToLowerInvariant()
    $beforeComment = ($normalized -split '#', 2)[0]
    $compact = ($normalized -split '\s+') -join ' '
    $compactBeforeComment = ($beforeComment -split '\s+') -join ' '
    $fakePrefixes = @(
        "echo notification_id=",
        "write-output notification_id=",
        "write-host notification_id=",
        "printf notification_id=",
        "cmd /c echo notification_id="
    )
    $printOnlyPatterns = @(
        "write-output 'notification_id=",
        "write-output `"notification_id=",
        "write-host 'notification_id=",
        "write-host `"notification_id=",
        "echo notification_id=",
        "printf notification_id="
    )
    $realProbeHints = @(
        ".ps1",
        "burnttoast",
        "new-burnttoastnotification",
        "osascript",
        "terminal-notifier",
        "notify-send",
        "dbus-monitor",
        "cargo run",
        "poem",
        "watcher",
        "proof",
        "state",
        "toast"
    )
    $onlyPrintsNotificationId = $false
    foreach ($prefix in $fakePrefixes) {
        if ($compact.StartsWith($prefix)) {
            $onlyPrintsNotificationId = $true
            break
        }
    }
    foreach ($pattern in $printOnlyPatterns) {
        if ($compactBeforeComment.Contains($pattern)) {
            $onlyPrintsNotificationId = $true
            break
        }
    }
    if ($onlyPrintsNotificationId) {
        $Blockers.Add("obvious_fake_probe_command:$Name")
        return
    }
    $hasRealProbeHint = $false
    foreach ($hint in $realProbeHints) {
        if ($compact.Contains($hint)) {
            $hasRealProbeHint = $true
            break
        }
    }
    if (-not $hasRealProbeHint) {
        $Blockers.Add("missing_real_probe_hint:$Name")
    }
}

function Add-IfInvalidSha256 {
    param([System.Collections.Generic.List[string]]$Blockers, [string]$Name)
    $value = [Environment]::GetEnvironmentVariable($Name)
    if ([string]::IsNullOrWhiteSpace($value)) {
        return
    }
    if ($value -notmatch '^[0-9a-fA-F]{64}$') {
        $Blockers.Add("invalid_sha256:$Name")
    }
}

function Add-IfMissingFile {
    param([System.Collections.Generic.List[string]]$Blockers, [string]$Name)
    $value = [Environment]::GetEnvironmentVariable($Name)
    if ([string]::IsNullOrWhiteSpace($value)) {
        return
    }
    if (-not (Test-Path -LiteralPath $value -PathType Leaf)) {
        $Blockers.Add("missing_file:$Name=$value")
    }
}

function Add-IfInvalidWindowsProof {
    param(
        [System.Collections.Generic.List[string]]$Blockers,
        [string]$Name,
        [string]$Kind
    )
    $path = [Environment]::GetEnvironmentVariable($Name)
    $notificationId = [Environment]::GetEnvironmentVariable("POEM_BUDDY_NOTIFICATION_ID")
    if ([string]::IsNullOrWhiteSpace($path) -or -not (Test-Path -LiteralPath $path -PathType Leaf)) {
        return
    }
    try {
        $proof = Get-Content -LiteralPath $path -Raw | ConvertFrom-Json
    } catch {
        $Blockers.Add("invalid_json:$Name")
        return
    }
    if ($proof.notification_id -ne $notificationId) {
        $Blockers.Add("notification_id_mismatch:$Name")
    }
    if ($Kind -eq "callback") {
        if ($proof.observed -ne $true) {
            $Blockers.Add("callback_not_observed:$Name")
        }
        $allowed = @("activate", "click", "action", "ack", "timeout", "event-log", "toast-history", "external-watcher")
        if ($allowed -notcontains ([string]$proof.source)) {
            $Blockers.Add("invalid_callback_source:$Name")
        }
        if ([string]::IsNullOrWhiteSpace([string]$proof.probe)) {
            $Blockers.Add("missing_callback_probe:$Name")
        }
        Add-IfForbiddenProofText $Blockers $Name "callback_probe" ([string]$proof.probe)
        if (-not $proof.diagnostics -or $proof.diagnostics.Count -lt 1) {
            $Blockers.Add("missing_callback_diagnostics:$Name")
        }
        foreach ($diagnostic in @($proof.diagnostics)) {
            Add-IfForbiddenProofText $Blockers $Name "callback_diagnostics" ([string]$diagnostic)
        }
    } elseif ($Kind -eq "state") {
        if ($proof.restored -ne $true) {
            $Blockers.Add("state_not_restored:$Name")
        }
        if ([string]::IsNullOrWhiteSpace([string]$proof.source)) {
            $Blockers.Add("missing_state_restore_source:$Name")
        }
        if ([string]::IsNullOrWhiteSpace([string]$proof.probe)) {
            $Blockers.Add("missing_state_restore_probe:$Name")
        }
        Add-IfForbiddenProofText $Blockers $Name "state_restore_probe" ([string]$proof.probe)
        if (-not $proof.diagnostics -or $proof.diagnostics.Count -lt 1) {
            $Blockers.Add("missing_state_restore_diagnostics:$Name")
        }
        foreach ($diagnostic in @($proof.diagnostics)) {
            Add-IfForbiddenProofText $Blockers $Name "state_restore_diagnostics" ([string]$diagnostic)
        }
    }
}

function Add-IfForbiddenProofText {
    param(
        [System.Collections.Generic.List[string]]$Blockers,
        [string]$Name,
        [string]$Field,
        [string]$Value
    )
    if ([string]::IsNullOrWhiteSpace($Value)) {
        return
    }
    if ($Value -match '(?i)(echo notification_id=|write-output notification_id=|write-host notification_id=|printf notification_id=|manual proof|manual claim|without real watcher|without real checker|without observing|fake|mock|synthetic|local buddy state test|tui notification queue|schema-example|template)') {
        $Blockers.Add("forbidden_proof_text:${Name}:${Field}")
    }
}

$blockers = [System.Collections.Generic.List[string]]::new()

@(
    "POEM_E2E_BUDDY_DESKTOP_NOTIFICATION_LOOP",
    "POEM_E2E_BUDDY_DESKTOP_NOTIFICATION_LOOP_EVIDENCE_JSON",
    "POEM_BUDDY_NOTIFICATION_RUN_ID",
    "POEM_BUDDY_NOTIFICATION_RUST_BINARY_SHA256",
    "POEM_BUDDY_NOTIFICATION_BACKEND_NAME",
    "POEM_BUDDY_NOTIFICATION_ID",
    "POEM_BUDDY_NOTIFICATION_DELIVER_COMMAND",
    "POEM_BUDDY_NOTIFICATION_CALLBACK_COMMAND",
    "POEM_BUDDY_NOTIFICATION_STATE_RESTORE_COMMAND"
) | ForEach-Object { Add-IfMissing $blockers $_ }

Add-IfInvalidSha256 $blockers "POEM_BUDDY_NOTIFICATION_RUST_BINARY_SHA256"
@(
    "POEM_BUDDY_NOTIFICATION_DELIVER_COMMAND",
    "POEM_BUDDY_NOTIFICATION_CALLBACK_COMMAND",
    "POEM_BUDDY_NOTIFICATION_STATE_RESTORE_COMMAND"
) | ForEach-Object { Add-IfObviousFakeCommand $blockers $_ }

if ($env:POEM_BUDDY_NOTIFICATION_BACKEND_NAME -match "Windows Toast") {
    Add-IfMissing $blockers "POEM_BUDDY_WINDOWS_TOAST_CALLBACK_PROOF_JSON"
    Add-IfMissing $blockers "POEM_BUDDY_WINDOWS_TOAST_STATE_PROOF_JSON"
    Add-IfMissingFile $blockers "POEM_BUDDY_WINDOWS_TOAST_CALLBACK_PROOF_JSON"
    Add-IfMissingFile $blockers "POEM_BUDDY_WINDOWS_TOAST_STATE_PROOF_JSON"
    Add-IfInvalidWindowsProof $blockers "POEM_BUDDY_WINDOWS_TOAST_CALLBACK_PROOF_JSON" "callback"
    Add-IfInvalidWindowsProof $blockers "POEM_BUDDY_WINDOWS_TOAST_STATE_PROOF_JSON" "state"
}

$ready = $blockers.Count -eq 0
$report = [ordered]@{
    scenario = "buddy_desktop_notification_loop"
    final_gate = "POEM_E2E_BUDDY_DESKTOP_NOTIFICATION_LOOP"
    ready = $ready
    blocked = -not $ready
    blockers = @($blockers)
    wrapper_command = $env:POEM_E2E_BUDDY_DESKTOP_NOTIFICATION_LOOP
    evidence_json = $env:POEM_E2E_BUDDY_DESKTOP_NOTIFICATION_LOOP_EVIDENCE_JSON
    probe_contract = "fixtures/e2e/buddy-desktop-notification-loop.probe-contract.json"
    verifier = "cargo run -p xtask -- external-migration-verify-evidence buddy_desktop_notification_loop <evidence.json>"
    role_output_tokens = @(
        "delivery_probe=<real OS notification backend>",
        "callback_source=activate|click|action|ack|timeout|event-log|toast-history|external-watcher",
        "state_restore_source=buddy-state-restore-check|persisted-state plus state_restore_probe=<summary>"
    )
    forbidden_substitutes = @(
        "commands that only echo notification_id without observing a real OS notification backend",
        "local Buddy state model tests",
        "TUI notification queue tests"
    )
}

$dir = Split-Path -Parent $OutputPath
if (-not [string]::IsNullOrWhiteSpace($dir)) {
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
}
$report | ConvertTo-Json -Depth 6 | Set-Content -Path $OutputPath -Encoding UTF8

if ($ready) {
    Write-Output "buddy_final_gate_preflight=ok report=$OutputPath"
    exit 0
}

Write-Error "buddy_final_gate_preflight=blocked report=$OutputPath"
exit 1
