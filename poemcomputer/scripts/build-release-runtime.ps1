[CmdletBinding()]
param([switch]$IncludeSdk, [switch]$Offline, [switch]$PlanOnly, [ValidatePattern('^[a-fA-F0-9]{32}$')][string]$BuildId, [switch]$UseCurrentSourceTree)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
# All Rust DLL consumers must resolve features in the same Cargo build graph.
# Never follow this with a separate Tauri/Cargo build before staging the files.
# The CLI and GUI are both large thin-LTO binaries. Two concurrent Cargo jobs
# use the available memory much better than a fully serialized build while
# avoiding the high peak from Cargo's CPU-count-based default. Allow machines
# with different memory budgets to override the conservative default.
$CargoJobs = 2
if (-not [string]::IsNullOrWhiteSpace($env:POEMAI_RELEASE_BUILD_JOBS)) {
    $ParsedCargoJobs = 0
    if (-not [int]::TryParse($env:POEMAI_RELEASE_BUILD_JOBS, [ref]$ParsedCargoJobs) -or $ParsedCargoJobs -lt 1 -or $ParsedCargoJobs -gt 8) {
        throw 'POEMAI_RELEASE_BUILD_JOBS must be an integer from 1 to 8.'
    }
    $CargoJobs = $ParsedCargoJobs
}
$CargoArguments = @('build', '--jobs', "$CargoJobs", '--release', '--locked', '-p', 'poem-cli', '-p', 'poem-gui', '--lib', '--bins')
$Features = @('poem-gui/custom-protocol')
if ($IncludeSdk) {
    $CargoArguments += @('-p', 'poem-app-server', '-p', 'poem-agent-bridge', '-p', 'poem-plugins')
    $Features += @('poem-app-server/standalone-services', 'poem-agent-bridge/standalone-services')
}
$CargoArguments += @('--features', ($Features -join ','))
if ($Offline) { $CargoArguments += '--offline' }
if ($PlanOnly) { $CargoArguments -join ' '; return }
. (Join-Path $PSScriptRoot 'build-source-inputs.ps1')
if (-not $UseCurrentSourceTree) {
    if (-not $BuildId) { $BuildId = [Guid]::NewGuid().ToString('N') }
    $Snapshot = Join-Path $Root ('artifacts/release-source-' + $BuildId.ToLowerInvariant())
    $FrozenRoot = New-BuildSourceSnapshot -Root $Root -Destination $Snapshot
    $Cache = Join-Path $Root 'target'
    New-Item -ItemType Directory -Path $Cache -Force | Out-Null
    $Dependencies = Join-Path $Root 'crates/poem-gui/ui/node_modules'
    if (-not (Test-Path -LiteralPath $Dependencies -PathType Container)) { throw 'Install frontend dependencies before building the release runtime.' }
    # Only caches are shared; source files and generated frontend assets are isolated.
    # Keep these junctions for incremental compilation; never recursively delete them.
    New-Item -ItemType Junction -Path (Join-Path $FrozenRoot 'target') -Target $Cache | Out-Null
    New-Item -ItemType Junction -Path (Join-Path $FrozenRoot 'crates/poem-gui/ui/node_modules') -Target $Dependencies | Out-Null
    Write-Host "[PoemAI] Building verified source snapshot: $FrozenRoot"
    & (Join-Path $FrozenRoot 'scripts/build-release-runtime.ps1') -UseCurrentSourceTree -IncludeSdk:$IncludeSdk -Offline:$Offline -BuildId $BuildId
    return
}
function Get-InputSnapshot {
    $Paths = @(Get-BuildSourcePaths -Root $Root)
    @($Paths | Sort-Object -Unique | ForEach-Object { [ordered]@{path=$_;sha256=(Get-FileHash -LiteralPath (Join-Path $Root $_) -Algorithm SHA256).Hash} }) | ConvertTo-Json -Depth 4 -Compress
}
$PreviousBuildId = [Environment]::GetEnvironmentVariable('POEM_RUNTIME_BUILD_ID')
Push-Location $Root
try {
    . (Join-Path $PSScriptRoot 'gui-resource-layout.ps1')
    Assert-NoBundledExtensions (Join-Path $Root 'crates/poem-gui/resources')
    Assert-GuiLanguageResources (Join-Path $Root 'crates/poem-gui')
    & node (Join-Path $PSScriptRoot 'generate-plugin-sdk-contract.cjs') --check
    if ($LASTEXITCODE -ne 0) { throw 'Plugin SDK contract differs from native method registration. Regenerate it before building.' }
    $env:POEM_RUNTIME_BUILD_ID = if ($BuildId) { $BuildId.ToLowerInvariant() } else { [Guid]::NewGuid().ToString('N') }
    $SourceBefore = Get-InputSnapshot
    New-Item -ItemType Directory -Force -Path (Join-Path $Root 'target/release') | Out-Null
    [IO.File]::WriteAllText((Join-Path $Root 'target/release/release-source-before.json'), $SourceBefore, [Text.UTF8Encoding]::new($false))
    & npm --prefix crates/poem-gui/ui run build
    if ($LASTEXITCODE -ne 0) { throw 'Frontend build failed.' }
    & cargo @CargoArguments
    if ($LASTEXITCODE -ne 0) { throw "Unified release build failed with exit code $LASTEXITCODE" }
    $ReleaseDirectory = Join-Path $Root 'target\release'
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'verify-release-runtime.ps1') -Directory $ReleaseDirectory
    if ($LASTEXITCODE -ne 0) { throw 'Unified release artifacts failed the Windows loader check.' }
    $Hashes = [ordered]@{}
    foreach ($Name in @('poem-cli-app.exe', 'poem-gui-app.exe')) {
        $Hashes[$Name] = (Get-FileHash -LiteralPath (Join-Path $ReleaseDirectory $Name) -Algorithm SHA256).Hash
    }
    if ($IncludeSdk) {
        # SDK hosts belong to this same graph and receipt, including the plugin
        # worker. Missing or replaced hosts must not pass runtime publication.
        foreach ($Name in @('poem-app-server.exe', 'poem-engine-host.exe', 'poem-plugin-host.exe')) {
            $Hashes[$Name] = (Get-FileHash -LiteralPath (Join-Path $ReleaseDirectory $Name) -Algorithm SHA256).Hash
        }
    }
    foreach ($Locale in @('zh-CN', 'en-US')) {
        $Name = "locale-$Locale.json"
        Copy-Item -LiteralPath (Join-Path $Root "crates\poem-gui\resources\language\$Locale.json") -Destination (Join-Path $ReleaseDirectory $Name) -Force
        $Hashes[$Name] = (Get-FileHash -LiteralPath (Join-Path $ReleaseDirectory $Name) -Algorithm SHA256).Hash
    }
    # Snapshot all declared resources, not only language files. Core locale aliases
    # remain supported so existing packaging commands use the same inventory.
    $Resources = Join-Path $Root 'crates\poem-gui\resources'
    foreach ($Directory in Get-ChildItem -LiteralPath $Resources -Directory -Recurse) {
        if ($Directory.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Resource directory symlinks are unsupported.' }
    }
    foreach ($File in Get-ChildItem -LiteralPath $Resources -File -Recurse) {
        if ($File.Name -eq '.gitkeep') { continue }
        if ($File.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Resource symlinks are unsupported.' }
        $Relative = $File.FullName.Substring($Resources.Length + 1).Replace('\','/')
        if ($Relative -in @('language/zh-CN.json','language/en-US.json')) { continue }
        $Name = 'runtime-resources/' + $Relative
        $Copy = Join-Path $ReleaseDirectory $Name
        New-Item -ItemType Directory -Force -Path ([IO.Path]::GetDirectoryName($Copy)) | Out-Null
        Copy-Item -LiteralPath $File.FullName -Destination $Copy -Force
        $Hashes[$Name] = (Get-FileHash -LiteralPath $Copy -Algorithm SHA256).Hash
    }
    $SourceAfter = Get-InputSnapshot
    [IO.File]::WriteAllText((Join-Path $ReleaseDirectory 'release-source-after.json'), $SourceAfter, [Text.UTF8Encoding]::new($false))
    if ($SourceBefore -ne $SourceAfter) {
        $Changes = @(Get-BuildInputChanges -BeforeJson $SourceBefore -AfterJson $SourceAfter)
        $ChangeLog = Join-Path $ReleaseDirectory 'release-source-changes.txt'
        $Changes | Set-Content -LiteralPath $ChangeLog -Encoding UTF8
        throw ("Build inputs changed while compiling; receipt was not published. Changed inputs: {0}. Full list: {1}. Re-run the packaging command without -UseCurrentSourceTree to build a frozen snapshot." -f (($Changes | Select-Object -First 10) -join '; '), $ChangeLog)
    }
    $SourceSnapshotPath = Join-Path $ReleaseDirectory 'release-source-inputs.json'
    [IO.File]::WriteAllText($SourceSnapshotPath, $SourceAfter, [Text.UTF8Encoding]::new($false))
    $Hashes['release-source-inputs.json'] = (Get-FileHash -LiteralPath $SourceSnapshotPath -Algorithm SHA256).Hash
    $Html = Get-Content -LiteralPath crates/poem-gui/ui/dist/index.html -Raw
    $GuiText = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes((Join-Path $ReleaseDirectory 'poem-gui-app.exe')))
    foreach ($Match in [regex]::Matches($Html,'/assets/([^"\s]+)')) {
        if (-not $GuiText.Contains($Match.Groups[1].Value)) { throw ('Embedded frontend is stale: ' + $Match.Groups[1].Value) }
    }
    [ordered]@{
        buildId = $env:POEM_RUNTIME_BUILD_ID
        sourceRoot = $Root
        resourceDirectories = @('resources/icons','resources/language')
        generatedAtUtc = [DateTime]::UtcNow.ToString('o')
        rustc = (& rustc -V)
        cargoArguments = $CargoArguments
        cargoLockSha256 = (Get-FileHash -LiteralPath (Join-Path $Root 'Cargo.lock') -Algorithm SHA256).Hash
        files = $Hashes
    } | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $ReleaseDirectory 'release-runtime-build.json') -Encoding UTF8
} finally { [Environment]::SetEnvironmentVariable('POEM_RUNTIME_BUILD_ID', $PreviousBuildId); Pop-Location }
