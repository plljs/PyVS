param(
    [string]$EvidenceJson = $env:POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP_EVIDENCE_JSON
)

$ErrorActionPreference = "Stop"

function Get-VoiceEnvAny {
    param([string[]]$Names)
    foreach ($name in $Names) {
        $value = [Environment]::GetEnvironmentVariable($name)
        if (-not [string]::IsNullOrWhiteSpace($value)) {
            return $value
        }
    }
    return $null
}

function Write-BlockedReport {
    param(
        [string]$Path,
        [string[]]$Blockers,
        [string[]]$Diagnostics
    )

    if ([string]::IsNullOrWhiteSpace($Path)) {
        $Path = "target\voice-real-roundtrip-final-gate.blocked.json"
    }
    $parent = Split-Path -Parent $Path
    if (-not [string]::IsNullOrWhiteSpace($parent)) {
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
    }
    $report = [ordered]@{
        scenario = "voice_real_stt_tts_roundtrip"
        marker = "voice_roundtrip=blocked"
        blocked = $true
        run_id = if ($env:POEM_VOICE_E2E_RUN_ID) { $env:POEM_VOICE_E2E_RUN_ID } else { "voice-final-gate-blocked" }
        platform = "$([System.Environment]::OSVersion.Platform)-$([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture)"
        evidence_path = $Path
        blockers = $Blockers
        diagnostics = $Diagnostics
        final_gate_env = @{
            command = "POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP"
            evidence = "POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP_EVIDENCE_JSON"
        }
        required_real_env = @(
            "POEM_VOICE_E2E_RUST_BINARY_SHA256",
            "POEM_VOICE_E2E_AUDIO_INPUT_SAMPLE_PATH or POEM_VOICE_AUDIO_INPUT_SAMPLE_PATH",
            "POEM_VOICE_E2E_AUDIO_INPUT_DEVICE or POEM_VOICE_AUDIO_INPUT_DEVICE",
            "POEM_VOICE_E2E_STT_PROVIDER_NAME or POEM_VOICE_STT_PROVIDER_NAME",
            "POEM_VOICE_E2E_TTS_PROVIDER_NAME or POEM_VOICE_TTS_PROVIDER_NAME",
            "POEM_VOICE_E2E_TTS_PROVIDER_INJECTION_TRACE or POEM_VOICE_TTS_PROVIDER_INJECTION_TRACE",
            "POEM_VOICE_E2E_TTS_OUTPUT_AUDIO_PATH or POEM_VOICE_TTS_OUTPUT_AUDIO_PATH",
            "POEM_VOICE_E2E_AUDIO_OUTPUT_DEVICE or POEM_VOICE_AUDIO_OUTPUT_DEVICE"
        )
        probe_commands = @{
            POEM_VOICE_REAL_ROUNDTRIP_AUDIO_INPUT_COMMAND = $env:POEM_VOICE_REAL_ROUNDTRIP_AUDIO_INPUT_COMMAND
            POEM_VOICE_REAL_ROUNDTRIP_STT_COMMAND = $env:POEM_VOICE_REAL_ROUNDTRIP_STT_COMMAND
            POEM_VOICE_REAL_ROUNDTRIP_TTS_COMMAND = $env:POEM_VOICE_REAL_ROUNDTRIP_TTS_COMMAND
            POEM_VOICE_REAL_ROUNDTRIP_AUDIO_OUTPUT_COMMAND = $env:POEM_VOICE_REAL_ROUNDTRIP_AUDIO_OUTPUT_COMMAND
        }
        forbidden_substitutes = @(
            "fake/mock/offline/test provider names",
            "hard-coded recognized_text without provider trace",
            "empty or synthetic silent audio",
            "declaring audio output without checksum, loopback, PCM energy, or equivalent probe"
        )
    }
    $json = $report | ConvertTo-Json -Depth 8
    $resolvedPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path)
    [System.IO.File]::WriteAllText($resolvedPath, "$json`n", [System.Text.UTF8Encoding]::new($false))
    [Console]::Error.WriteLine("voice_roundtrip=blocked; blocked_report=$Path; blockers=$($Blockers -join ',')")
}

$blockers = New-Object System.Collections.Generic.List[string]
$diagnostics = New-Object System.Collections.Generic.List[string]

if ([string]::IsNullOrWhiteSpace($EvidenceJson)) {
    $blockers.Add("missing_env:POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP_EVIDENCE_JSON")
    $EvidenceJson = "target\voice-real-roundtrip-final-gate.blocked.json"
}

$probeRoot = "fixtures\e2e\voice-real-roundtrip-probes"
$defaultCommands = @{
    POEM_VOICE_REAL_ROUNDTRIP_AUDIO_INPUT_COMMAND = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$probeRoot\audio-input-observe.ps1`""
    POEM_VOICE_REAL_ROUNDTRIP_STT_COMMAND = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$probeRoot\stt-provider-observe.ps1`""
    POEM_VOICE_REAL_ROUNDTRIP_TTS_COMMAND = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$probeRoot\tts-provider-observe.ps1`""
    POEM_VOICE_REAL_ROUNDTRIP_AUDIO_OUTPUT_COMMAND = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$probeRoot\audio-output-probe.ps1`""
}

foreach ($entry in $defaultCommands.GetEnumerator()) {
    if ([string]::IsNullOrWhiteSpace([Environment]::GetEnvironmentVariable($entry.Key))) {
        [Environment]::SetEnvironmentVariable($entry.Key, $entry.Value, "Process")
        $diagnostics.Add("defaulted $($entry.Key) to fixture probe script")
    }
}

foreach ($requiredAny in @(
    @("POEM_VOICE_E2E_RUST_BINARY_SHA256"),
    @("POEM_VOICE_E2E_AUDIO_INPUT_SAMPLE_PATH", "POEM_VOICE_AUDIO_INPUT_SAMPLE_PATH"),
    @("POEM_VOICE_E2E_AUDIO_INPUT_DEVICE", "POEM_VOICE_AUDIO_INPUT_DEVICE"),
    @("POEM_VOICE_E2E_STT_PROVIDER_NAME", "POEM_VOICE_STT_PROVIDER_NAME"),
    @("POEM_VOICE_E2E_TTS_PROVIDER_NAME", "POEM_VOICE_TTS_PROVIDER_NAME"),
    @("POEM_VOICE_E2E_TTS_PROVIDER_INJECTION_TRACE", "POEM_VOICE_TTS_PROVIDER_INJECTION_TRACE"),
    @("POEM_VOICE_E2E_TTS_OUTPUT_AUDIO_PATH", "POEM_VOICE_TTS_OUTPUT_AUDIO_PATH"),
    @("POEM_VOICE_E2E_AUDIO_OUTPUT_DEVICE", "POEM_VOICE_AUDIO_OUTPUT_DEVICE")
)) {
    if ([string]::IsNullOrWhiteSpace((Get-VoiceEnvAny $requiredAny))) {
        $blockers.Add("missing_env_any:$($requiredAny -join '|')")
    }
}

$sttHasTranscript = -not [string]::IsNullOrWhiteSpace((Get-VoiceEnvAny @("POEM_VOICE_E2E_STT_TRANSCRIPT_JSON", "POEM_VOICE_STT_TRANSCRIPT_JSON")))
$sttHasEndpoint = -not [string]::IsNullOrWhiteSpace((Get-VoiceEnvAny @("POEM_VOICE_E2E_STT_ENDPOINT", "POEM_VOICE_STT_ENDPOINT"))) -and -not [string]::IsNullOrWhiteSpace((Get-VoiceEnvAny @("POEM_VOICE_E2E_STT_API_KEY", "POEM_VOICE_STT_API_KEY")))
if (-not $sttHasTranscript -and -not $sttHasEndpoint) {
    $blockers.Add("missing_stt_observation:POEM_VOICE_E2E_STT_TRANSCRIPT_JSON|POEM_VOICE_STT_TRANSCRIPT_JSON or endpoint+api_key")
}

$ttsHasResult = -not [string]::IsNullOrWhiteSpace((Get-VoiceEnvAny @("POEM_VOICE_E2E_TTS_RESULT_JSON", "POEM_VOICE_TTS_RESULT_JSON")))
$ttsHasEndpoint = -not [string]::IsNullOrWhiteSpace((Get-VoiceEnvAny @("POEM_VOICE_E2E_TTS_ENDPOINT", "POEM_VOICE_TTS_ENDPOINT"))) -and -not [string]::IsNullOrWhiteSpace((Get-VoiceEnvAny @("POEM_VOICE_E2E_TTS_API_KEY", "POEM_VOICE_TTS_API_KEY")))
if (-not $ttsHasResult -and -not $ttsHasEndpoint) {
    $blockers.Add("missing_tts_observation:POEM_VOICE_E2E_TTS_RESULT_JSON|POEM_VOICE_TTS_RESULT_JSON or endpoint+api_key")
}

if ($blockers.Count -gt 0) {
    Write-BlockedReport -Path $EvidenceJson -Blockers $blockers.ToArray() -Diagnostics $diagnostics.ToArray()
    exit 1
}

cargo run -p xtask -- voice-real-roundtrip-probe "$EvidenceJson"
exit $LASTEXITCODE
