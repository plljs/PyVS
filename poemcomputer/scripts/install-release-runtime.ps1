[CmdletBinding()]
param(
    [string]$Destination = (Join-Path $PSScriptRoot '..\dist'),
    [string]$SourceDirectory = (Join-Path $PSScriptRoot '..\target\release'),
    # Hash the raw target receipt, including legacy receipts without buildId.
    # 'absent' requires a fresh target. Omission accepts the current baseline.
    [ValidatePattern('^(?i:[a-f0-9]{64}|absent)$')][string]$ExpectedTargetReceiptSha256,
    [ValidateRange(0,600)][int]$PublicationLockTimeoutSeconds = 30
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Source = (Resolve-Path -LiteralPath $SourceDirectory).Path
$Target = [IO.Path]::GetFullPath($Destination)
# This updater only writes the explicit runtime inventory, never user data.
if (-not $Target.StartsWith($Root + '\', [StringComparison]::OrdinalIgnoreCase)) { throw 'Runtime destination must stay inside this workspace.' }
$Target = $Target.TrimEnd('\')
# A named OS mutex survives no process and serializes all cooperating installers
# for this canonical, case-insensitive target, including rollback and baseline CAS.
$LockHasher = [Security.Cryptography.SHA256]::Create()
try { $LockKey = [BitConverter]::ToString($LockHasher.ComputeHash([Text.Encoding]::UTF8.GetBytes($Target.ToUpperInvariant()))).Replace('-', '') }
finally { $LockHasher.Dispose() }
$PublicationLock = [Threading.Mutex]::new($false, ('Global\PoemAI.RuntimePublish.' + $LockKey))
$PublicationLockHeld = $false
try {
    try { $PublicationLockHeld = $PublicationLock.WaitOne([TimeSpan]::FromSeconds($PublicationLockTimeoutSeconds)) }
    catch [Threading.AbandonedMutexException] { $PublicationLockHeld = $true }
    if (-not $PublicationLockHeld) { throw 'Runtime publication is already in progress for this target.' }
    if ($ExpectedTargetReceiptSha256) {
        $TargetReceipt = Join-Path $Target 'release-runtime-build.json'
        $ActualBaseline = if (Test-Path -LiteralPath $TargetReceipt -PathType Leaf) { (Get-FileHash -LiteralPath $TargetReceipt -Algorithm SHA256).Hash } else { 'absent' }
        if ($ActualBaseline -ne $ExpectedTargetReceiptSha256) { throw 'Runtime target receipt baseline changed; review the current release before installing.' }
    }
$ReceiptPath = Join-Path $Source 'release-runtime-build.json'
$ReceiptBytes = [IO.File]::ReadAllBytes($ReceiptPath)
$Receipt = [Text.Encoding]::UTF8.GetString($ReceiptBytes).TrimStart([char]0xFEFF) | ConvertFrom-Json
foreach ($Required in @('poem-cli-app.exe', 'poem-gui-app.exe')) {
    if (-not $Receipt.files.PSObject.Properties[$Required]) { throw "Runtime receipt is incomplete: $Required" }
}
$Mapping = [ordered]@{ 'poem-cli-app.exe' = 'poemcli.exe'; 'poem-gui-app.exe' = 'PoemAI.exe' }
foreach ($Locale in @('zh-CN', 'en-US')) {
    $Name = "locale-$Locale.json"
    if ($Receipt.files.PSObject.Properties[$Name]) { $Mapping[$Name] = "resources\language\$Locale.json" }
}
foreach ($Property in $Receipt.files.PSObject.Properties) {
    $Name = $Property.Name
    $Resource = $Name.StartsWith('runtime-resources/', [StringComparison]::Ordinal)
    if ($Resource) {
        if ($Name -match '^runtime-resources/(skills|mcp)(/|$)' -or $Name -eq 'runtime-resources/bundled-plugins.json') { throw 'Built-in Skill/MCP resources are no longer supported.' }
        $Parts = $Name.Split('/')
        if ($Parts.Count -lt 2 -or @($Parts | Where-Object { $_ -in @('', '.', '..') -or $_.Contains(':') -or $_.Contains('\') }).Count -gt 0) { throw "Invalid resource inventory path: $Name" }
        $Mapping[$Name] = 'resources\' + $Name.Substring('runtime-resources/'.Length).Replace('/','\')
    } elseif ($Name -ne [IO.Path]::GetFileName($Name) -or $Name.Contains(':') -or $Name -in @('.', '..')) { throw "Invalid runtime inventory name: $Name" }
    $ResolvedSource = [IO.Path]::GetFullPath((Join-Path $Source $Name))
    if (-not $ResolvedSource.StartsWith($Source + '\',[StringComparison]::OrdinalIgnoreCase)) { throw 'Runtime source escapes inventory.' }
    if ((Get-FileHash -LiteralPath (Join-Path $Source $Name) -Algorithm SHA256).Hash -ne $Property.Value) {
        throw "Build output changed after verification: $Name. Rebuild the complete runtime."
    }
    if (-not $Mapping.Contains($Name)) { $Mapping[$Name] = $Name }
}
$UniqueTargets = @($Mapping.Values | ForEach-Object { $_.ToLowerInvariant() } | Sort-Object -Unique)
if ($UniqueTargets.Count -ne $Mapping.Count) { throw 'Duplicate runtime target path in receipt.' }
foreach ($Name in $Mapping.Values) {
    $ResolvedTarget = [IO.Path]::GetFullPath((Join-Path $Target $Name))
    if (-not $ResolvedTarget.StartsWith($Target + '\',[StringComparison]::OrdinalIgnoreCase)) { throw 'Runtime target escapes installation.' }
    $Current = $ResolvedTarget
    while ($Current -and $Current -ne $Target) {
        if ((Test-Path -LiteralPath $Current) -and ((Get-Item -LiteralPath $Current -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Runtime installation paths cannot use symlinks.' }
        $Current = [IO.Path]::GetDirectoryName($Current)
    }
}
if ((Test-Path -LiteralPath $Target) -and ((Get-Item -LiteralPath $Target -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Runtime target cannot be a symlink.' }
$Retired = [ordered]@{}
foreach ($Name in @('bundled-plugins.json','skills','mcp')) {
    $Path = [IO.Path]::GetFullPath((Join-Path $Target (Join-Path 'resources' $Name)))
    if (-not $Path.StartsWith($Target + '\resources\',[StringComparison]::OrdinalIgnoreCase)) { throw 'Retired resource path escapes installation.' }
    if (Test-Path -LiteralPath $Path) {
        $Current = $Path
        while ($Current -and $Current -ne $Target) {
            if ((Get-Item -LiteralPath $Current -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Retired resources cannot use symlinks.' }
            $Current = [IO.Path]::GetDirectoryName($Current)
        }
        if (Get-ChildItem -LiteralPath $Path -Recurse -Force | Where-Object { $_.Attributes -band [IO.FileAttributes]::ReparsePoint }) { throw 'Retired resources cannot contain symlinks.' }
        $Retired[$Name] = $Path
    }
}
New-Item -ItemType Directory -Force -Path $Target | Out-Null
# Check all files before replacing any, so a running app cannot cause a mixed set.
$Streams = @{}
$Created = [Collections.Generic.List[string]]::new()
$MetadataBackups = @{}
$MovedRetired = [ordered]@{}
$WritesStarted = $false
$Backup = Join-Path $Root ('artifacts\runtime-backup-' + [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmss-fffffff'))
try {
    foreach ($Name in $Mapping.Values) {
        $Path = Join-Path $Target $Name
        if (Test-Path -LiteralPath $Path) {
            $Streams[$Name] = [IO.File]::Open($Path, [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
        }
    }
    New-Item -ItemType Directory -Force -Path $Backup | Out-Null
    foreach ($Name in $Streams.Keys) {
        $Stream = $Streams[$Name]
        $BackupPath = Join-Path $Backup $Name
        New-Item -ItemType Directory -Force -Path ([IO.Path]::GetDirectoryName($BackupPath)) | Out-Null
        $FileBackup = [IO.File]::Create($BackupPath)
        try { $Stream.CopyTo($FileBackup) } finally { $FileBackup.Dispose() }
        $Stream.Position = 0
    }
    foreach ($Metadata in @('release-runtime-build.json', 'release-manifest.json')) {
        $Path = Join-Path $Target $Metadata
        if (Test-Path -LiteralPath $Path) { $MetadataBackups[$Metadata] = [IO.File]::ReadAllBytes($Path) }
    }
    if ($Receipt.PSObject.Properties['resourceDirectories']) {
        foreach ($Directory in $Receipt.resourceDirectories) {
            if ($Directory -notin @('resources/icons','resources/language')) { throw 'Unsupported runtime resource directory.' }
            New-Item -ItemType Directory -Force -Path (Join-Path $Target $Directory) | Out-Null
        }
    }
    $WritesStarted = $true
    foreach ($Name in $Mapping.Keys) {
        $TargetName = $Mapping[$Name]
        New-Item -ItemType Directory -Force -Path ([IO.Path]::GetDirectoryName((Join-Path $Target $TargetName))) | Out-Null
        $Bytes = [IO.File]::ReadAllBytes((Join-Path $Source $Name))
        $Hasher = [Security.Cryptography.SHA256]::Create()
        try { $ActualHash = [BitConverter]::ToString($Hasher.ComputeHash($Bytes)).Replace('-', '') }
        finally { $Hasher.Dispose() }
        if ($ActualHash -ne $Receipt.files.PSObject.Properties[$Name].Value) { throw "Runtime source changed during installation: $Name" }
        if ($Streams.ContainsKey($TargetName)) {
            $Stream = $Streams[$TargetName]
            $Stream.SetLength(0); $Stream.Write($Bytes, 0, $Bytes.Length); $Stream.Flush($true)
        } else { $Created.Add($TargetName); [IO.File]::WriteAllBytes((Join-Path $Target $TargetName), $Bytes) }
    }
    # Release handles before the loader verifies the just-installed files.
    foreach ($Stream in $Streams.Values) { $Stream.Dispose() }
    foreach ($Name in $Retired.Keys) {
        $Archived = [IO.Path]::GetFullPath((Join-Path $Backup (Join-Path 'retired-resources' $Name)))
        if (-not $Archived.StartsWith($Backup + '\retired-resources\',[StringComparison]::OrdinalIgnoreCase)) { throw 'Retired resource backup escapes backup directory.' }
        New-Item -ItemType Directory -Force -Path (Split-Path $Archived -Parent) | Out-Null
        Move-Item -LiteralPath $Retired[$Name] -Destination $Archived
        $MovedRetired[$Name] = $Archived
    }
    [IO.File]::WriteAllBytes((Join-Path $Target 'release-runtime-build.json'), $ReceiptBytes)
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'verify-release-runtime.ps1') -Directory $Target
    if ($LASTEXITCODE -ne 0) { throw 'Installed runtime failed compatibility verification.' }
    $ManifestPath = Join-Path $Target 'release-manifest.json'
    if (Test-Path -LiteralPath $ManifestPath) {
        $Manifest = Get-Content -LiteralPath $ManifestPath -Raw | ConvertFrom-Json
        $Manifest | Add-Member -NotePropertyName generatedAtUtc -NotePropertyValue ([DateTime]::UtcNow.ToString('o')) -Force
        $Manifest | Add-Member -NotePropertyName runtimeBuildReceipt -NotePropertyValue 'release-runtime-build.json' -Force
        $Manifest | Add-Member -NotePropertyName runtimeLibraries -NotePropertyValue @() -Force
        # Replace stale bundle declarations using only this release inventory.
        # Unmanaged files on disk are deliberately not advertised as resources.
        $ResourcePaths = @($Mapping.Values | ForEach-Object {
            $Relative = $_.Replace('\','/')
            if ($Relative.StartsWith('resources/', [StringComparison]::OrdinalIgnoreCase)) {
                $Parts = $Relative.Split('/')
                if ($Parts.Count -gt 2) { 'resources/' + $Parts[1] } else { $Relative }
            }
        })
        if ($Receipt.PSObject.Properties['resourceDirectories']) { $ResourcePaths += @($Receipt.resourceDirectories) }
        $Manifest | Add-Member -NotePropertyName resources -NotePropertyValue @($ResourcePaths | Sort-Object -Unique) -Force
        $Manifest | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $ManifestPath -Encoding UTF8
    }
} catch {
    $InstallError = $_
    foreach ($Stream in $Streams.Values) { $Stream.Dispose() }
    $RollbackErrors = [Collections.Generic.List[string]]::new()
    if ($WritesStarted) {
        foreach ($Name in $MovedRetired.Keys) {
            try { Move-Item -LiteralPath $MovedRetired[$Name] -Destination $Retired[$Name] }
            catch { $RollbackErrors.Add($_.Exception.Message) }
        }
        foreach ($Name in $Streams.Keys) {
            try { [IO.File]::WriteAllBytes((Join-Path $Target $Name), [IO.File]::ReadAllBytes((Join-Path $Backup $Name))) }
            catch { $RollbackErrors.Add($_.Exception.Message) }
        }
        foreach ($Name in $Created) {
            try { [IO.File]::Delete((Join-Path $Target $Name)) } catch { $RollbackErrors.Add($_.Exception.Message) }
        }
        foreach ($Metadata in @('release-runtime-build.json', 'release-manifest.json')) {
            try {
                $Path = Join-Path $Target $Metadata
                if ($MetadataBackups.ContainsKey($Metadata)) { [IO.File]::WriteAllBytes($Path, $MetadataBackups[$Metadata]) }
                else { [IO.File]::Delete($Path) }
            } catch { $RollbackErrors.Add($_.Exception.Message) }
        }
    }
    if ($RollbackErrors.Count) { throw "Runtime update failed: $($InstallError.Exception.Message); rollback errors: $($RollbackErrors -join '; '); backup: $Backup" }
    throw "Runtime installation failed; existing files were preserved or restored. $($InstallError.Exception.Message)"
} finally { foreach ($Stream in $Streams.Values) { $Stream.Dispose() } }
Write-Host "[PoemAI] Installed verified runtime in $Target"
Write-Host "[PoemAI] Previous runtime backup: $Backup"
} finally {
    if ($PublicationLockHeld) { $PublicationLock.ReleaseMutex() }
    $PublicationLock.Dispose()
}
