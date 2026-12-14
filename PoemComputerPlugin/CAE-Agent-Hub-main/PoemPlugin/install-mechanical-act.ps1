param(
    [string]$AnsysRoot = '',
    [string]$ExtensionName = 'WorkbenchMCP'
)

$ErrorActionPreference = 'Stop'
$PluginRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
$BundledExtension = Join-Path $PluginRoot 'runtime\workbench\workbench_plugin'
if (-not (Test-Path -LiteralPath (Join-Path $BundledExtension 'WorkbenchMCP.xml'))) {
    throw "Bundled Mechanical ACT extension not found: $BundledExtension"
}

if (-not $AnsysRoot) {
    $Candidates = @()
    foreach ($Name in @('ANSYS_ROOT', 'AWP_ROOT261', 'AWP_ROOT252', 'AWP_ROOT251', 'AWP_ROOT242', 'AWP_ROOT241')) {
        $Value = [Environment]::GetEnvironmentVariable($Name)
        if ($Value) { $Candidates += $Value }
    }
    $Candidates += @((Join-Path $env:ProgramFiles 'ANSYS Inc'), (Join-Path $env:ProgramFiles 'Ansys Inc'))
    foreach ($Candidate in $Candidates) {
        if (-not (Test-Path -LiteralPath $Candidate -PathType Container)) { continue }
        $VersionDirs = @()
        if ((Split-Path -Leaf $Candidate) -match '^v\d{3}$') { $VersionDirs = @($Candidate) }
        else { $VersionDirs = @(Get-ChildItem -LiteralPath $Candidate -Directory -ErrorAction SilentlyContinue | Where-Object Name -Match '^v\d{3}$' | Sort-Object Name -Descending | ForEach-Object FullName) }
        foreach ($VersionDir in $VersionDirs) {
            if (Test-Path -LiteralPath (Join-Path $VersionDir 'Framework\bin\Win64\RunWB2.exe')) {
                $AnsysRoot = $VersionDir
                break
            }
        }
        if ($AnsysRoot) { break }
    }
}
if (-not $AnsysRoot) { throw 'Could not find an ANSYS Workbench installation. Pass -AnsysRoot, for example C:\Program Files\ANSYS Inc\v261.' }

$ResolvedRoot = (Resolve-Path -LiteralPath $AnsysRoot).Path
if ((Split-Path -Leaf $ResolvedRoot) -ieq 'AnsysEM') { $ResolvedRoot = Split-Path -Parent $ResolvedRoot }
$VersionCode = [regex]::Match((Split-Path -Leaf $ResolvedRoot), '^v(?<year>\d{2})(?<release>\d)$')
if (-not $VersionCode.Success) { throw "Expected an ANSYS version root such as v261; got $ResolvedRoot" }
if (-not (Test-Path -LiteralPath (Join-Path $ResolvedRoot 'Framework\bin\Win64\RunWB2.exe'))) {
    throw "RunWB2.exe was not found beneath ANSYS root: $ResolvedRoot"
}

$AnsysVersion = "20$($VersionCode.Groups['year'].Value).$([int]$VersionCode.Groups['release'].Value)"
$VersionFolder = Split-Path -Leaf $ResolvedRoot
$ExtensionDir = Join-Path $env:APPDATA "Ansys\$VersionFolder\ACT\extensions\$ExtensionName"
New-Item -ItemType Directory -Path $ExtensionDir -Force | Out-Null
Copy-Item -Path (Join-Path $BundledExtension '*') -Destination $ExtensionDir -Recurse -Force

Write-Host "Installed Mechanical ACT extension for ANSYS ${AnsysVersion}: $ExtensionDir"
Write-Host 'Restart Mechanical. The extension will start its local queue/socket bridge when loaded.'
Write-Host 'Queue and socket data are stored under %LOCALAPPDATA%\CAE-Agent-Hub\workbench_queue.'
