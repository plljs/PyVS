param(
    [string]$OutputPath = "target\release-signed-publish-final-gate.preflight.json"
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
        $Blockers.Add("missing_env:$Name")
    } elseif (-not (Test-Path -LiteralPath $value)) {
        $Blockers.Add("missing_file:$Name=$value")
    }
}

function Add-IfPlaceholder {
    param([System.Collections.Generic.List[string]]$Blockers, [string]$Name)
    $value = [Environment]::GetEnvironmentVariable($Name)
    if (-not [string]::IsNullOrWhiteSpace($value)) {
        $lower = $value.Trim().ToLowerInvariant()
        if ($lower.StartsWith("fill-") -or $lower.Contains("fill-real") -or $lower.Contains("template:true")) {
            $Blockers.Add("placeholder_env:$Name")
        }
    }
}

function Add-IfInvalidBool {
    param([System.Collections.Generic.List[string]]$Blockers, [string]$Name)
    $value = [Environment]::GetEnvironmentVariable($Name)
    if (-not [string]::IsNullOrWhiteSpace($value)) {
        $lower = $value.Trim().ToLowerInvariant()
        if (@("true", "1", "yes", "ok", "false", "0", "no", "blocked") -notcontains $lower) {
            $Blockers.Add("invalid_bool_env:$Name=$value")
        }
    }
}

function Add-IfInvalidSha256 {
    param([System.Collections.Generic.List[string]]$Blockers, [string]$Name)
    $value = [Environment]::GetEnvironmentVariable($Name)
    if (-not [string]::IsNullOrWhiteSpace($value) -and $value -notmatch '^[0-9a-fA-F]{64}$') {
        $Blockers.Add("invalid_sha256_env:$Name")
        return
    }
    if (-not [string]::IsNullOrWhiteSpace($value)) {
        $first = $value[0]
        $allSame = $true
        foreach ($ch in $value.ToCharArray()) {
            if ($ch -ne $first) {
                $allSame = $false
                break
            }
        }
        if ($allSame) {
            $Blockers.Add("placeholder_sha256_env:$Name")
        }
    }
}

function Add-IfNonExternalUrl {
    param(
        [System.Collections.Generic.List[string]]$Blockers,
        [string]$Name,
        [string]$Value
    )
    if ([string]::IsNullOrWhiteSpace($Value)) {
        return
    }
    $lower = $Value.Trim().ToLowerInvariant()
    if ($lower.Contains("example.invalid") -or $lower.Contains("localhost") -or $lower.Contains("127.0.0.1") -or $lower.Contains("file://")) {
        $Blockers.Add("non_external_url:${Name}")
    }
}

function Test-ReleasePlatformReport {
    param(
        [System.Collections.Generic.List[string]]$Blockers,
        [string]$EnvName,
        [string]$ExpectedTarget
    )

    $path = [Environment]::GetEnvironmentVariable($EnvName)
    if ([string]::IsNullOrWhiteSpace($path) -or -not (Test-Path -LiteralPath $path -PathType Leaf)) {
        return
    }

    try {
        $raw = Get-Content -LiteralPath $path -Raw
        $json = $raw | ConvertFrom-Json
    } catch {
        $Blockers.Add("invalid_report_json:${EnvName}=${path}:$($_.Exception.Message)")
        return
    }

    if ($json.template -eq $true) {
        $Blockers.Add("template_report:$EnvName=$path")
    }
    if ($json.blocked -eq $true -or $json.marker -eq "publish=blocked") {
        $Blockers.Add("blocked_report:$EnvName=$path")
    }
    if ($json.target -ne $ExpectedTarget) {
        $Blockers.Add("target_slot_mismatch:$EnvName expected=$ExpectedTarget actual=$($json.target)")
    }

    foreach ($field in @("name", "sha256", "signature", "signature_verifier", "manifest_sha256", "download_url", "install_smoke")) {
        $value = $json.$field
        if ([string]::IsNullOrWhiteSpace([string]$value)) {
            $Blockers.Add("report_missing_field:${EnvName}:${field}")
            continue
        }
        $lower = ([string]$value).Trim().ToLowerInvariant()
        if ($lower.StartsWith("fill-") -or $lower.Contains("fill-real") -or $lower.Contains("template:true")) {
            $Blockers.Add("report_placeholder_field:${EnvName}:${field}")
        }
    }

    foreach ($field in @("sha256", "manifest_sha256")) {
        $value = [string]$json.$field
        if (-not [string]::IsNullOrWhiteSpace($value) -and $value -notmatch '^[0-9a-fA-F]{64}$') {
            $Blockers.Add("report_invalid_sha256:${EnvName}:${field}")
            continue
        }
        if (-not [string]::IsNullOrWhiteSpace($value)) {
            $first = $value[0]
            $allSame = $true
            foreach ($ch in $value.ToCharArray()) {
                if ($ch -ne $first) {
                    $allSame = $false
                    break
                }
            }
            if ($allSame) {
                $Blockers.Add("report_placeholder_sha256:${EnvName}:${field}")
            }
        }
    }

    Add-IfNonExternalUrl $Blockers "${EnvName}:download_url" ([string]$json.download_url)

    $verifier = ([string]$json.signature_verifier).ToLowerInvariant()
    $requiredVerifier = switch ($ExpectedTarget) {
        "windows" { "signtool" }
        "macos" { "codesign" }
        "linux" { "gpg" }
        default { "" }
    }
    if (-not [string]::IsNullOrWhiteSpace($requiredVerifier) -and -not $verifier.Contains($requiredVerifier)) {
        $Blockers.Add("report_signature_verifier_mismatch:${EnvName}:expected=$requiredVerifier")
    }

    foreach ($field in @("signatures_verified", "manifest_verified", "checksums_verified", "upload_verified", "publish_verified", "install_smoke_passed")) {
        if ($null -eq $json.$field) {
            $Blockers.Add("report_missing_gate:${EnvName}:${field}")
        } elseif ($json.$field -ne $true) {
            $Blockers.Add("report_gate_false:${EnvName}:${field}")
        }
    }

    if (-not $json.diagnostics -or $json.diagnostics.Count -eq 0) {
        $Blockers.Add("report_missing_diagnostics:$EnvName")
    }
}

$blockers = [System.Collections.Generic.List[string]]::new()

@(
    "POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH",
    "POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH_EVIDENCE_JSON",
    "POEM_RELEASE_EVIDENCE_RUNNER",
    "POEM_RELEASE_EVIDENCE_RUNNER_VERSION",
    "POEM_RELEASE_VERSION",
    "POEM_RELEASE_COMMIT_SHA",
    "POEM_RELEASE_ARTIFACT_MANIFEST_SHA256",
    "POEM_RELEASE_ARTIFACT_MANIFEST_PATH",
    "POEM_RELEASE_PUBLISH_CHANNEL",
    "POEM_RELEASE_PUBLISH_DESTINATION",
    "POEM_RELEASE_ROLLBACK_METADATA_VERIFIED",
    "POEM_RELEASE_CHANGELOG_VERIFIED"
) | ForEach-Object { Add-IfMissing $blockers $_ }

@(
    "POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH",
    "POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH_EVIDENCE_JSON",
    "POEM_RELEASE_EVIDENCE_RUNNER",
    "POEM_RELEASE_EVIDENCE_RUNNER_VERSION",
    "POEM_RELEASE_VERSION",
    "POEM_RELEASE_COMMIT_SHA",
    "POEM_RELEASE_ARTIFACT_MANIFEST_SHA256",
    "POEM_RELEASE_ARTIFACT_MANIFEST_PATH",
    "POEM_RELEASE_PUBLISH_CHANNEL",
    "POEM_RELEASE_PUBLISH_DESTINATION"
) | ForEach-Object { Add-IfPlaceholder $blockers $_ }

Add-IfInvalidSha256 $blockers "POEM_RELEASE_ARTIFACT_MANIFEST_SHA256"
Add-IfInvalidBool $blockers "POEM_RELEASE_ROLLBACK_METADATA_VERIFIED"
Add-IfInvalidBool $blockers "POEM_RELEASE_CHANGELOG_VERIFIED"
Add-IfNonExternalUrl $blockers "POEM_RELEASE_ARTIFACT_MANIFEST_PATH" $env:POEM_RELEASE_ARTIFACT_MANIFEST_PATH
Add-IfNonExternalUrl $blockers "POEM_RELEASE_PUBLISH_DESTINATION" $env:POEM_RELEASE_PUBLISH_DESTINATION

@(
    "POEM_RELEASE_WINDOWS_REPORT_JSON",
    "POEM_RELEASE_MACOS_REPORT_JSON",
    "POEM_RELEASE_LINUX_REPORT_JSON"
) | ForEach-Object { Add-IfMissingFile $blockers $_ }

Test-ReleasePlatformReport $blockers "POEM_RELEASE_WINDOWS_REPORT_JSON" "windows"
Test-ReleasePlatformReport $blockers "POEM_RELEASE_MACOS_REPORT_JSON" "macos"
Test-ReleasePlatformReport $blockers "POEM_RELEASE_LINUX_REPORT_JSON" "linux"

$ready = $blockers.Count -eq 0
$report = [ordered]@{
    scenario = "release_cross_platform_signed_publish"
    final_gate = "POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH"
    ready = $ready
    blocked = -not $ready
    blockers = @($blockers)
    summary = [ordered]@{
        blocker_count = $blockers.Count
        platform_report_slots_checked = 3
        env_sha256_checked = "POEM_RELEASE_ARTIFACT_MANIFEST_SHA256"
        bool_env_checked = @(
            "POEM_RELEASE_ROLLBACK_METADATA_VERIFIED",
            "POEM_RELEASE_CHANGELOG_VERIFIED"
        )
    }
    wrapper_command = $env:POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH
    evidence_json = $env:POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH_EVIDENCE_JSON
    verifier = "cargo run -p xtask -- external-migration-verify-evidence release_cross_platform_signed_publish <evidence.json>"
    required_platform_reports = @(
        "POEM_RELEASE_WINDOWS_REPORT_JSON",
        "POEM_RELEASE_MACOS_REPORT_JSON",
        "POEM_RELEASE_LINUX_REPORT_JSON"
    )
    forbidden_substitutes = @(
        "single-platform report used as cross-platform evidence",
        "unsigned artifact",
        "template:true release evidence",
        "local build-only artifact without publish/download/install smoke"
    )
}

$dir = Split-Path -Parent $OutputPath
if (-not [string]::IsNullOrWhiteSpace($dir)) {
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
}
$report | ConvertTo-Json -Depth 6 | Set-Content -Path $OutputPath -Encoding UTF8

if ($ready) {
    Write-Output "release_final_gate_preflight=ok report=$OutputPath"
    exit 0
}

Write-Error "release_final_gate_preflight=blocked report=$OutputPath"
exit 1
