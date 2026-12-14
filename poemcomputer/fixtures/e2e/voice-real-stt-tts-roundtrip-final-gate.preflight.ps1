param(
    [string]$OutputPath = "target\voice-real-stt-tts-roundtrip-final-gate.preflight.json"
)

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

function Add-IfMissing {
    param([System.Collections.Generic.List[string]]$Blockers, [string]$Name)
    $value = [Environment]::GetEnvironmentVariable($Name)
    if ([string]::IsNullOrWhiteSpace($value)) {
        $Blockers.Add("missing_env:$Name")
    }
}

function Add-IfMissingAny {
    param([System.Collections.Generic.List[string]]$Blockers, [string[]]$Names)
    if ([string]::IsNullOrWhiteSpace((Get-VoiceEnvAny $Names))) {
        $Blockers.Add("missing_env_any:$($Names -join '|')")
    }
}

function Add-IfMissingFileAny {
    param([System.Collections.Generic.List[string]]$Blockers, [string[]]$Names)
    $value = Get-VoiceEnvAny $Names
    if ([string]::IsNullOrWhiteSpace($value)) {
        return
    }
    if (-not (Test-Path -LiteralPath $value -PathType Leaf)) {
        $Blockers.Add("missing_file_any:$($Names -join '|')=$value")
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

function Add-IfPlaceholderAny {
    param([System.Collections.Generic.List[string]]$Blockers, [string[]]$Names)
    foreach ($name in $Names) {
        $value = [Environment]::GetEnvironmentVariable($name)
        if ([string]::IsNullOrWhiteSpace($value)) {
            continue
        }
        $lower = $value.Trim().ToLowerInvariant()
        if ($lower.Contains("<") -or $lower.Contains("fill-real") -or $lower.Contains("template:true") -or $lower.Contains("example.invalid") -or $lower.Contains("placeholder")) {
            $Blockers.Add("placeholder_env:$name")
        }
    }
}

function Add-IfForbiddenProviderAny {
    param([System.Collections.Generic.List[string]]$Blockers, [string[]]$Names)
    foreach ($name in $Names) {
        $value = [Environment]::GetEnvironmentVariable($name)
        if ([string]::IsNullOrWhiteSpace($value)) {
            continue
        }
        if ($value -match '(?i)(fake|mock|offline|test|synthetic|placeholder)') {
            $Blockers.Add("forbidden_provider_env:$name")
        }
    }
}

function Add-IfObviousFakeCommand {
    param([System.Collections.Generic.List[string]]$Blockers, [string]$Name)
    $value = [Environment]::GetEnvironmentVariable($Name)
    if ([string]::IsNullOrWhiteSpace($value)) {
        return
    }
    $compact = (($value.Trim().ToLowerInvariant() -split '\s+') -join ' ')
    if ($compact -match '(^|;|\s)(echo|write-output|write-host|printf)\s+(voice_roundtrip=ok|voice_roundtrip_evidence=ok|evidence_json=ok)') {
        $Blockers.Add("obvious_fake_probe_command:$Name")
        return
    }
    if ($compact -match '(mock|offline|synthetic|template|hard-coded|hardcoded)') {
        $Blockers.Add("forbidden_probe_command_hint:$Name")
    }
}

$blockers = [System.Collections.Generic.List[string]]::new()

Add-IfMissing $blockers "POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP"
Add-IfMissing $blockers "POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP_EVIDENCE_JSON"
Add-IfMissing $blockers "POEM_VOICE_E2E_RUST_BINARY_SHA256"

@(
    @("POEM_VOICE_E2E_AUDIO_INPUT_SAMPLE_PATH", "POEM_VOICE_AUDIO_INPUT_SAMPLE_PATH"),
    @("POEM_VOICE_E2E_AUDIO_INPUT_DEVICE", "POEM_VOICE_AUDIO_INPUT_DEVICE"),
    @("POEM_VOICE_E2E_STT_PROVIDER_NAME", "POEM_VOICE_STT_PROVIDER_NAME"),
    @("POEM_VOICE_E2E_TTS_PROVIDER_NAME", "POEM_VOICE_TTS_PROVIDER_NAME"),
    @("POEM_VOICE_E2E_TTS_PROVIDER_INJECTION_TRACE", "POEM_VOICE_TTS_PROVIDER_INJECTION_TRACE"),
    @("POEM_VOICE_E2E_TTS_OUTPUT_AUDIO_PATH", "POEM_VOICE_TTS_OUTPUT_AUDIO_PATH"),
    @("POEM_VOICE_E2E_AUDIO_OUTPUT_DEVICE", "POEM_VOICE_AUDIO_OUTPUT_DEVICE")
) | ForEach-Object { Add-IfMissingAny $blockers $_ }

Add-IfMissingFileAny $blockers @("POEM_VOICE_E2E_AUDIO_INPUT_SAMPLE_PATH", "POEM_VOICE_AUDIO_INPUT_SAMPLE_PATH")
Add-IfMissingFileAny $blockers @("POEM_VOICE_E2E_TTS_OUTPUT_AUDIO_PATH", "POEM_VOICE_TTS_OUTPUT_AUDIO_PATH")
Add-IfMissingFileAny $blockers @("POEM_VOICE_E2E_AUDIO_OUTPUT_LOOPBACK_PROBE_PATH", "POEM_VOICE_AUDIO_OUTPUT_LOOPBACK_PROBE_PATH")
Add-IfUnwritableParent $blockers "POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP_EVIDENCE_JSON"

@(
    @("POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP"),
    @("POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP_EVIDENCE_JSON"),
    @("POEM_VOICE_E2E_AUDIO_INPUT_SAMPLE_PATH", "POEM_VOICE_AUDIO_INPUT_SAMPLE_PATH"),
    @("POEM_VOICE_E2E_STT_ENDPOINT", "POEM_VOICE_STT_ENDPOINT"),
    @("POEM_VOICE_E2E_STT_TRANSCRIPT_JSON", "POEM_VOICE_STT_TRANSCRIPT_JSON"),
    @("POEM_VOICE_E2E_TTS_ENDPOINT", "POEM_VOICE_TTS_ENDPOINT"),
    @("POEM_VOICE_E2E_TTS_RESULT_JSON", "POEM_VOICE_TTS_RESULT_JSON")
) | ForEach-Object { Add-IfPlaceholderAny $blockers $_ }

Add-IfForbiddenProviderAny $blockers @("POEM_VOICE_E2E_STT_PROVIDER_NAME", "POEM_VOICE_STT_PROVIDER_NAME")
Add-IfForbiddenProviderAny $blockers @("POEM_VOICE_E2E_TTS_PROVIDER_NAME", "POEM_VOICE_TTS_PROVIDER_NAME")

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

@(
    "POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP",
    "POEM_VOICE_REAL_ROUNDTRIP_AUDIO_INPUT_COMMAND",
    "POEM_VOICE_REAL_ROUNDTRIP_STT_COMMAND",
    "POEM_VOICE_REAL_ROUNDTRIP_TTS_COMMAND",
    "POEM_VOICE_REAL_ROUNDTRIP_AUDIO_OUTPUT_COMMAND"
) | ForEach-Object { Add-IfObviousFakeCommand $blockers $_ }

$ready = $blockers.Count -eq 0
$report = [ordered]@{
    scenario = "voice_real_stt_tts_roundtrip"
    final_gate = "POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP"
    ready = $ready
    blocked = -not $ready
    blockers = @($blockers)
    wrapper_command = $env:POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP
    evidence_json = $env:POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP_EVIDENCE_JSON
    probe_contract = "fixtures/e2e/voice-real-stt-tts-roundtrip.probe-contract.json"
    verifier = "cargo run -p xtask -- external-migration-verify-evidence voice_real_stt_tts_roundtrip <evidence.json>"
    required_real_env = @(
        "POEM_VOICE_E2E_RUST_BINARY_SHA256",
        "POEM_VOICE_E2E_AUDIO_INPUT_SAMPLE_PATH or POEM_VOICE_AUDIO_INPUT_SAMPLE_PATH",
        "POEM_VOICE_E2E_AUDIO_INPUT_DEVICE or POEM_VOICE_AUDIO_INPUT_DEVICE",
        "POEM_VOICE_E2E_STT_PROVIDER_NAME or POEM_VOICE_STT_PROVIDER_NAME",
        "POEM_VOICE_E2E_STT_TRANSCRIPT_JSON or real STT endpoint+api_key",
        "POEM_VOICE_E2E_TTS_PROVIDER_NAME or POEM_VOICE_TTS_PROVIDER_NAME",
        "POEM_VOICE_E2E_TTS_PROVIDER_INJECTION_TRACE or POEM_VOICE_TTS_PROVIDER_INJECTION_TRACE",
        "POEM_VOICE_E2E_TTS_RESULT_JSON or real TTS endpoint+api_key",
        "POEM_VOICE_E2E_TTS_OUTPUT_AUDIO_PATH or POEM_VOICE_TTS_OUTPUT_AUDIO_PATH",
        "POEM_VOICE_E2E_AUDIO_OUTPUT_DEVICE or POEM_VOICE_AUDIO_OUTPUT_DEVICE"
    )
    required_probe_outputs = @(
        "audio_input.sample_count >= 1",
        "stt.provider_injection_trace with real provider provenance",
        "stt.recognized_text non-empty",
        "tts.provider_injection_trace with real provider provenance",
        "tts.audio_sample_count >= 1",
        "audio_output.probe checksum|loopback|pcm-energy|equivalent"
    )
    forbidden_substitutes = @(
        "fake/mock/offline/test provider names",
        "hard-coded recognized_text without provider trace",
        "empty or synthetic silent audio",
        "declaring audio output without checksum, loopback, PCM energy, or equivalent probe",
        "voice_roundtrip=ok echo without real probe outputs"
    )
}

$dir = Split-Path -Parent $OutputPath
if (-not [string]::IsNullOrWhiteSpace($dir)) {
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
}
$report | ConvertTo-Json -Depth 6 | Set-Content -Path $OutputPath -Encoding UTF8

if ($ready) {
    Write-Output "voice_final_gate_preflight=ok report=$OutputPath"
    exit 0
}

Write-Error "voice_final_gate_preflight=blocked report=$OutputPath"
exit 1
