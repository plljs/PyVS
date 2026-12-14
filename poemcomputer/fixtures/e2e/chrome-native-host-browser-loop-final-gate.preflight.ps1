param(
    [string]$OutputPath = "target\chrome-native-host-browser-loop-final-gate.preflight.json"
)

function Add-IfMissing {
    param([System.Collections.Generic.List[string]]$Blockers, [string]$Name)
    $value = [Environment]::GetEnvironmentVariable($Name)
    if ([string]::IsNullOrWhiteSpace($value)) {
        $Blockers.Add("missing_env:$Name")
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

function Add-IfMissingDirectory {
    param([System.Collections.Generic.List[string]]$Blockers, [string]$Name)
    $value = [Environment]::GetEnvironmentVariable($Name)
    if ([string]::IsNullOrWhiteSpace($value)) {
        return
    }
    if (-not (Test-Path -LiteralPath $value -PathType Container)) {
        $Blockers.Add("missing_directory:$Name=$value")
    }
}

function Add-IfUnwritableParent {
    param([System.Collections.Generic.List[string]]$Blockers, [string]$Name)
    $value = [Environment]::GetEnvironmentVariable($Name)
    if ([string]::IsNullOrWhiteSpace($value)) {
        return
    }
    $parent = Split-Path -Parent $value
    if ([string]::IsNullOrWhiteSpace($parent)) {
        return
    }
    try {
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
    } catch {
        $Blockers.Add("unwritable_parent:$Name=$parent")
    }
}

function Add-IfPlaceholder {
    param([System.Collections.Generic.List[string]]$Blockers, [string]$Name)
    $value = [Environment]::GetEnvironmentVariable($Name)
    if ([string]::IsNullOrWhiteSpace($value)) {
        return
    }
    $lower = $value.Trim().ToLowerInvariant()
    if ($lower.Contains("<") -or $lower.Contains("fill-real") -or $lower.Contains("template:true") -or $lower.Contains("example.invalid")) {
        $Blockers.Add("placeholder_env:$Name")
    }
}

function Add-IfObviousFakeRunner {
    param([System.Collections.Generic.List[string]]$Blockers, [string]$Name)
    $value = [Environment]::GetEnvironmentVariable($Name)
    if ([string]::IsNullOrWhiteSpace($value)) {
        return
    }
    $compact = (($value.Trim().ToLowerInvariant() -split '\s+') -join ' ')
    if ($compact -match '(^|;|\s)(echo|write-output|write-host|printf)\s+browser_loop=ok') {
        $Blockers.Add("obvious_fake_runner_command:$Name")
        return
    }
    if ($compact -match 'mock observed-events|template|scripted frame-loop') {
        $Blockers.Add("forbidden_runner_hint:$Name")
    }
}

$blockers = [System.Collections.Generic.List[string]]::new()

@(
    "POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP",
    "POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP_EVIDENCE_JSON",
    "POEM_CHROME_RUST_BINARY",
    "POEM_CHROME_BROWSER_BINARY",
    "POEM_CHROME_EXTENSION_DIR",
    "POEM_CHROME_BROWSER_LOOP_TRACE_JSONL"
) | ForEach-Object { Add-IfMissing $blockers $_ }

@(
    "POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP",
    "POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP_EVIDENCE_JSON",
    "POEM_CHROME_RUST_BINARY",
    "POEM_CHROME_BROWSER_BINARY",
    "POEM_CHROME_EXTENSION_DIR",
    "POEM_CHROME_BROWSER_LOOP_TRACE_JSONL",
    "POEM_CHROME_BROWSER_LOOP_OBSERVED_EVENTS_JSON",
    "POEM_CHROME_BROWSER_LOOP_RUNNER_COMMAND"
) | ForEach-Object { Add-IfPlaceholder $blockers $_ }

Add-IfMissingFile $blockers "POEM_CHROME_RUST_BINARY"
Add-IfMissingFile $blockers "POEM_CHROME_BROWSER_BINARY"
Add-IfMissingDirectory $blockers "POEM_CHROME_EXTENSION_DIR"
Add-IfUnwritableParent $blockers "POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP_EVIDENCE_JSON"
Add-IfUnwritableParent $blockers "POEM_CHROME_BROWSER_LOOP_TRACE_JSONL"
Add-IfUnwritableParent $blockers "POEM_CHROME_BROWSER_LOOP_OBSERVED_EVENTS_JSON"
Add-IfObviousFakeRunner $blockers "POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP"
Add-IfObviousFakeRunner $blockers "POEM_CHROME_BROWSER_LOOP_RUNNER_COMMAND"

$ready = $blockers.Count -eq 0
$report = [ordered]@{
    scenario = "chrome_native_host_browser_loop"
    final_gate = "POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP"
    ready = $ready
    blocked = -not $ready
    blockers = @($blockers)
    wrapper_command = $env:POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP
    evidence_json = $env:POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP_EVIDENCE_JSON
    observed_events_json = $env:POEM_CHROME_BROWSER_LOOP_OBSERVED_EVENTS_JSON
    trace_jsonl = $env:POEM_CHROME_BROWSER_LOOP_TRACE_JSONL
    observer_contract = "fixtures/e2e/chrome-native-host-browser-loop.observer-contract.json"
    verifier = "cargo run -p xtask -- external-migration-verify-evidence chrome_native_host_browser_loop <evidence.json>"
    required_real_env = @(
        "POEM_CHROME_RUST_BINARY",
        "POEM_CHROME_BROWSER_BINARY",
        "POEM_CHROME_EXTENSION_DIR",
        "POEM_CHROME_BROWSER_LOOP_TRACE_JSONL"
    )
    required_trace_events = @(
        "browser_process",
        "extension_connected",
        "native_host_connected",
        "mcp_connected",
        "tabs_context",
        "tool_request",
        "tool_response",
        "notification",
        "mcp_disconnected"
    )
    forbidden_substitutes = @(
        "scripted frame-loop",
        "manifest-only check",
        "mock observed-events JSON",
        "browser_loop=ok echo without Chrome extension/native-host trace"
    )
}

$dir = Split-Path -Parent $OutputPath
if (-not [string]::IsNullOrWhiteSpace($dir)) {
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
}
$report | ConvertTo-Json -Depth 6 | Set-Content -Path $OutputPath -Encoding UTF8

if ($ready) {
    Write-Output "chrome_browser_loop_preflight=ok report=$OutputPath"
    exit 0
}

Write-Error "chrome_browser_loop_preflight=blocked report=$OutputPath"
exit 1
