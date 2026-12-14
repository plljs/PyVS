param(
    [Parameter(Mandatory = $true)]
    [string]$TsCommand,
    [Parameter(Mandatory = $true)]
    [string]$RustCommand,
    [string]$WorkingDirectory = (Get-Location).Path,
    [string]$OutputJson
)

$ErrorActionPreference = 'Stop'

function Invoke-PromptCommand([string]$Command, [string]$Label) {
    $output = & powershell.exe -NoProfile -Command $Command 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw "$Label prompt exporter failed with exit code $LASTEXITCODE`n$($output -join "`n")"
    }
    $text = ($output -join "`n").Trim()
    if ([string]::IsNullOrWhiteSpace($text)) {
        throw "$Label prompt exporter returned empty output"
    }
    return $text -replace "`r`n", "`n"
}

function Get-SectionDigests([string]$Prompt) {
    $sections = [System.Collections.Generic.List[object]]::new()
    $title = '__preamble__'
    $body = [System.Collections.Generic.List[string]]::new()
    foreach ($line in ($Prompt -split "`n")) {
        if ($line -match '^#\s+(.+?)\s*$') {
            if ($body.Count -gt 0 -or $title -ne '__preamble__') {
                $normalized = (($body -join "`n").Trim() -replace "[ `t]+(?=`n|$)", '')
                $bytes = [System.Text.Encoding]::UTF8.GetBytes($normalized)
                $hash = [System.Convert]::ToHexString([System.Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant()
                $sections.Add([ordered]@{ title = $title; sha256 = $hash; byteLength = $bytes.Length })
            }
            $title = $Matches[1].Trim()
            $body = [System.Collections.Generic.List[string]]::new()
        } else {
            $body.Add($line)
        }
    }
    $normalized = (($body -join "`n").Trim() -replace "[ `t]+(?=`n|$)", '')
    if ($normalized.Length -gt 0 -or $title -ne '__preamble__') {
        $bytes = [System.Text.Encoding]::UTF8.GetBytes($normalized)
        $hash = [System.Convert]::ToHexString([System.Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant()
        $sections.Add([ordered]@{ title = $title; sha256 = $hash; byteLength = $bytes.Length })
    }
    return $sections
}

Push-Location $WorkingDirectory
try {
    $tsSections = @(Get-SectionDigests (Invoke-PromptCommand $TsCommand 'TS'))
    $rustSections = @(Get-SectionDigests (Invoke-PromptCommand $RustCommand 'Rust'))
} finally {
    Pop-Location
}

$max = [Math]::Max($tsSections.Count, $rustSections.Count)
$differences = [System.Collections.Generic.List[object]]::new()
for ($index = 0; $index -lt $max; $index++) {
    $ts = if ($index -lt $tsSections.Count) { $tsSections[$index] } else { $null }
    $rust = if ($index -lt $rustSections.Count) { $rustSections[$index] } else { $null }
    if ($null -eq $ts -or $null -eq $rust -or $ts.title -ne $rust.title -or $ts.sha256 -ne $rust.sha256) {
        $differences.Add([ordered]@{ index = $index; ts = $ts; rust = $rust })
    }
}

$result = [ordered]@{
    matched = $differences.Count -eq 0
    tsSections = $tsSections
    rustSections = $rustSections
    differences = $differences
}
$json = $result | ConvertTo-Json -Depth 8
if ($OutputJson) {
    $parent = Split-Path -Parent $OutputJson
    if ($parent) { New-Item -ItemType Directory -Force -Path $parent | Out-Null }
    [System.IO.File]::WriteAllText($OutputJson, $json, [System.Text.UTF8Encoding]::new($false))
}
$json
if (-not $result.matched) {
    throw "TS/Rust system prompt section parity mismatch ($($differences.Count) difference(s))"
}
