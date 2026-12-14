param(
  [string]$ProviderName = $(if ($env:POEM_VOICE_E2E_TTS_PROVIDER_NAME) { $env:POEM_VOICE_E2E_TTS_PROVIDER_NAME } else { $env:POEM_VOICE_TTS_PROVIDER_NAME }),
  [string]$Endpoint = $(if ($env:POEM_VOICE_E2E_TTS_ENDPOINT) { $env:POEM_VOICE_E2E_TTS_ENDPOINT } else { $env:POEM_VOICE_TTS_ENDPOINT }),
  [string]$ApiKey = $(if ($env:POEM_VOICE_E2E_TTS_API_KEY) { $env:POEM_VOICE_E2E_TTS_API_KEY } else { $env:POEM_VOICE_TTS_API_KEY }),
  [string]$Text = $(if ($env:POEM_VOICE_E2E_TTS_TEXT) { $env:POEM_VOICE_E2E_TTS_TEXT } else { $env:POEM_VOICE_TTS_TEXT }),
  [string]$OutputPath = $(if ($env:POEM_VOICE_E2E_TTS_OUTPUT_AUDIO_PATH) { $env:POEM_VOICE_E2E_TTS_OUTPUT_AUDIO_PATH } else { $env:POEM_VOICE_TTS_OUTPUT_AUDIO_PATH }),
  [string]$ProviderResultJsonPath = $(if ($env:POEM_VOICE_E2E_TTS_RESULT_JSON) { $env:POEM_VOICE_E2E_TTS_RESULT_JSON } else { $env:POEM_VOICE_TTS_RESULT_JSON }),
  [string]$ProviderInjectionTrace = $(if ($env:POEM_VOICE_E2E_TTS_PROVIDER_INJECTION_TRACE) { $env:POEM_VOICE_E2E_TTS_PROVIDER_INJECTION_TRACE } else { $env:POEM_VOICE_TTS_PROVIDER_INJECTION_TRACE })
)

$ErrorActionPreference = 'Stop'

function Write-Blocked {
  param([string[]]$Blockers, [string]$Diagnostics)
  [Console]::Error.WriteLine((@{
    scenario = 'voice_real_stt_tts_roundtrip'
    probe = 'tts'
    blocked = $true
    blockers = $Blockers
    diagnostics = $Diagnostics
  } | ConvertTo-Json -Compress -Depth 6))
  exit 2
}

if ([string]::IsNullOrWhiteSpace($ProviderName)) {
  Write-Blocked @('missing_env_any:POEM_VOICE_E2E_TTS_PROVIDER_NAME|POEM_VOICE_TTS_PROVIDER_NAME') 'A real TTS provider name is required.'
}
if ($ProviderName -match '(?i)(fake|mock|offline|test)') {
  Write-Blocked @("forbidden_provider:$ProviderName") 'Fake/mock/offline/test TTS providers cannot satisfy real voice E2E.'
}
if ([string]::IsNullOrWhiteSpace($ProviderInjectionTrace)) {
  Write-Blocked @('missing_env_any:POEM_VOICE_E2E_TTS_PROVIDER_INJECTION_TRACE|POEM_VOICE_TTS_PROVIDER_INJECTION_TRACE') 'TTS probe must prove Rust/runtime injected the real provider.'
}
if ($ProviderInjectionTrace -match '(?i)(fake|mock|offline|synthetic|placeholder)') {
  Write-Blocked @('forbidden_provider_trace') 'TTS provider injection trace cannot reference fake/mock/offline/synthetic substitutes.'
}
if ($ProviderInjectionTrace.ToLowerInvariant() -notlike "*$($ProviderName.ToLowerInvariant())*") {
  Write-Blocked @('provider_trace_missing_provider_name') 'TTS provider injection trace must include the configured real provider name.'
}
if ($ProviderInjectionTrace -notmatch '(?i)(provider=|tts_provider=|voice_service|runtime|injected|endpoint=)') {
  Write-Blocked @('provider_trace_missing_runtime_provenance') 'TTS provider injection trace must include provider injection, runtime, voice_service, or endpoint provenance.'
}

$audioSampleCount = 0
if (-not [string]::IsNullOrWhiteSpace($ProviderResultJsonPath)) {
  if (-not (Test-Path -LiteralPath $ProviderResultJsonPath -PathType Leaf)) {
    Write-Blocked @("missing_tts_result_json:$ProviderResultJsonPath") 'Configured TTS provider result JSON does not exist.'
  }
  $result = Get-Content -LiteralPath $ProviderResultJsonPath -Raw | ConvertFrom-Json
  if ($null -ne $result.provider_name -and [string]$result.provider_name -ne $ProviderName) {
    Write-Blocked @("tts_provider_name_mismatch:$ProviderResultJsonPath") 'TTS result JSON provider_name must match POEM_VOICE_TTS_PROVIDER_NAME.'
  }
  if ($null -ne $result.provider_injection_trace -and [string]$result.provider_injection_trace -ne $ProviderInjectionTrace) {
    Write-Blocked @("tts_provider_trace_mismatch:$ProviderResultJsonPath") 'TTS result JSON provider_injection_trace must match POEM_VOICE_TTS_PROVIDER_INJECTION_TRACE.'
  }
  $audioSampleCount = [int64]$result.audio_sample_count
  if (-not [string]::IsNullOrWhiteSpace([string]$result.output_audio_path)) {
    if (-not [string]::IsNullOrWhiteSpace($OutputPath) -and [string]$result.output_audio_path -ne $OutputPath) {
      Write-Blocked @("tts_output_path_mismatch:$ProviderResultJsonPath") 'TTS result JSON output_audio_path must match POEM_VOICE_TTS_OUTPUT_AUDIO_PATH when both are supplied.'
    }
    $OutputPath = [string]$result.output_audio_path
  }
} else {
  if ([string]::IsNullOrWhiteSpace($Endpoint)) {
    Write-Blocked @('missing_env_any:POEM_VOICE_E2E_TTS_ENDPOINT|POEM_VOICE_TTS_ENDPOINT') 'No TTS endpoint or provider result JSON was provided.'
  }
  if ([string]::IsNullOrWhiteSpace($ApiKey)) {
    Write-Blocked @('missing_env_any:POEM_VOICE_E2E_TTS_API_KEY|POEM_VOICE_TTS_API_KEY') 'A real TTS provider credential is required.'
  }
  if ([string]::IsNullOrWhiteSpace($Text)) {
    Write-Blocked @('missing_env_any:POEM_VOICE_E2E_TTS_TEXT|POEM_VOICE_TTS_TEXT') 'TTS text is required.'
  }
  if ([string]::IsNullOrWhiteSpace($OutputPath)) {
    Write-Blocked @('missing_env_any:POEM_VOICE_E2E_TTS_OUTPUT_AUDIO_PATH|POEM_VOICE_TTS_OUTPUT_AUDIO_PATH') 'TTS output audio path is required.'
  }
  try {
    $body = @{ text = $Text } | ConvertTo-Json -Compress
    $response = Invoke-WebRequest -Method Post -Uri $Endpoint -Headers @{ Authorization = "Bearer $ApiKey" } -ContentType 'application/json' -Body $body
    $parent = Split-Path -Parent $OutputPath
    if (-not [string]::IsNullOrWhiteSpace($parent)) {
      New-Item -ItemType Directory -Force -Path $parent | Out-Null
    }
    $contentBytes = $response.Content
    if ($contentBytes -is [string]) {
      $contentBytes = [System.Text.Encoding]::UTF8.GetBytes($contentBytes)
    }
    [System.IO.File]::WriteAllBytes($OutputPath, [byte[]]$contentBytes)
  } catch {
    Write-Blocked @('tts_provider_request_failed') "TTS provider request or audio write failed: $($_.Exception.Message)"
  }
}

if (-not [string]::IsNullOrWhiteSpace($OutputPath) -and (Test-Path -LiteralPath $OutputPath -PathType Leaf)) {
  $item = Get-Item -LiteralPath $OutputPath
  if ($item.Length -gt 44) {
    $audioSampleCount = [Math]::Max($audioSampleCount, [int64](($item.Length - 44) / 2))
  } elseif ($item.Length -gt 0) {
    $audioSampleCount = [Math]::Max($audioSampleCount, [int64]$item.Length)
  }
}
if ($audioSampleCount -lt 1) {
  Write-Blocked @('empty_tts_audio') 'TTS provider did not produce non-empty audio samples.'
}

@{
  provider_name = $ProviderName
  provider_injection_trace = $ProviderInjectionTrace
  audio_sample_count = $audioSampleCount
  diagnostics = "provider_tts_observed provider=$ProviderName output=$OutputPath"
} | ConvertTo-Json -Compress -Depth 6
