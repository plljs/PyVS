$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'gui-resource-layout.ps1')
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Fixture = Join-Path $Root ('artifacts/no-bundled-extensions-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $Fixture -Force | Out-Null
function Expect-Rejection([scriptblock]$Action) {
    $Rejected = $false
    try { & $Action } catch { $Rejected = $_.Exception.Message -match 'Built-in' }
    if (-not $Rejected) { throw 'Retired built-in extension resources were accepted.' }
}
$CurrentPaths = @(Get-GuiResourcePaths (Join-Path $Root 'crates/poem-gui'))
Assert-GuiResourceLayout (Join-Path $Root 'crates/poem-gui') $CurrentPaths
foreach ($Relative in @('crates/poem-skills/src/discovery.rs', 'crates/poem-cli/src/skills.rs')) {
    $Source = [IO.File]::ReadAllText((Join-Path $Root $Relative))
    if ($Source -match '(?m)^\s*Bundled,\s*$|(?:SkillLoadedFrom|SkillMenuGroup|Self)::Bundled') {
        throw "Built-in Skill source or menu was reintroduced: $Relative"
    }
}
Assert-NoBundledExtensions $Fixture
[IO.File]::WriteAllText((Join-Path $Fixture 'bundled-plugins.json'), '{}')
Expect-Rejection { Assert-NoBundledExtensions $Fixture }
Remove-Item -LiteralPath (Join-Path $Fixture 'bundled-plugins.json')
foreach ($Name in @('skills','mcp')) {
    $Resources = Join-Path $Fixture $Name
    New-Item -ItemType Directory -Path $Resources -Force | Out-Null
    [IO.File]::WriteAllText((Join-Path $Resources 'legacy.txt'), 'obsolete bundled content')
    Expect-Rejection { Assert-NoBundledExtensions $Fixture }
    Remove-Item -LiteralPath (Join-Path $Resources 'legacy.txt')
}
[IO.File]::WriteAllText((Join-Path $Fixture 'tauri.conf.json'), '{"bundle":{"resources":["resources/skills"]}}')
Expect-Rejection { Get-GuiResourcePaths $Fixture }
Write-Output 'PASS: current resources contain no bundled extensions; legacy inventories, Skill/MCP content and Tauri resource declarations are rejected.'
