$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. (Join-Path $PSScriptRoot 'build-source-inputs.ps1')
$Changes = @(Get-BuildInputChanges -BeforeJson '[{"path":"a","sha256":"1"},{"path":"b","sha256":"2"},{"path":"same","sha256":"3"}]' -AfterJson '[{"path":"a","sha256":"4"},{"path":"c","sha256":"5"},{"path":"same","sha256":"3"}]')
if (($Changes -join '|') -ne 'modified: a|removed: b|added: c') { throw 'Build input change diagnostics are incorrect.' }
$TempBase = [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\', '/')
$Fixture = Join-Path $TempBase ('poem-build-inputs-' + [Guid]::NewGuid().ToString('N'))
$OriginalPath = $env:PATH
try {
    foreach ($Name in @('crates', 'scripts', 'xtask', 'vendor', '.cargo')) {
        New-Item -ItemType Directory -Path (Join-Path $Fixture $Name) -Force | Out-Null
    }
    $Expected = @('Cargo.toml', 'Cargo.lock', 'crates/.hidden/keep.rs', 'crates/a/source[1].rs', 'crates/a/src/bin/plugin-host.rs', 'scripts/keep.ps1', '.cargo/config.toml')
    $Ignored = @('crates/a/node_modules/ignored.js', 'crates/a/target/ignored.rs', 'crates/a/.poem/settings.json', 'scripts/tmp.tmp.123.poemai', 'scripts/ignored.tsbuildinfo', 'vendor/dist/ignored.js', 'xtask/__pycache__/ignored.py', 'crates/a/.git/config')
    foreach ($Relative in ($Expected + $Ignored)) {
        $File = Join-Path $Fixture $Relative
        New-Item -ItemType Directory -Path ([IO.Path]::GetDirectoryName($File)) -Force | Out-Null
        [IO.File]::WriteAllText($File, 'fixture')
    }
    $env:PATH = ''
    $Actual = @(Get-BuildSourcePaths -Root $Fixture | ForEach-Object { $_.Replace('\', '/') } | Sort-Object)
    if (@(Compare-Object ($Expected | Sort-Object) $Actual -CaseSensitive).Count) { throw 'Native input inventory differs from expected exclusions.' }
    foreach ($Relative in $Actual) {
        if ((Get-FileHash -LiteralPath (Join-Path $Fixture $Relative) -Algorithm SHA256).Hash.Length -ne 64) { throw 'Input hash unavailable without PATH.' }
    }
    $SnapshotFixture = Join-Path $Fixture 'artifacts/frozen'
    $Frozen = New-BuildSourceSnapshot -Root $Fixture -Destination $SnapshotFixture
    [IO.File]::WriteAllText((Join-Path $Fixture 'Cargo.toml'), 'modified during compilation')
    if ([IO.File]::ReadAllText((Join-Path $Frozen 'Cargo.toml')) -ne 'fixture') { throw 'Snapshot changed with workspace.' }
    $Manifest = Get-Content -LiteralPath (Join-Path $Frozen 'snapshot-source-inputs.json') -Raw | ConvertFrom-Json
    foreach ($InputFile in $Manifest) {
        if ((Get-FileHash -LiteralPath (Join-Path $Frozen $InputFile.path) -Algorithm SHA256).Hash -ne $InputFile.sha256) { throw 'Frozen snapshot hash mismatch.' }
    }
    $RefusedExisting = $false
    try { New-BuildSourceSnapshot -Root $Fixture -Destination $SnapshotFixture | Out-Null } catch { $RefusedExisting = $true }
    if (-not $RefusedExisting) { throw 'Existing snapshot was overwritten.' }
    Write-Output 'PASS: source inventory and SHA256 work without rg or PATH; hidden/literal paths and exclusions preserved.'
    Write-Output 'PASS: source snapshot remains pinned after workspace mutation, manifest hashes match, existing snapshots are not overwritten.'
} finally {
    $env:PATH = $OriginalPath
    $ResolvedFixture = [IO.Path]::GetFullPath($Fixture)
    if (-not $ResolvedFixture.StartsWith($TempBase + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) { throw 'Unsafe fixture cleanup target.' }
    if (Test-Path -LiteralPath $ResolvedFixture) { Remove-Item -LiteralPath $ResolvedFixture -Recurse -Force }
}
