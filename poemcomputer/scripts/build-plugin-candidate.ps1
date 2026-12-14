[CmdletBinding()]
param(
    [string]$CacheTarget,
    [switch]$Offline,
    [switch]$IncludeSdk,
    [ValidatePattern('^[a-fA-F0-9]{32}$')][string]$BuildId = ([Guid]::NewGuid().ToString('N'))
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$Workspace = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$BuildId = $BuildId.ToLowerInvariant()
$Candidate = Join-Path $Workspace "artifacts/plugin-runtime-$BuildId"
if (Test-Path -LiteralPath $Candidate) { throw 'Candidate already exists; use a fresh build ID.' }
if (-not $CacheTarget) { $CacheTarget = Join-Path $Workspace 'target' }
$CacheTarget = (Resolve-Path -LiteralPath $CacheTarget).Path
if (-not $CacheTarget.StartsWith($Workspace + '\',[StringComparison]::OrdinalIgnoreCase)) { throw 'Build cache must be inside this workspace.' }
$Dependencies = (Resolve-Path -LiteralPath (Join-Path $Workspace 'crates/poem-gui/ui/node_modules')).Path
$SourceTree = Join-Path $Candidate 'source-tree'
. (Join-Path $PSScriptRoot 'build-source-inputs.ps1')
function Read-Inputs {
    Push-Location $Workspace
    try {
        $Paths = @(Get-BuildSourcePaths -Root $Workspace)
        @($Paths | Sort-Object -Unique | ForEach-Object {
            $File = Get-Item -LiteralPath (Join-Path $Workspace $_) -Force
            if ($File.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Source input reparse points are unsupported.' }
            [ordered]@{path=$_;sha256=(Get-FileHash -LiteralPath $File.FullName -Algorithm SHA256).Hash}
        })
    } finally { Pop-Location }
}
$Inputs = @(Read-Inputs)
$Before = ConvertTo-Json -InputObject $Inputs -Depth 5 -Compress
New-Item -ItemType Directory -Path $SourceTree -Force | Out-Null
$StatePath = Join-Path $Candidate 'candidate-build.json'
$State = [ordered]@{buildId=$BuildId;status='copying';inputCount=$Inputs.Count;sourceTree=$SourceTree;runtimeDirectory=(Join-Path $Candidate 'app');installedToDist=$false}
function Save-State { $State | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $StatePath -Encoding utf8 }
Save-State
try {
    foreach ($InputFile in $Inputs) {
        $From = Join-Path $Workspace $InputFile.path
        $To = Join-Path $SourceTree $InputFile.path
        New-Item -ItemType Directory -Path ([IO.Path]::GetDirectoryName($To)) -Force | Out-Null
        Copy-Item -LiteralPath $From -Destination $To
        if ((Get-FileHash -LiteralPath $To -Algorithm SHA256).Hash -ne $InputFile.sha256) { throw 'Input changed while copying source snapshot.' }
    }
    if ($Before -ne (ConvertTo-Json -InputObject @(Read-Inputs) -Depth 5 -Compress)) { throw 'Workspace changed while preparing snapshot.' }
    $Inputs | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $SourceTree 'snapshot-source-inputs.json') -Encoding utf8
    # Only dependency/build caches are shared. Never recursively delete these junctions.
    New-Item -ItemType Junction -Path (Join-Path $SourceTree 'target') -Target $CacheTarget | Out-Null
    New-Item -ItemType Junction -Path (Join-Path $SourceTree 'crates/poem-gui/ui/node_modules') -Target $Dependencies | Out-Null
    $State.status='building';Save-State
    $BuildArguments=@{BuildId=$BuildId;UseCurrentSourceTree=$true}
    if ($Offline) { $BuildArguments.Offline=$true }
    if ($IncludeSdk) { $BuildArguments.IncludeSdk=$true }
    & (Join-Path $SourceTree 'scripts/build-release-runtime.ps1') @BuildArguments
    $Release=Join-Path $CacheTarget 'release'
    $ReceiptPath=Join-Path $Release 'release-runtime-build.json'
    $ReceiptHash=(Get-FileHash -LiteralPath $ReceiptPath -Algorithm SHA256).Hash
    $Receipt=Get-Content -LiteralPath $ReceiptPath -Raw | ConvertFrom-Json
    if ($Receipt.buildId -ne $BuildId) { throw 'Release receipt belongs to a different build.' }
    $OwnedSource=Join-Path $Candidate 'runtime-source'
    New-Item -ItemType Directory -Path $OwnedSource | Out-Null
    foreach ($Property in $Receipt.files.PSObject.Properties) {
        $From=[IO.Path]::GetFullPath((Join-Path $Release $Property.Name))
        $To=[IO.Path]::GetFullPath((Join-Path $OwnedSource $Property.Name))
        if (-not $From.StartsWith($Release+'\',[StringComparison]::OrdinalIgnoreCase) -or -not $To.StartsWith($OwnedSource+'\',[StringComparison]::OrdinalIgnoreCase)) { throw 'Runtime inventory escapes candidate.' }
        New-Item -ItemType Directory -Path ([IO.Path]::GetDirectoryName($To)) -Force | Out-Null
        Copy-Item -LiteralPath $From -Destination $To
    }
    Copy-Item -LiteralPath $ReceiptPath -Destination $OwnedSource
    if ((Get-FileHash -LiteralPath $ReceiptPath -Algorithm SHA256).Hash -ne $ReceiptHash) { throw 'Release receipt changed while staging candidate.' }
    # The frozen installer deliberately confines writes to its own workspace.
    # Stage there first, then move the verified directory to the fresh candidate.
    $InstalledStage = Join-Path $SourceTree 'artifacts/candidate-app'
    & (Join-Path $SourceTree 'scripts/install-release-runtime.ps1') -SourceDirectory $OwnedSource -Destination $InstalledStage -ExpectedTargetReceiptSha256 absent
    if (Test-Path -LiteralPath $State.runtimeDirectory) { throw 'Candidate runtime destination already exists.' }
    [IO.Directory]::Move($InstalledStage, $State.runtimeDirectory)
    $State.currentRootMatchesSnapshot = $Before -eq (ConvertTo-Json -InputObject @(Read-Inputs) -Depth 5 -Compress)
    $State.status = if ($State.currentRootMatchesSnapshot) { 'verified_staged_not_published' } else { 'verified_snapshot_staged_not_current' }
    $State.receiptSha256=$ReceiptHash;Save-State
    if (-not $State.currentRootMatchesSnapshot) { Write-Warning 'Verified candidate uses its frozen snapshot; current workspace has newer inputs. This is not the latest-source candidate.' }
    Write-Output ($State | ConvertTo-Json -Depth 6)
} catch {
    $State.status='failed_or_not_current';$State.error=$_.Exception.Message;Save-State
    throw
}
