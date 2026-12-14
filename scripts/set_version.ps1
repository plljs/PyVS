param(
    [Parameter(Mandatory = $true)][ValidateSet('show', 'android', 'windows', 'installer')][string]$Target,
    [string]$Version = '',
    [int]$VersionCode = 0
)
# ASCII-only on purpose (called from a GBK batch file).
$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
$Utf8 = New-Object System.Text.UTF8Encoding($false)

$Files = @{
    AndroidGradle   = Join-Path $Root 'poemandroid\app\build.gradle.kts'
    WinCargo        = Join-Path $Root 'poemcomputer\crates\poem-gui\Cargo.toml'
    WinTauri        = Join-Path $Root 'poemcomputer\crates\poem-gui\tauri.conf.json'
    InstPackage     = Join-Path $Root 'poemPCinstall\package.json'
    InstTauri       = Join-Path $Root 'poemPCinstall\src-tauri\tauri.conf.json'
    InstCargo       = Join-Path $Root 'poemPCinstall\src-tauri\Cargo.toml'
    # Single source of truth for the poemcomputer workspace version.
    WsCargo         = Join-Path $Root 'poemcomputer\Cargo.toml'
}

function Read-Text($p) { [IO.File]::ReadAllText($p, $Utf8) }
function Write-Text($p, $t) { [IO.File]::WriteAllText($p, $t, $Utf8) }

# Replace the first match of $pattern (group 1 = prefix, group 2 = value, group 3 = suffix).
function Set-First($path, $pattern, $value) {
    $text = Read-Text $path
    $re = [regex]::new($pattern, 'Multiline')
    $m = $re.Match($text)
    if (-not $m.Success) { throw "Pattern not found in $path" }
    $new = $text.Substring(0, $m.Index) + $m.Groups[1].Value + $value + $m.Groups[3].Value + $text.Substring($m.Index + $m.Length)
    Write-Text $path $new
}

function Get-First($path, $pattern) {
    $m = [regex]::Match((Read-Text $path), $pattern, 'Multiline')
    if ($m.Success) { $m.Groups[2].Value } else { '?' }
}

$PatGradleName = '^(\s*versionName\s*=\s*")([^"]*)(")'
$PatGradleCode = '^(\s*versionCode\s*=\s*)(\d+)()'
$PatToml       = '^(version\s*=\s*")([^"]*)(")'
$PatJson       = '^(\s*"version"\s*:\s*")([^"]*)(")'
# Matches only the version inside the [workspace.package] table of poemcomputer/Cargo.toml.
$PatWorkspace  = '(\[workspace\.package\][\s\S]*?^version\s*=\s*")([^"]*)(")'

if ($Target -eq 'show') {
    Write-Host ("  Android      : versionName {0}, versionCode {1}" -f (Get-First $Files.AndroidGradle $PatGradleName), (Get-First $Files.AndroidGradle $PatGradleCode))
    Write-Host ("  Windows      : {0}  (poem-gui Cargo.toml / tauri.conf.json: {1})" -f (Get-First $Files.WinCargo $PatToml), (Get-First $Files.WinTauri $PatJson))
    Write-Host ("  PoemAI-Setup : {0}" -f (Get-First $Files.InstTauri $PatJson))
    Write-Host ("  Workspace    : {0}  (poemcomputer/Cargo.toml [workspace.package])" -f (Get-First $Files.WsCargo $PatWorkspace))
    exit 0
}

if ($Version -notmatch '^\d+\.\d+\.\d+([-+][0-9A-Za-z.\-]+)?$') {
    Write-Host "Invalid version '$Version'. Expected format: MAJOR.MINOR.PATCH (e.g. 1.2.3)" -ForegroundColor Red
    exit 1
}

switch ($Target) {
    'android' {
        if ($VersionCode -le 0) {
            $VersionCode = [int](Get-First $Files.AndroidGradle $PatGradleCode) + 1
        }
        Set-First $Files.AndroidGradle $PatGradleName $Version
        Set-First $Files.AndroidGradle $PatGradleCode ([string]$VersionCode)
        Write-Host "Android set to $Version (versionCode $VersionCode)"
    }
    'windows' {
        Set-First $Files.WinCargo $PatToml $Version
        Set-First $Files.WinTauri $PatJson $Version
        Set-First $Files.WsCargo $PatWorkspace $Version
        Write-Host "Windows (PoemAI) and poemcomputer workspace set to $Version"
    }
    'installer' {
        Set-First $Files.InstPackage $PatJson $Version
        Set-First $Files.InstTauri $PatJson $Version
        Set-First $Files.InstCargo $PatToml $Version
        Write-Host "PoemAI-Setup.exe set to $Version"
    }
}
