<#
  Builds the plugin and packages it as a .pvix:   poem plugin install apiclub-<version>.pvix

  Usage:  .\build-pvix.ps1 -PoemRepo D:\poem\poemcomputer
#>
param(
    [Parameter(Mandatory = $true)][string]$PoemRepo,
    [string]$HostVersion = '1.1.0',
    [string]$Out = ''
)
$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $MyInvocation.MyCommand.Path
if (-not $Out) { $Out = Join-Path (Split-Path -Parent $Root) 'dist' }

Push-Location $Root
try { cargo build --release; if ($LASTEXITCODE -ne 0) { throw 'cargo 编译失败' } } finally { Pop-Location }

$Manifest = Get-Content -Raw -Encoding UTF8 (Join-Path $Root 'plugin.json') | ConvertFrom-Json
$Version = $Manifest.version
$Stage = Join-Path ([IO.Path]::GetTempPath()) ("apiclub-stage-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path (Join-Path $Stage 'bin') -Force | Out-Null
try {
    Copy-Item (Join-Path $Root 'plugin.json') $Stage
    Copy-Item (Join-Path $Root 'target\release\poem-apiclub.exe') (Join-Path $Stage 'bin')
    New-Item -ItemType Directory -Path $Out -Force | Out-Null
    $Pvix = Join-Path $Out "apiclub-$Version.pvix"
    if (Test-Path -LiteralPath $Pvix) { throw "安装包已存在，请换一个输出路径：$Pvix" }
    Push-Location $PoemRepo
    try {
        cargo run -q -p poem-plugins --example package_pvix -- $Stage $Pvix $HostVersion
        if ($LASTEXITCODE -ne 0) { throw 'package_pvix 打包失败' }
    } finally { Pop-Location }
    Write-Host "[apiclub] 已生成 $Pvix"
} finally {
    Remove-Item -LiteralPath $Stage -Recurse -Force -ErrorAction SilentlyContinue
}
