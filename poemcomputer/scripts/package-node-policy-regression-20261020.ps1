$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
. (Join-Path $PSScriptRoot 'gui-resource-layout.ps1')
# Include examples in the outer directory name to guard against matching an
# unrelated ancestor rather than a path relative to the skills root.
$Fixture = Join-Path $Root ('artifacts\packaging-examples-fixture-' + [Guid]::NewGuid().ToString('N') + '\skills')
foreach ($Relative in @('gsap\examples\nuxt', 'gsap\examples\nuxt\vendor\braces', 'runtime', 'empty')) {
    $Project = Join-Path $Fixture $Relative
    New-Item -ItemType Directory -Force $Project | Out-Null
    $Json = if ($Relative -eq 'empty') { '{}' } else { '{"dependencies":{"fixture":"1.0.0"}}' }
    Set-Content -LiteralPath (Join-Path $Project 'package.json') -Value $Json -Encoding UTF8
}
if (-not (Test-BundledNodeSourceOnly (Join-Path $Fixture 'gsap\examples\nuxt\package.json') $Fixture)) { throw 'Example classification failed' }
if (Test-BundledNodeSourceOnly (Join-Path $Fixture 'runtime\package.json') $Fixture) { throw 'Ancestor examples name leaked into classification' }
$Failed = $false
try { Assert-BundledNodeDependencies $Fixture } catch {
    if ($_.Exception.Message -notmatch 'runtime') { throw }
    $Failed = $true
}
if (-not $Failed) { throw 'Missing runtime dependencies were accepted' }
New-Item -ItemType Directory -Force (Join-Path $Fixture 'runtime\node_modules') | Out-Null
Assert-BundledNodeDependencies $Fixture
$EscapeRejected = $false
try { Test-BundledNodeSourceOnly (Join-Path $Root 'package.json') $Fixture | Out-Null } catch { $EscapeRejected = $true }
if (-not $EscapeRejected) { throw 'Outside-root manifest was accepted' }
$DistSkills = Join-Path $Root 'dist\resources\skills'
if (Test-Path -LiteralPath $DistSkills) {
    Assert-BundledNodeDependencies $DistSkills
    Write-Host 'PASS existing dist npm dependency inventory'
}
Write-Host 'PASS source-only examples, nested vendor, ancestor isolation, missing runtime rejection and root containment'
