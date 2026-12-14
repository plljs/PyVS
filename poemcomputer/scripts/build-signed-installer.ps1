[CmdletBinding()]
param(
    [string]$SigningKey = (Join-Path $env:USERPROFILE '.poem-release-keys\windows.key'),
    [switch]$SkipRuntimeBuild
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$ReleaseRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Gui = Join-Path $ReleaseRoot 'crates\poem-gui'
$Cli = Join-Path $Gui 'ui\node_modules\@tauri-apps\cli\tauri.js'
if (-not (Test-Path -LiteralPath $SigningKey -PathType Leaf)) { throw "Update signing key is missing: $SigningKey. Restore the original key; do not generate a replacement for an existing release." }
if (-not (Test-Path -LiteralPath $Cli -PathType Leaf)) { throw 'Install frontend dependencies first: npm --prefix crates/poem-gui/ui ci' }
$Config = Get-Content -LiteralPath (Join-Path $Gui 'tauri.conf.json') -Raw | ConvertFrom-Json
$GuiCargo = Get-Content -LiteralPath (Join-Path $Gui 'Cargo.toml') -Raw
$GuiVersion = [regex]::Match($GuiCargo, '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
if ($GuiVersion -ne $Config.version) { throw 'Cargo GUI version and tauri.conf.json version must match before signing.' }
$PublicFile = $SigningKey + '.pub'
if (-not (Test-Path -LiteralPath $PublicFile) -or (Get-Content -LiteralPath $PublicFile -Raw).Trim() -ne $Config.plugins.updater.pubkey) { throw 'Signing public key does not match the public key embedded in the application.' }
if (-not $SkipRuntimeBuild) {
    & (Join-Path $PSScriptRoot 'package-gui.ps1')
    if ($LASTEXITCODE -ne 0) { throw 'Release runtime packaging failed.' }
}
& powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'verify-release-runtime.ps1') -Directory (Join-Path $ReleaseRoot 'target\release')
if ($LASTEXITCODE -ne 0) { throw 'Release runtime receipt failed verification.' }
$PreviousKey = $env:TAURI_SIGNING_PRIVATE_KEY
$PreviousPassword = $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD
try {
    $env:TAURI_SIGNING_PRIVATE_KEY = $SigningKey
    if (-not $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD) { $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = '' }
    Push-Location $Gui
    try {
        # Bundle only: do not rebuild a different Cargo feature graph after runtime verification.
        & node $Cli bundle --bundles nsis --features custom-protocol --ci
        if ($LASTEXITCODE -ne 0) { throw 'Signed NSIS installer creation failed.' }
    } finally { Pop-Location }
} finally {
    $env:TAURI_SIGNING_PRIVATE_KEY = $PreviousKey
    $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = $PreviousPassword
}
$Artifacts = @(Get-ChildItem -LiteralPath (Join-Path $ReleaseRoot 'target\release\bundle\nsis') -Filter '*.exe')
if (-not $Artifacts.Count) { throw 'No signed NSIS installer was generated.' }
foreach ($Artifact in $Artifacts) {
    if (-not (Test-Path -LiteralPath ($Artifact.FullName + '.sig'))) { throw "Missing updater signature for $($Artifact.Name)" }
    $EncodedSignature = (Get-Content -LiteralPath ($Artifact.FullName + '.sig') -Raw).Trim()
    $DecodedSignature = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($EncodedSignature))
    if (-not $DecodedSignature.Contains("`tversion:$GuiVersion")) { throw 'Updater signature is missing its signed app version. Use Tauri CLI 2.12 or later.' }
    [pscustomobject]@{ File = $Artifact.FullName; Bytes = $Artifact.Length; SHA256 = (Get-FileHash -LiteralPath $Artifact.FullName -Algorithm SHA256).Hash; SignatureFile = $Artifact.FullName + '.sig' }
}
