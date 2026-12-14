param(
  [string]$SamplePath = $(if ($env:POEM_VOICE_E2E_AUDIO_INPUT_SAMPLE_PATH) { $env:POEM_VOICE_E2E_AUDIO_INPUT_SAMPLE_PATH } else { $env:POEM_VOICE_AUDIO_INPUT_SAMPLE_PATH }),
  [string]$DeviceName = $(if ($env:POEM_VOICE_E2E_AUDIO_INPUT_DEVICE) { $env:POEM_VOICE_E2E_AUDIO_INPUT_DEVICE } else { $env:POEM_VOICE_AUDIO_INPUT_DEVICE })
)

$ErrorActionPreference = 'Stop'

function Write-Blocked {
  param([string[]]$Blockers, [string]$Diagnostics)
  [Console]::Error.WriteLine((@{
    scenario = 'voice_real_stt_tts_roundtrip'
    probe = 'audio_input'
    blocked = $true
    blockers = $Blockers
    diagnostics = $Diagnostics
  } | ConvertTo-Json -Compress -Depth 5))
  exit 2
}

if ([string]::IsNullOrWhiteSpace($SamplePath)) {
  Write-Blocked @('missing_env_any:POEM_VOICE_E2E_AUDIO_INPUT_SAMPLE_PATH|POEM_VOICE_AUDIO_INPUT_SAMPLE_PATH') 'A real captured microphone PCM/WAV sample path is required.'
}
if (-not (Test-Path -LiteralPath $SamplePath -PathType Leaf)) {
  Write-Blocked @("missing_file:$SamplePath") 'The configured audio input sample does not exist.'
}

$item = Get-Item -LiteralPath $SamplePath
if ($item.Length -le 0) {
  Write-Blocked @("empty_audio_sample:$SamplePath") 'The configured audio sample is empty.'
}

$sampleCount = 0
if ($SamplePath -match '\.wav$') {
  if ($item.Length -le 44) {
    Write-Blocked @("invalid_wav:$SamplePath") 'WAV sample is too small to contain PCM data.'
  }
  $sampleCount = [Math]::Max(1, [int64](($item.Length - 44) / 2))
} else {
  $sampleCount = [Math]::Max(1, [int64]($item.Length / 2))
}

if ([string]::IsNullOrWhiteSpace($DeviceName)) {
  $DeviceName = "real-audio-sample:$SamplePath"
}

@{
  device = $DeviceName
  sample_count = $sampleCount
  diagnostics = "captured_or_supplied_real_audio_sample path=$SamplePath bytes=$($item.Length)"
} | ConvertTo-Json -Compress -Depth 5
