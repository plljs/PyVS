param(
    [Parameter(Mandatory = $true)][string]$PoemRepo,
    [string]$HostVersion = '1.1.0',
    [string]$Out = ''
)

$ErrorActionPreference = 'Stop'
$PluginRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoRoot = Split-Path -Parent $PluginRoot
$SourceSkills = Join-Path $RepoRoot 'Skill'
$RuntimeSource = Join-Path $PluginRoot 'runtime'
if (-not $Out) { $Out = Join-Path $PluginRoot 'dist' }

if (-not (Test-Path -LiteralPath (Join-Path $PoemRepo 'crates\poem-plugins\examples\package_pvix.rs'))) {
    throw "PoemRepo must point to the WindowsPoem source checkout: $PoemRepo"
}
if (-not (Test-Path -LiteralPath $SourceSkills)) { throw "Skills source directory not found: $SourceSkills" }
if (-not (Test-Path -LiteralPath (Join-Path $RuntimeSource 'uv.exe'))) { throw 'Bundled uv.exe is missing from PoemPlugin/runtime.' }
if (-not (Test-Path -LiteralPath (Join-Path $RuntimeSource 'uv.lock'))) { throw 'Pinned runtime uv.lock is missing.' }

$Manifest = Get-Content -Raw -Encoding UTF8 (Join-Path $PluginRoot 'plugin.json') | ConvertFrom-Json
$Version = $Manifest.version
# Use a short path because some bundled CST demo assets have deeply nested names.
$Stage = Join-Path ([IO.Path]::GetPathRoot($RepoRoot)) ("caehub-" + [guid]::NewGuid().ToString('N'))
$StagedSkills = Join-Path $Stage 'skills'
New-Item -ItemType Directory -Path $StagedSkills -Force | Out-Null

try {
    Copy-Item -LiteralPath (Join-Path $PluginRoot 'plugin.json') -Destination $Stage
    Copy-Item -LiteralPath (Join-Path $PluginRoot 'mcp') -Destination $Stage -Recurse
    Copy-Item -LiteralPath $RuntimeSource -Destination (Join-Path $Stage 'runtime') -Recurse
    Copy-Item -LiteralPath (Join-Path $PluginRoot 'install-mechanical-act.ps1') -Destination $Stage
    Copy-Item -LiteralPath (Join-Path $RepoRoot 'LICENSE') -Destination $Stage
    Copy-Item -LiteralPath (Join-Path $PluginRoot 'THIRD_PARTY_NOTICES.md') -Destination $Stage

    # Keep the complete project source and its reference resources inside the plugin.
    # Exclude only the plugin build output itself and machine-local/generated caches.
    $BundleRoot = Join-Path $Stage 'hub'
    New-Item -ItemType Directory -Path $BundleRoot -Force | Out-Null
    $ExcludedRoots = @('.git', '.worktrees', 'node_modules', '.venv', '.venv-pyaedt', '.venv-pyaedt-codex', '__pycache__', 'dist', 'dist-verify', 'build', '.pytest_cache', '.mypy_cache', '.ruff_cache')
    foreach ($Entry in Get-ChildItem -LiteralPath $RepoRoot -Force) {
        if ($ExcludedRoots -contains $Entry.Name) { continue }
        Copy-Item -LiteralPath $Entry.FullName -Destination (Join-Path $BundleRoot $Entry.Name) -Recurse -Force
    }
    $BundledPluginOutput = Join-Path $BundleRoot 'PoemPlugin\dist'
    if (Test-Path -LiteralPath $BundledPluginOutput) {
        Remove-Item -LiteralPath $BundledPluginOutput -Recurse -Force
    }
    Get-ChildItem -LiteralPath $BundleRoot -Directory -Filter 'node_modules' -Recurse -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force
    Get-ChildItem -LiteralPath $BundleRoot -Directory -Filter '__pycache__' -Recurse -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force
    foreach ($CacheName in @('.pytest_cache', '.mypy_cache', '.ruff_cache')) {
        Get-ChildItem -LiteralPath $BundleRoot -Directory -Filter $CacheName -Recurse -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force
    }
    Get-ChildItem -LiteralPath $BundleRoot -Directory -Filter '.venv*' -Recurse -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force
    Get-ChildItem -LiteralPath $BundleRoot -Directory -Filter 'dist-*' -Recurse -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force
    Get-ChildItem -LiteralPath $BundleRoot -Filter '*.pyc' -File -Recurse -ErrorAction SilentlyContinue | Remove-Item -Force

    Get-ChildItem -LiteralPath (Join-Path $Stage 'runtime') -Directory -Filter '__pycache__' -Recurse | Remove-Item -Recurse -Force
    Get-ChildItem -LiteralPath (Join-Path $Stage 'runtime') -Filter '*.pyc' -File -Recurse | Remove-Item -Force
    # A developer's local runtime venv is generated state, not a portable dependency bundle.
    # The bundled uv and lockfile recreate the isolated environment on first launch.
    Get-ChildItem -LiteralPath (Join-Path $Stage 'runtime') -Directory -Filter '.venv*' -Recurse | Remove-Item -Recurse -Force
    Copy-Item -LiteralPath (Join-Path $PluginRoot 'skills\ansys') -Destination $StagedSkills -Recurse
    Copy-Item -LiteralPath (Join-Path $PluginRoot 'skills\cae-initializer') -Destination $StagedSkills -Recurse

    $SkillFiles = Get-ChildItem -LiteralPath $SourceSkills -Filter 'SKILL.md' -File -Recurse | Sort-Object FullName
    $Seen = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($SkillFile in $SkillFiles) {
        $SourceDir = $SkillFile.Directory.FullName
        $Text = Get-Content -Raw -Encoding UTF8 $SkillFile.FullName
        $Match = [regex]::Match($Text, '(?m)^name:\s*([^\r\n#]+)\s*$')
        if (-not $Match.Success) { throw "Missing skill name in $($SkillFile.FullName)" }
        $Name = $Match.Groups[1].Value.Trim().Trim('"', "'")
        if ($Name -notmatch '^[a-z0-9][a-z0-9-]*$') { throw "Unsupported skill name '$Name' in $($SkillFile.FullName)" }
        if (-not $Seen.Add($Name)) { throw "Duplicate skill name '$Name' in source tree" }
        Copy-Item -LiteralPath $SourceDir -Destination (Join-Path $StagedSkills $Name) -Recurse
    }

    $StagedManifest = Get-Content -Raw -Encoding UTF8 (Join-Path $Stage 'plugin.json') | ConvertFrom-Json
    $SkillPaths = [System.Collections.Generic.List[string]]::new()
    $SkillPaths.Add('./skills/ansys')
    $SkillPaths.Add('./skills/cae-initializer')
    foreach ($Name in $Seen) { $SkillPaths.Add("./skills/$Name") }
    $StagedManifest.extensions.'com.poem'.skills = @($SkillPaths)
    $StagedManifest.description = "CAE Agent Hub for WindowsPoem: full CAE-Agent-Hub source and resources, three bundled ANSYS MCP adapters, and all $($Seen.Count + 2) packaged CAE skills."
    $StagedManifest | ConvertTo-Json -Depth 32 | Set-Content -Encoding UTF8 (Join-Path $Stage 'plugin.json')

    New-Item -ItemType Directory -Path $Out -Force | Out-Null
    $Pvix = Join-Path $Out "cae-agent-hub-$Version.pvix"
    if (Test-Path -LiteralPath $Pvix) { throw "Package already exists; remove it or choose another output directory: $Pvix" }
    Push-Location $PoemRepo
    try {
        cargo run -q -p poem-plugins --example package_pvix -- $Stage $Pvix $HostVersion
        if ($LASTEXITCODE -ne 0) { throw 'WindowsPoem package_pvix failed' }
    } finally {
        Pop-Location
    }

    Write-Host "[cae-agent-hub] packaged $($Seen.Count + 2) CAE skills: $Pvix"
} finally {
    Remove-Item -LiteralPath $Stage -Recurse -Force -ErrorAction SilentlyContinue
}
