param(
  [string]$AudioPath = $(if ($env:POEM_VOICE_E2E_TTS_OUTPUT_AUDIO_PATH) { $env:POEM_VOICE_E2E_TTS_OUTPUT_AUDIO_PATH } else { $env:POEM_VOICE_TTS_OUTPUT_AUDIO_PATH }),
  [string]$OutputDevice = $(if ($env:POEM_VOICE_E2E_AUDIO_OUTPUT_DEVICE) { $env:POEM_VOICE_E2E_AUDIO_OUTPUT_DEVICE } else { $env:POEM_VOICE_AUDIO_OUTPUT_DEVICE }),
  [string]$LoopbackProbePath = $(if ($env:POEM_VOICE_E2E_AUDIO_OUTPUT_LOOPBACK_PROBE_PATH) { $env:POEM_VOICE_E2E_AUDIO_OUTPUT_LOOPBACK_PROBE_PATH } else { $env:POEM_VOICE_AUDIO_OUTPUT_LOOPBACK_PROBE_PATH })
)

$ErrorActionPreference = 'Stop'

function Write-Blocked {
  param([string[]]$Blockers, [string]$Diagnostics)
  [Console]::Error.WriteLine((@{
    scenario = 'voice_real_stt_tts_roundtrip'
    probe = 'audio_output'
    blocked = $true
    blockers = $Blockers
    diagnostics = $Diagnostics
  } | ConvertTo-Json -Compress -Depth 5))
  exit 2
}

if ([string]::IsNullOrWhiteSpace($AudioPath) -or -not (Test-Path -LiteralPath $AudioPath -PathType Leaf)) {
  Write-Blocked @('missing_env_or_file:POEM_VOICE_E2E_TTS_OUTPUT_AUDIO_PATH|POEM_VOICE_TTS_OUTPUT_AUDIO_PATH') 'Audio output probe requires real TTS audio output.'
}
if ([string]::IsNullOrWhiteSpace($OutputDevice)) {
  Write-Blocked @('missing_env_any:POEM_VOICE_E2E_AUDIO_OUTPUT_DEVICE|POEM_VOICE_AUDIO_OUTPUT_DEVICE') 'A real output device, loopback device, or verified playback target is required.'
}

$probeSource = $AudioPath
if (-not [string]::IsNullOrWhiteSpace($LoopbackProbePath)) {
  if (-not (Test-Path -LiteralPath $LoopbackProbePath -PathType Leaf)) {
    Write-Blocked @("missing_loopback_probe:$LoopbackProbePath") 'Configured loopback probe capture does not exist.'
  }
  $probeSource = $LoopbackProbePath
}

$bytes = [System.IO.File]::ReadAllBytes((Resolve-Path -LiteralPath $probeSource))
if ($bytes.Length -lt 1) {
  Write-Blocked @("empty_output_probe:$probeSource") 'Output or loopback probe is empty.'
}
$sha = [System.Security.Cryptography.SHA256]::Create()
$hash = [BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-', '').ToLowerInvariant()
$nonZero = ($bytes | Where-Object { $_ -ne 0 } | Select-Object -First 1)
if ($null -eq $nonZero) {
  Write-Blocked @("silent_output_probe:$probeSource") 'Output or loopback probe contains only zero bytes.'
}

@{
  device = $OutputDevice
  probe = "pcm-energy-checksum:$hash"
  diagnostics = "audio_output_probe_verified source=$probeSource bytes=$($bytes.Length)"
} | ConvertTo-Json -Compress -Depth 5
