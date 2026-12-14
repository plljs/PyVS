[CmdletBinding()]
param(
    [string]$PythonHome = $env:POEMAI_PYTHON_HOME,
    [string]$Wheelhouse = $env:POEMAI_PYTHON_WHEELHOUSE,
    [switch]$Offline,
    [switch]$SkipPython,
    [switch]$SkipFrontend,
    [switch]$SkipTauri,
    [switch]$IncludeSdk,
    [switch]$IncludeLocalServices,
    [switch]$DownloadLocalServices,
    # Do not evaluate $PSScriptRoot in the param() initializer. Windows
    # PowerShell can bind script parameters before that automatic variable is
    # populated, producing an empty Join-Path input.
    [string]$LocalServicesDirectory,
    [string]$LocalServicesCacheDirectory,
    [switch]$ValidateOnly
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
if ([string]::IsNullOrWhiteSpace($LocalServicesDirectory)) {
    $LocalServicesDirectory = Join-Path $Root '.memos-services\windows'
}
if ([string]::IsNullOrWhiteSpace($LocalServicesCacheDirectory)) {
    $LocalServicesCacheDirectory = Join-Path $Root '.memos-services\downloads'
}
$ResourcesSource = Join-Path $Root 'crates\poem-gui\resources'
$CliExe = Join-Path $Root 'target\release\poem-cli-app.exe'
$AppServerExe = Join-Path $Root 'target\release\poem-app-server.exe'
$EngineHostExe = Join-Path $Root 'target\release\poem-engine-host.exe'
$PluginHostExe = Join-Path $Root 'target\release\poem-plugin-host.exe'
$GuiExe = Join-Path $Root 'target\release\poem-gui-app.exe'
$Dist = Join-Path $Root 'dist'
$GuiStage = Join-Path $Dist 'gui'
$SdkSource = Join-Path $Root 'example'
$SdkDist = Join-Path $Dist 'sdk'
$SdkKernelSourceDist = Join-Path $SdkDist 'source'
. (Join-Path $PSScriptRoot 'gui-resource-layout.ps1')
. (Join-Path $PSScriptRoot 'sdk-runtime-receipt.ps1')
$ResourcePaths = @(Get-GuiResourcePaths (Join-Path $Root 'crates\poem-gui'))

function Assert-Path {
    param([string]$Path, [string]$Label)
    if (-not (Test-Path -LiteralPath $Path)) { throw "$Label not found: $Path" }
}

function Copy-Tree {
    param(
        [string]$Source,
        [string]$Destination,
        [string[]]$ExcludeDirectories = @()
    )
    New-Item -ItemType Directory -Force -Path $Destination | Out-Null
    $RoboCopyArgs = @($Source, $Destination, '/E', '/COPY:DAT', '/DCOPY:DAT', '/R:2', '/W:1', '/NFL', '/NDL', '/NJH', '/NJS', '/NP')
    if ($ExcludeDirectories.Count -gt 0) {
        $RoboCopyArgs += '/XD'
        $RoboCopyArgs += $ExcludeDirectories
    }
    & robocopy @RoboCopyArgs
    if ($LASTEXITCODE -ge 8) { throw "Failed to copy $Source to $Destination (robocopy exit $LASTEXITCODE)" }
}

function Invoke-Checked {
    param([scriptblock]$Action, [string]$Label)
    & $Action
    if ($LASTEXITCODE -ne 0) { throw "$Label failed with exit code $LASTEXITCODE" }
}

Write-Host "[PoemAI] Building complete release in $Dist"
# Validate the same inputs for preflight and a real build, before touching dist.
Assert-GuiResourceLayout (Join-Path $Root 'crates\poem-gui') $ResourcePaths
$null = Get-PackagingNodeRuntime
Assert-Path $ResourcesSource 'GUI resource source'
Assert-Path (Join-Path $Root 'Cargo.toml') 'Rust workspace manifest'
Assert-Path (Join-Path $Root 'Cargo.lock') 'Rust workspace lockfile'
Assert-Path (Join-Path $Root 'crates') 'Rust source directory'
if ($IncludeSdk) {
    Assert-Path $SdkSource 'SDK examples directory (required only with -IncludeSdk)'
    foreach ($Relative in @(
        'example\python\client.py',
        'example\rust\src\main.rs',
        'example\c\client.c',
        'example\sdk-config.example.json',
        'docs\agent-plugin-migration-20261008.md',
        'docs\10-reference\protocol.md',
        'examples\plugins',
        'xtask',
        'README.md'
    )) {
        Assert-Path (Join-Path $Root $Relative) "Optional SDK input $Relative"
    }
}
if ($ValidateOnly) {
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'package-gui.ps1') -ValidateOnly
    if ($LASTEXITCODE -ne 0) { throw 'GUI packaging preflight failed.' }
    Write-Host "[PoemAI] Release input preflight passed. IncludeSdk=$([bool]$IncludeSdk)"
    exit 0
}

if (Test-Path -LiteralPath $Dist) {
    # Large bundled SDK trees can change while Remove-Item enumerates them
    # (for example when an antivirus/indexer releases a file). Retry the
    # removal and treat already-missing children as success.
    $removed = $false
    for ($attempt = 1; $attempt -le 3 -and -not $removed; $attempt++) {
        try {
            Remove-Item -LiteralPath $Dist -Recurse -Force -ErrorAction Stop
            $removed = $true
        } catch {
            if ($attempt -eq 3 -and (Test-Path -LiteralPath $Dist)) {
                throw
            }
            Start-Sleep -Milliseconds (250 * $attempt)
        }
    }
}
New-Item -ItemType Directory -Force -Path $Dist | Out-Null

if ($IncludeLocalServices) {
    $LocalServicesDirectory = [IO.Path]::GetFullPath($LocalServicesDirectory)
    $LocalServicesCacheDirectory = [IO.Path]::GetFullPath($LocalServicesCacheDirectory)
    $prepare = Join-Path $PSScriptRoot 'prepare-local-services.ps1'
    New-Item -ItemType Directory -Force -Path $LocalServicesCacheDirectory | Out-Null
    # Keep downloaded archives outside both the prepared runtimes and dist.
    # A second packaging run reuses the local cache without network access.
    # Local ZIPs are always preferred. Network access is opt-in through
    # -DownloadLocalServices and only fills archives missing from local cache.
    $prepareArgs = @('-NoProfile','-ExecutionPolicy','Bypass','-File',$prepare,'-Destination',$LocalServicesDirectory,'-ArchiveCacheDirectory',$LocalServicesCacheDirectory,'-KeepArchives')
    if ($DownloadLocalServices -and -not $Offline) { $prepareArgs += '-Download' }
    & powershell.exe @prepareArgs
    if ($LASTEXITCODE -ne 0) { throw 'Local service runtime preparation failed.' }
    $runtime=Join-Path $Dist 'services'
    New-Item -ItemType Directory -Force -Path $runtime | Out-Null
    $ServiceCopyArgs = @($LocalServicesDirectory, $runtime, '/E', '/COPY:DAT', '/DCOPY:DAT', '/R:2', '/W:1', '/NFL', '/NDL', '/NJH', '/NJS', '/NP')
    & robocopy @ServiceCopyArgs
    if ($LASTEXITCODE -ge 8) { throw "Failed to copy local service runtimes (robocopy exit $LASTEXITCODE)" }
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'memos-local-services.ps1') -Destination (Join-Path $Dist 'memos-local-services.ps1') -Force
    foreach($required in @('redis\redis-server.exe','redis\redis-cli.exe','postgres\bin\pg_ctl.exe','postgres\bin\initdb.exe','postgres\bin\pg_isready.exe','postgres\bin\psql.exe','neo4j\bin\neo4j.ps1','neo4j\bin\neo4j-admin.ps1','java\bin\java.exe','rabbitmq\sbin\rabbitmq-server.bat','rabbitmq\sbin\rabbitmqctl.bat','rabbitmq\sbin\rabbitmq-diagnostics.bat','erlang\bin\erl.exe')) { Assert-Path (Join-Path $runtime $required) "Local service runtime $required" }
}

# package-gui builds CLI and GUI together; a separate CLI build here would
# leave it linked against a shared DLL that the GUI build can overwrite.
$GuiScript = Join-Path $PSScriptRoot 'package-gui.ps1'
# Run GUI packaging in a separate PowerShell process. Windows PowerShell 5.1
# can leak parser state when invoking another advanced .ps1 script in-process.
$GuiProcessArgs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $GuiScript)
if (-not [string]::IsNullOrWhiteSpace($PythonHome)) { $GuiProcessArgs += @('-PythonHome', $PythonHome) }
if (-not [string]::IsNullOrWhiteSpace($Wheelhouse)) { $GuiProcessArgs += @('-Wheelhouse', $Wheelhouse) }
if ($Offline) { $GuiProcessArgs += '-Offline' }
if ($SkipPython) { $GuiProcessArgs += '-SkipPython' }
if ($SkipFrontend) { $GuiProcessArgs += '-SkipFrontend' }
if ($SkipTauri) { $GuiProcessArgs += '-SkipTauri' }
if ($IncludeSdk) { $GuiProcessArgs += '-IncludeSdk' }
& powershell.exe @GuiProcessArgs
if ($LASTEXITCODE -ne 0) { throw "GUI packaging failed with exit code $LASTEXITCODE" }
$RuntimeReceiptPath = Join-Path $Root 'target\release\release-runtime-build.json'
$SdkBuildSourceRoot = $Root
if (Test-Path -LiteralPath $RuntimeReceiptPath) {
    $RuntimeReceipt = Get-Content -LiteralPath $RuntimeReceiptPath -Raw | ConvertFrom-Json
    if ($RuntimeReceipt.PSObject.Properties['sourceRoot']) {
        $FrozenResourceRoot = [IO.Path]::GetFullPath([string]$RuntimeReceipt.sourceRoot)
        if (-not $FrozenResourceRoot.StartsWith($Root+'\artifacts\',[StringComparison]::OrdinalIgnoreCase)) { throw 'Release resource snapshot is outside this workspace artifacts directory.' }
        $ResourcesSource = Join-Path $FrozenResourceRoot 'crates\poem-gui\resources'
        $SdkBuildSourceRoot = $FrozenResourceRoot
        Assert-Path $ResourcesSource 'Verified release snapshot resources'
    }
}
if ($IncludeSdk) {
    Assert-Path $AppServerExe 'App-server release executable'
    Assert-Path $EngineHostExe 'Agent migration host executable'
    Assert-Path $PluginHostExe 'Plugin host executable'
    Assert-SdkRuntimeReceipt -Directory (Join-Path $Root 'target/release') -ReceiptPath $RuntimeReceiptPath
    foreach ($File in Get-SdkHostApiFileNames) {
        Assert-Path (Join-Path $SdkBuildSourceRoot "crates/poem-plugins/sdk/$File") "Frozen plugin SDK contract $File"
    }
    Assert-SdkHostApiReceipt -Directory (Join-Path $SdkBuildSourceRoot 'crates/poem-plugins/sdk') -SourceInputsPath (Join-Path $Root 'target/release/release-source-inputs.json') -ReceiptPath $RuntimeReceiptPath
}
Assert-Path $CliExe 'CLI release executable'
Assert-Path $GuiExe 'GUI release executable'

# Flatten package-gui's staging output into one runnable release directory.
Copy-Item -LiteralPath $CliExe -Destination (Join-Path $Dist 'poemcli.exe') -Force
Copy-Item -LiteralPath $GuiExe -Destination (Join-Path $Dist 'PoemAI.exe') -Force
$BuildReceipt = Join-Path $Root 'target\release\release-runtime-build.json'
if (Test-Path -LiteralPath $BuildReceipt) { Copy-Item -LiteralPath $BuildReceipt -Destination (Join-Path $Dist 'release-runtime-build.json') -Force }
Copy-Item -LiteralPath (Join-Path $Root 'target/release/release-source-inputs.json') -Destination (Join-Path $Dist 'release-source-inputs.json') -Force
Copy-Tree $ResourcesSource (Join-Path $Dist 'resources')

# A file inventory cannot detect incompatible Rust symbols. Load the staged set.
& powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'verify-release-runtime.ps1') -Directory $Dist
if ($LASTEXITCODE -ne 0) { throw 'Release runtime compatibility check failed.' }

# SDK distribution: keep the app-server binary, protocol documentation, a
# GUI-compatible configuration template and runnable multi-language examples
# together so consumers can integrate without the desktop application.
if ($IncludeSdk) {
    New-Item -ItemType Directory -Force -Path $SdkDist | Out-Null
    Copy-Item -LiteralPath $AppServerExe -Destination (Join-Path $SdkDist 'poem-app-server.exe') -Force
    Copy-Item -LiteralPath $EngineHostExe -Destination (Join-Path $SdkDist 'poem-engine-host.exe') -Force
    Copy-Item -LiteralPath $PluginHostExe -Destination (Join-Path $SdkDist 'poem-plugin-host.exe') -Force
    Assert-SdkRuntimeReceipt -Directory $SdkDist -ReceiptPath (Join-Path $Dist 'release-runtime-build.json')
    Copy-Tree (Join-Path $SdkBuildSourceRoot 'crates/poem-plugins/sdk') (Join-Path $SdkDist 'host-api') @()
    Assert-SdkHostApiReceipt -Directory (Join-Path $SdkDist 'host-api') -SourceInputsPath (Join-Path $Dist 'release-source-inputs.json') -ReceiptPath (Join-Path $Dist 'release-runtime-build.json')
    Copy-Item -LiteralPath (Join-Path $Root 'docs\agent-plugin-migration-20261008.md') -Destination (Join-Path $SdkDist 'agent-plugin-migration.md') -Force
    Copy-Tree (Join-Path $Root 'examples\plugins') (Join-Path $SdkDist 'plugin-examples') @('target', 'node_modules')
    # Do not ship local Cargo build products with source examples. They are
    # platform-specific, large, and generated again by the consumer's toolchain.
    Copy-Tree $SdkSource (Join-Path $SdkDist 'example') @('target')
    # Publish a source snapshot alongside the binary SDK. Copy the complete Rust
    # workspace crate tree because poem-app-server, poem-gui-core, poem-config and
    # their internal dependencies are developed and rebuilt together.
    New-Item -ItemType Directory -Force -Path $SdkKernelSourceDist | Out-Null
    Copy-Item -LiteralPath (Join-Path $SdkBuildSourceRoot 'Cargo.toml') -Destination (Join-Path $SdkKernelSourceDist 'Cargo.toml') -Force
    Copy-Item -LiteralPath (Join-Path $SdkBuildSourceRoot 'Cargo.lock') -Destination (Join-Path $SdkKernelSourceDist 'Cargo.lock') -Force
    Copy-Item -LiteralPath (Join-Path $Root 'README.md') -Destination (Join-Path $SdkKernelSourceDist 'README.md') -Force
    Copy-Tree (Join-Path $SdkBuildSourceRoot 'crates') (Join-Path $SdkKernelSourceDist 'crates') @('target', 'node_modules')
    Copy-Tree (Join-Path $SdkBuildSourceRoot 'xtask') (Join-Path $SdkKernelSourceDist 'xtask') @('target')
    Copy-Tree (Join-Path $SdkBuildSourceRoot 'vendor') (Join-Path $SdkKernelSourceDist 'vendor') @('target')
    Copy-Tree (Join-Path $SdkBuildSourceRoot '.cargo') (Join-Path $SdkKernelSourceDist '.cargo') @('target')
    Copy-Item -LiteralPath (Join-Path $Root 'docs\10-reference\protocol.md') -Destination (Join-Path $SdkDist 'protocol.md') -Force
    Copy-Item -LiteralPath (Join-Path $Root 'example\sdk-config.example.json') -Destination (Join-Path $SdkDist 'sdk-config.example.json') -Force
    $SdkManifest = [ordered]@{
        product = 'PoemAI SDK'
        protocol = 'newline-delimited-jsonrpc-2.0'
        runtime = 'poem-app-server.exe'
        agentBridge = 'poem-engine-host.exe'
        pluginHost = 'poem-plugin-host.exe'
        configuration = 'sdk-config.example.json'
        examples = @('example/rust', 'example/python', 'example/c')
        source = [ordered]@{
            root = 'source'
            manifest = 'source/Cargo.toml'
            appServer = 'source/crates/poem-app-server'
            guiCore = 'source/crates/poem-gui-core'
            configuration = 'source/crates/poem-config'
        }
    }
    $SdkManifest | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $SdkDist 'sdk-manifest.json') -Encoding UTF8

}

Assert-Path (Join-Path $Dist 'poemcli.exe') 'CLI release executable'
Assert-Path (Join-Path $Dist 'PoemAI.exe') 'GUI release executable'
Assert-GuiResourceLayout $Dist $ResourcePaths
if (Test-Path -LiteralPath (Join-Path $Dist 'resources\python\.poemai-venv\Scripts\python.exe')) {
    Write-Host '[PoemAI] Release package includes the isolated Python environment.'
}
Assert-Path (Join-Path $Dist 'resources\icons') 'External GUI icons'
Assert-Path (Join-Path $Dist 'resources\language\en-US.json') 'English language pack'
Assert-Path (Join-Path $Dist 'resources\language\zh-CN.json') 'Chinese language pack'
if ($IncludeSdk) {
    Assert-Path (Join-Path $SdkDist 'poem-app-server.exe') 'SDK app-server executable'
    Assert-Path (Join-Path $SdkDist 'example\python\client.py') 'SDK Python example'
    Assert-Path (Join-Path $SdkDist 'example\rust\src\main.rs') 'SDK Rust example'
    Assert-Path (Join-Path $SdkDist 'example\c\client.c') 'SDK C example'
    Assert-Path (Join-Path $SdkKernelSourceDist 'Cargo.toml') 'SDK kernel workspace manifest'
    Assert-Path (Join-Path $SdkKernelSourceDist 'crates\poem-app-server\src\lib.rs') 'SDK app-server source'
    Assert-Path (Join-Path $SdkKernelSourceDist 'crates\poem-gui-core\src\lib.rs') 'SDK shared AI core source'
    Assert-Path (Join-Path $SdkKernelSourceDist 'crates\poem-config\src\lib.rs') 'SDK shared configuration source'
    Assert-Path (Join-Path $SdkKernelSourceDist 'xtask\Cargo.toml') 'SDK workspace task manifest'

}

$Manifest = [ordered]@{
    product = 'PoemAI'
    generatedAtUtc = [DateTime]::UtcNow.ToString('o')
    cli = 'poemcli.exe'
    gui = 'PoemAI.exe'
    runtimeLibraries = @()
    services = [ordered]@{
        executable = 'PoemAI.exe'
        appServer = @('--app-server')
        memoryHttp = @('--memos-http-server')
        agentBridge = @('--engine-host')
        pluginHost = @('--poem-plugin-host-worker')
    }
    sdkIncluded = [bool]$IncludeSdk
    runtimes = [ordered]@{ python = 'host'; nodejs = 'host' }
    resources = $ResourcePaths
}
$Manifest | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $Dist 'release-manifest.json') -Encoding UTF8

# Do not leave package-gui's intermediate nested directories in the final release.
if (Test-Path -LiteralPath $GuiStage) {
    Remove-Item -LiteralPath $GuiStage -Recurse -Force
}

Write-Host ''
Write-Host '[PoemAI] Complete release package ready.'
Write-Host "[PoemAI] Release directory: $Dist"
Write-Host '[PoemAI] Root contains PoemAI.exe, poemcli.exe, resources, and release-manifest.json. Optional SDK: -IncludeSdk.'
