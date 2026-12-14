param(
  [string]$ProviderName = $(if ($env:POEM_VOICE_E2E_STT_PROVIDER_NAME) { $env:POEM_VOICE_E2E_STT_PROVIDER_NAME } else { $env:POEM_VOICE_STT_PROVIDER_NAME }),
  [string]$Endpoint = $(if ($env:POEM_VOICE_E2E_STT_ENDPOINT) { $env:POEM_VOICE_E2E_STT_ENDPOINT } else { $env:POEM_VOICE_STT_ENDPOINT }),
  [string]$ApiKey = $(if ($env:POEM_VOICE_E2E_STT_API_KEY) { $env:POEM_VOICE_E2E_STT_API_KEY } else { $env:POEM_VOICE_STT_API_KEY }),
  [string]$AudioPath = $(if ($env:POEM_VOICE_E2E_AUDIO_INPUT_SAMPLE_PATH) { $env:POEM_VOICE_E2E_AUDIO_INPUT_SAMPLE_PATH } else { $env:POEM_VOICE_AUDIO_INPUT_SAMPLE_PATH }),
  [string]$TranscriptJsonPath = $(if ($env:POEM_VOICE_E2E_STT_TRANSCRIPT_JSON) { $env:POEM_VOICE_E2E_STT_TRANSCRIPT_JSON } else { $env:POEM_VOICE_STT_TRANSCRIPT_JSON })
)

$ErrorActionPreference = 'Stop'

function Write-Blocked {
  param([string[]]$Blockers, [string]$Diagnostics)
  [Console]::Error.WriteLine((@{
    scenario = 'voice_real_stt_tts_roundtrip'
    probe = 'stt'
    blocked = $true
    blockers = $Blockers
    diagnostics = $Diagnostics
  } | ConvertTo-Json -Compress -Depth 6))
  exit 2
}

if ([string]::IsNullOrWhiteSpace($ProviderName)) {
  Write-Blocked @('missing_env_any:POEM_VOICE_E2E_STT_PROVIDER_NAME|POEM_VOICE_STT_PROVIDER_NAME') 'A real STT provider name is required.'
}
if ($ProviderName -match '(?i)(fake|mock|offline|test)') {
  Write-Blocked @("forbidden_provider:$ProviderName") 'Fake/mock/offline/test STT providers cannot satisfy real voice E2E.'
}
if ([string]::IsNullOrWhiteSpace($AudioPath) -or -not (Test-Path -LiteralPath $AudioPath -PathType Leaf)) {
  Write-Blocked @('missing_real_audio_input') 'STT probe requires the same real audio sample used by audio-input-observe.'
}

$recognizedText = $null
$durationMs = $null
$trace = $null

if (-not [string]::IsNullOrWhiteSpace($TranscriptJsonPath)) {
  if (-not (Test-Path -LiteralPath $TranscriptJsonPath -PathType Leaf)) {
    Write-Blocked @("missing_transcript_json:$TranscriptJsonPath") 'Configured STT transcript JSON does not exist.'
  }
  $transcript = Get-Content -LiteralPath $TranscriptJsonPath -Raw | ConvertFrom-Json
  if ($null -ne $transcript.provider_name -and [string]$transcript.provider_name -ne $ProviderName) {
    Write-Blocked @("stt_provider_name_mismatch:$TranscriptJsonPath") 'STT transcript JSON provider_name must match POEM_VOICE_STT_PROVIDER_NAME.'
  }
  $recognizedText = [string]$transcript.recognized_text
  $durationMs = [int64]$transcript.duration_ms
  $trace = [string]$transcript.provider_injection_trace
  if ($trace -match '(?i)(fake|mock|offline|synthetic|placeholder)') {
    Write-Blocked @("forbidden_provider_trace:$TranscriptJsonPath") 'STT provider injection trace cannot reference fake/mock/offline/synthetic substitutes.'
  }
} else {
  if ([string]::IsNullOrWhiteSpace($Endpoint)) {
    Write-Blocked @('missing_env_any:POEM_VOICE_E2E_STT_ENDPOINT|POEM_VOICE_STT_ENDPOINT') 'No STT endpoint or transcript JSON was provided.'
  }
  if ([string]::IsNullOrWhiteSpace($ApiKey)) {
    Write-Blocked @('missing_env_any:POEM_VOICE_E2E_STT_API_KEY|POEM_VOICE_STT_API_KEY') 'A real STT provider credential is required.'
  }
  $started = Get-Date
  $bytes = [System.IO.File]::ReadAllBytes((Resolve-Path -LiteralPath $AudioPath))
  try {
    $response = Invoke-RestMethod -Method Post -Uri $Endpoint -Headers @{ Authorization = "Bearer $ApiKey" } -ContentType 'application/octet-stream' -Body $bytes
  } catch {
    Write-Blocked @('stt_provider_request_failed') "STT provider request failed: $($_.Exception.Message)"
  }
  $durationMs = [Math]::Max(1, [int64]((Get-Date) - $started).TotalMilliseconds)
  foreach ($field in @('recognized_text', 'text', 'transcript')) {
    if ($null -ne $response.$field -and -not [string]::IsNullOrWhiteSpace([string]$response.$field)) {
      $recognizedText = [string]$response.$field
      break
    }
  }
  $trace = "provider=$ProviderName endpoint=$Endpoint audio=$AudioPath"
}

if ([string]::IsNullOrWhiteSpace($recognizedText)) {
  Write-Blocked @('empty_recognized_text') 'STT provider did not return non-empty recognized text.'
}
if ([string]::IsNullOrWhiteSpace($trace)) {
  Write-Blocked @('missing_provider_injection_trace') 'STT probe must prove Rust/runtime injected the real provider.'
}
if ($trace -match '(?i)(fake|mock|offline|synthetic|placeholder)') {
  Write-Blocked @('forbidden_provider_trace') 'STT provider injection trace cannot reference fake/mock/offline/synthetic substitutes.'
}
if ($trace.ToLowerInvariant() -notlike "*$($ProviderName.ToLowerInvariant())*") {
  Write-Blocked @('provider_trace_missing_provider_name') 'STT provider injection trace must include the configured real provider name.'
}
if ($trace -notmatch '(?i)(provider=|stt_provider=|voice_stream|runtime|injected|endpoint=)') {
  Write-Blocked @('provider_trace_missing_runtime_provenance') 'STT provider injection trace must include provider injection, runtime, voice_stream, or endpoint provenance.'
}
if ($durationMs -lt 1) {
  $durationMs = 1
}

@{
  provider_name = $ProviderName
  provider_injection_trace = $trace
  recognized_text = $recognizedText
  duration_ms = $durationMs
  diagnostics = "real_stt_provider_observed provider=$ProviderName audio=$AudioPath"
} | ConvertTo-Json -Compress -Depth 6
