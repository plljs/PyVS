param(
    [string]$EvidenceJson = $env:POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP_EVIDENCE_JSON,
    [string]$ObservedEventsJson = $env:POEM_CHROME_BROWSER_LOOP_OBSERVED_EVENTS_JSON
)

$ErrorActionPreference = "Stop"

function Write-BlockedReport {
    param(
        [string]$Path,
        [string[]]$Blockers,
        [string[]]$Diagnostics
    )

    if ([string]::IsNullOrWhiteSpace($Path)) {
        $Path = "target\chrome-browser-loop-final-gate.blocked.json"
    }
    $parent = Split-Path -Parent $Path
    if (-not [string]::IsNullOrWhiteSpace($parent)) {
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
    }
    $report = [ordered]@{
        template = $true
        scenario = "chrome_native_host_browser_loop"
        marker = "browser_loop=blocked"
        contract_version = 1
        runner_kind = "real_chrome_extension_native_host_trace"
        real_chrome_process = $false
        verifier_command = "cargo run -p xtask -- external-migration-verify-evidence chrome_native_host_browser_loop <evidence.json>"
        blocked = $true
        run_id = if ($env:POEM_CHROME_BROWSER_LOOP_RUN_ID) { $env:POEM_CHROME_BROWSER_LOOP_RUN_ID } else { "chrome-final-gate-blocked" }
        platform = "$([System.Environment]::OSVersion.Platform)-$([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture)"
        evidence_path = $Path
        observed_events_path = if ($ObservedEventsJson) { $ObservedEventsJson } else { "" }
        blockers = $Blockers
        diagnostics = $Diagnostics
        final_gate_env = @{
            command = "POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP"
            evidence = "POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP_EVIDENCE_JSON"
        }
        required_real_env = @(
            "POEM_CHROME_RUST_BINARY",
            "POEM_CHROME_BROWSER_BINARY",
            "POEM_CHROME_EXTENSION_DIR",
            "POEM_CHROME_BROWSER_LOOP_TRACE_JSONL"
        )
        generated_defaults = @{
            POEM_CHROME_BROWSER_LOOP_OBSERVED_EVENTS_JSON = if ($ObservedEventsJson) { $ObservedEventsJson } else { "target\chrome-observed-events.json" }
            POEM_CHROME_BROWSER_LOOP_RUNNER_COMMAND = "node scripts/chrome-browser-loop-observer.mjs <observed-events.json>"
        }
        success_contract = @{
            required_marker = "browser_loop=ok"
            contract_version = 1
            runner_kind = "real_chrome_extension_native_host_trace"
            real_chrome_process = $true
            verifier = "cargo run -p xtask -- external-migration-verify-evidence chrome_native_host_browser_loop <evidence.json>"
        }
        forbidden_substitutes = @(
            "scripted frame-loop",
            "manifest-only check",
            "mock observed-events JSON",
            "browser_loop=ok echo without Chrome extension/native-host trace"
        )
    }
    $json = $report | ConvertTo-Json -Depth 8
    $resolvedPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path)
    [System.IO.File]::WriteAllText($resolvedPath, "$json`n", [System.Text.UTF8Encoding]::new($false))
    [Console]::Error.WriteLine("browser_loop=blocked; blocked_report=$Path; blockers=$($Blockers -join ',')")
}

$blockers = New-Object System.Collections.Generic.List[string]
$diagnostics = New-Object System.Collections.Generic.List[string]

if ([string]::IsNullOrWhiteSpace($EvidenceJson)) {
    $blockers.Add("missing_env:POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP_EVIDENCE_JSON")
    $EvidenceJson = "target\chrome-browser-loop-final-gate.blocked.json"
}

if ([string]::IsNullOrWhiteSpace($ObservedEventsJson)) {
    $ObservedEventsJson = "target\chrome-observed-events.json"
    $env:POEM_CHROME_BROWSER_LOOP_OBSERVED_EVENTS_JSON = $ObservedEventsJson
    $diagnostics.Add("defaulted POEM_CHROME_BROWSER_LOOP_OBSERVED_EVENTS_JSON=$ObservedEventsJson")
}

foreach ($name in @(
    "POEM_CHROME_RUST_BINARY",
    "POEM_CHROME_BROWSER_BINARY",
    "POEM_CHROME_EXTENSION_DIR",
    "POEM_CHROME_BROWSER_LOOP_TRACE_JSONL"
)) {
    $value = [Environment]::GetEnvironmentVariable($name)
    if ([string]::IsNullOrWhiteSpace($value)) {
        $blockers.Add("missing_env:$name")
    }
}

if (-not [string]::IsNullOrWhiteSpace($env:POEM_CHROME_RUST_BINARY)) {
    if (-not (Test-Path -LiteralPath $env:POEM_CHROME_RUST_BINARY -PathType Leaf)) {
        $blockers.Add("missing_or_not_file:POEM_CHROME_RUST_BINARY")
    }
}

if (-not [string]::IsNullOrWhiteSpace($env:POEM_CHROME_BROWSER_BINARY)) {
    if (-not (Test-Path -LiteralPath $env:POEM_CHROME_BROWSER_BINARY -PathType Leaf)) {
        $blockers.Add("missing_or_not_file:POEM_CHROME_BROWSER_BINARY")
    }
}

if (-not [string]::IsNullOrWhiteSpace($env:POEM_CHROME_EXTENSION_DIR)) {
    if (-not (Test-Path -LiteralPath $env:POEM_CHROME_EXTENSION_DIR -PathType Container)) {
        $blockers.Add("missing_or_not_directory:POEM_CHROME_EXTENSION_DIR")
    }
}

if (-not [string]::IsNullOrWhiteSpace($env:POEM_CHROME_BROWSER_LOOP_TRACE_JSONL)) {
    $traceParent = Split-Path -Parent $env:POEM_CHROME_BROWSER_LOOP_TRACE_JSONL
    if (-not [string]::IsNullOrWhiteSpace($traceParent)) {
        try {
            New-Item -ItemType Directory -Force -Path $traceParent | Out-Null
        } catch {
            $blockers.Add("trace_parent_unwritable:POEM_CHROME_BROWSER_LOOP_TRACE_JSONL")
            $diagnostics.Add("trace_parent_error=$($_.Exception.Message)")
        }
    }
}

if ([string]::IsNullOrWhiteSpace($env:POEM_CHROME_BROWSER_LOOP_RUNNER_COMMAND)) {
    $env:POEM_CHROME_BROWSER_LOOP_RUNNER_COMMAND = "node scripts/chrome-browser-loop-observer.mjs `"$ObservedEventsJson`""
    $diagnostics.Add("defaulted POEM_CHROME_BROWSER_LOOP_RUNNER_COMMAND to observer script")
}

if ($blockers.Count -gt 0) {
    Write-BlockedReport -Path $EvidenceJson -Blockers $blockers.ToArray() -Diagnostics $diagnostics.ToArray()
    exit 1
}

cargo run -p xtask -- chrome-native-host-browser-loop-runner "$EvidenceJson" "$ObservedEventsJson"
$exitCode = $LASTEXITCODE
if ($exitCode -eq 0) {
    Write-Output "browser_loop=ok; evidence_json=$EvidenceJson; verifier=cargo run -p xtask -- external-migration-verify-evidence chrome_native_host_browser_loop `"$EvidenceJson`""
}
exit $exitCode
