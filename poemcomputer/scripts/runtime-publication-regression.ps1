[CmdletBinding()]
param([Parameter(Mandatory=$true)][string]$SourceDirectory)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Fixture = Join-Path $Root ('artifacts\runtime-publication-test-' + [Guid]::NewGuid().ToString('N'))
$Target = Join-Path $Fixture 'app'
$Installer = Join-Path $PSScriptRoot 'install-release-runtime.ps1'
New-Item -ItemType Directory -Path $Target, (Join-Path $Target '.poem'), (Join-Path $Target 'resources/skills/legacy') -Force | Out-Null
[IO.File]::WriteAllText((Join-Path $Target '.poem/user.json'), 'preserve user settings')
[IO.File]::WriteAllText((Join-Path $Target 'release-runtime-build.json'), '{"legacy":true}')
[IO.File]::WriteAllText((Join-Path $Target 'release-manifest.json'), '{"product":"PoemAI","resources":["resources/skills","resources/mcp","resources/bundled-plugins.json"]}')
[IO.File]::WriteAllText((Join-Path $Target 'resources/skills/legacy/SKILL.md'), 'retired fixture')
$Baseline = (Get-FileHash -LiteralPath (Join-Path $Target 'release-runtime-build.json')).Hash
& pwsh -NoProfile -File $Installer -SourceDirectory $SourceDirectory -Destination $Target -ExpectedTargetReceiptSha256 ('0' * 64) *> (Join-Path $Fixture 'baseline-rejected.log')
if ($LASTEXITCODE -eq 0 -or (Get-FileHash -LiteralPath (Join-Path $Target 'release-runtime-build.json')).Hash -ne $Baseline) { throw 'Baseline conflict mutated the target' }
& pwsh -NoProfile -File $Installer -SourceDirectory $SourceDirectory -Destination $Target -ExpectedTargetReceiptSha256 $Baseline *> (Join-Path $Fixture 'installed.log')
if ($LASTEXITCODE -ne 0) { throw "Installation failed; inspect $Fixture" }
$Manifest = Get-Content -LiteralPath (Join-Path $Target 'release-manifest.json') -Raw | ConvertFrom-Json
if (@($Manifest.resources | Where-Object { $_ -match '^resources/(skills|mcp)(/|$)' -or $_ -eq 'resources/bundled-plugins.json' }).Count) { throw 'Retired resources remain in manifest' }
if ($Manifest.resources -notcontains 'resources/language') { throw 'Installed locale inventory is missing from manifest' }
if (Test-Path -LiteralPath (Join-Path $Target 'resources/skills')) { throw 'Retired bundled skills were not archived' }
if ([IO.File]::ReadAllText((Join-Path $Target '.poem/user.json')) -ne 'preserve user settings') { throw 'User settings changed' }
$Installed = (Get-FileHash -LiteralPath (Join-Path $Target 'release-runtime-build.json')).Hash
& pwsh -NoProfile -File $Installer -SourceDirectory $SourceDirectory -Destination $Target -ExpectedTargetReceiptSha256 $Baseline *> (Join-Path $Fixture 'stale-baseline.log')
if ($LASTEXITCODE -eq 0 -or (Get-FileHash -LiteralPath (Join-Path $Target 'release-runtime-build.json')).Hash -ne $Installed) { throw 'Stale baseline overwrote current installation' }
$Hasher = [Security.Cryptography.SHA256]::Create()
try { $Key = [BitConverter]::ToString($Hasher.ComputeHash([Text.Encoding]::UTF8.GetBytes($Target.ToUpperInvariant()))).Replace('-', '') } finally { $Hasher.Dispose() }
$Lock = [Threading.Mutex]::new($false, ('Global\PoemAI.RuntimePublish.' + $Key))
$Held = $false
try {
    $Held = $Lock.WaitOne(0)
    if (-not $Held) { throw 'Could not acquire fixture publication mutex' }
    & pwsh -NoProfile -File $Installer -SourceDirectory $SourceDirectory -Destination $Target -ExpectedTargetReceiptSha256 $Installed -PublicationLockTimeoutSeconds 0 *> (Join-Path $Fixture 'lock-rejected.log')
    if ($LASTEXITCODE -eq 0 -or -not ((Get-Content -LiteralPath (Join-Path $Fixture 'lock-rejected.log') -Raw) -match 'publication is already in progress')) { throw 'Concurrent publisher was not rejected' }
} finally { if ($Held) { $Lock.ReleaseMutex() }; $Lock.Dispose() }
if ((Get-FileHash -LiteralPath (Join-Path $Target 'release-runtime-build.json')).Hash -ne $Installed) { throw 'Rejected publisher mutated target' }
Write-Output "PASS: legacy baseline CAS, manifest inventory, user data preservation and publication mutex. Evidence: $Fixture"
