$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Fixture = Join-Path $Root ('artifacts\update-rollback-test-' + [Guid]::NewGuid().ToString('N'))
$Source = Join-Path $Fixture 'source'
$Target = Join-Path $Fixture 'target'
New-Item -ItemType Directory -Path $Source, $Target | Out-Null
$Files = [ordered]@{}
foreach ($Name in @('poem-cli-app.exe','poem-gui-app.exe','locale-zh-CN.json','locale-en-US.json')) {
    [IO.File]::WriteAllText((Join-Path $Source $Name), "invalid PE fixture: $Name")
    $Files[$Name] = (Get-FileHash -LiteralPath (Join-Path $Source $Name)).Hash
}
foreach ($Resource in @('runtime-resources/icons/test.txt','runtime-resources/icons/nested/new.md')) {
    $Path = Join-Path $Source $Resource
    New-Item -ItemType Directory -Force -Path ([IO.Path]::GetDirectoryName($Path)) | Out-Null
    [IO.File]::WriteAllText($Path, 'new resource')
    $Files[$Resource] = (Get-FileHash -LiteralPath $Path).Hash
}
@{files=$Files} | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $Source 'release-runtime-build.json')
New-Item -ItemType Directory -Force -Path (Join-Path $Target 'resources\language') | Out-Null
[IO.File]::WriteAllText((Join-Path $Target 'resources\language\zh-CN.json'), 'original language')
New-Item -ItemType Directory -Force -Path (Join-Path $Target 'resources\icons') | Out-Null
[IO.File]::WriteAllText((Join-Path $Target 'resources\icons\test.txt'), 'original icon')
[IO.File]::WriteAllText((Join-Path $Target 'PoemAI.exe'), 'original launcher')
[IO.File]::WriteAllText((Join-Path $Target 'release-runtime-build.json'), 'original receipt')
[IO.File]::WriteAllText((Join-Path $Target 'release-manifest.json'), '{"original":true}')
New-Item -ItemType Directory -Force -Path (Join-Path $Target 'resources\skills\legacy') | Out-Null
[IO.File]::WriteAllText((Join-Path $Target 'resources\skills\legacy\SKILL.md'), 'legacy skill content')
[IO.File]::WriteAllText((Join-Path $Target 'resources\bundled-plugins.json'), '{"legacy":true}')
& pwsh -NoProfile -File (Join-Path $PSScriptRoot 'install-release-runtime.ps1') -SourceDirectory $Source -Destination $Target 2>&1 | Out-File (Join-Path $Fixture 'expected-failure.log')
if ($LASTEXITCODE -eq 0) { throw 'Invalid runtime unexpectedly installed.' }
foreach ($Item in @(@('resources\language\zh-CN.json','original language'), @('PoemAI.exe','original launcher'), @('resources\icons\test.txt','original icon'), @('release-runtime-build.json','original receipt'), @('release-manifest.json','{"original":true}'))) {
    if ([IO.File]::ReadAllText((Join-Path $Target $Item[0])) -ne $Item[1]) { throw "Rollback did not restore $($Item[0])" }
}
foreach ($Name in @('poemcli.exe','resources\language\en-US.json','resources\icons\nested\new.md')) {
    if (Test-Path -LiteralPath (Join-Path $Target $Name)) { throw "Rollback left newly created $Name" }
}
Write-Output "PASS: post-install verification failure restores binaries and metadata, removes newly created files. Evidence: $Fixture"
if ([IO.File]::ReadAllText((Join-Path $Target 'resources\skills\legacy\SKILL.md')) -ne 'legacy skill content' -or [IO.File]::ReadAllText((Join-Path $Target 'resources\bundled-plugins.json')) -ne '{"legacy":true}') { throw 'Rollback lost retired extension resources.' }

$Files['runtime-resources/../escape.txt'] = $Files['runtime-resources/icons/test.txt']
@{files=$Files} | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $Source 'release-runtime-build.json')
& pwsh -NoProfile -File (Join-Path $PSScriptRoot 'install-release-runtime.ps1') -SourceDirectory $Source -Destination $Target 2>&1 | Out-File (Join-Path $Fixture 'path-rejection.log')
if ($LASTEXITCODE -eq 0 -or -not ((Get-Content -LiteralPath (Join-Path $Fixture 'path-rejection.log') -Raw) -match 'Invalid resource inventory path')) { throw 'Unsafe resource path was not rejected before mutation.' }
if (Test-Path -LiteralPath (Join-Path $Target 'escape.txt')) { throw 'Resource traversal created a file.' }
Write-Output 'PASS: nested resource rollback and resource traversal preflight rejection'
