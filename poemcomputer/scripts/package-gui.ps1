[CmdletBinding()]
param(
    [string]$PythonHome = $env:POEMAI_PYTHON_HOME,
    [string]$Wheelhouse = $env:POEMAI_PYTHON_WHEELHOUSE,
    [switch]$Offline,
    [switch]$SkipPython,
    [switch]$SkipFrontend,
    [switch]$SkipTauri,
    [switch]$IncludeSdk,
    [switch]$ValidateOnly
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$GuiDir = Join-Path $Root 'crates\poem-gui'
$UiDir = Join-Path $GuiDir 'ui'
$ResourcesDir = Join-Path $GuiDir 'resources'
$IconsSource = Join-Path $GuiDir 'icons'
$LanguageSource = Join-Path $UiDir 'src\locales'
$IconsTarget = Join-Path $ResourcesDir 'icons'
$LanguageTarget = Join-Path $ResourcesDir 'language'
$PythonTarget = Join-Path $ResourcesDir 'python'
$Requirements = Join-Path $ResourcesDir 'python-requirements.txt'
$DistDir = Join-Path $Root 'dist\gui'
$PortableDir = Join-Path $DistDir 'portable'
$GuiExe = Join-Path $Root 'target\release\poem-gui-app.exe'
. (Join-Path $PSScriptRoot 'gui-resource-layout.ps1')
$ResourcePaths = @(Get-GuiResourcePaths $GuiDir)

function Assert-Path {
    param([string]$Path, [string]$Label)
    if (-not (Test-Path -LiteralPath $Path)) {
        throw "$Label not found: $Path"
    }
}

function Invoke-Checked {
    param([scriptblock]$Action, [string]$Label)
    & $Action
    if ($LASTEXITCODE -ne 0) {
        throw "$Label failed with exit code $LASTEXITCODE"
    }
}

function Copy-Tree {
    param([string]$Source, [string]$Destination)
    New-Item -ItemType Directory -Force -Path $Destination | Out-Null
    & robocopy $Source $Destination /E /COPY:DAT /DCOPY:DAT /R:2 /W:1 /NFL /NDL /NJH /NJS /NP
    if ($LASTEXITCODE -ge 8) {
        throw "Failed to copy $Source to $Destination (robocopy exit $LASTEXITCODE)"
    }
}

function Copy-FileWithRetry {
    param([string]$Source, [string]$Destination)
    $lastError = $null
    for ($attempt = 1; $attempt -le 8; $attempt++) {
        try {
            Copy-Item -LiteralPath $Source -Destination $Destination -Force -ErrorAction Stop
            return
        } catch {
            $lastError = $_
            if ($attempt -lt 8) { Start-Sleep -Milliseconds (250 * $attempt) }
        }
    }
    throw "Unable to replace language resource '$Destination'. Close PoemAI/GUI processes and retry. Last error: $($lastError.Exception.Message)"
}

function Get-RelativePathCompat {
    param([string]$BasePath, [string]$TargetPath)
    $base = (Resolve-Path -LiteralPath $BasePath).Path
    $target = (Resolve-Path -LiteralPath $TargetPath).Path
    if (-not $base.EndsWith('\')) { $base += '\' }
    $baseUri = [Uri]::new($base)
    $targetUri = [Uri]::new($target)
    return [Uri]::UnescapeDataString($baseUri.MakeRelativeUri($targetUri).ToString()).Replace('/', '\')
}

function Prune-BundledPython {
    Assert-Path (Join-Path $PythonTarget 'python.exe') 'Bundled Python executable before pruning'
    # These files are useful for development but never loaded by PoemPPT.
    foreach ($Prune in @('Doc', 'include', 'libs', 'tcl', 'Tools')) {
        $PrunePath = Join-Path $PythonTarget $Prune
        if (Test-Path -LiteralPath $PrunePath) { Remove-Item -LiteralPath $PrunePath -Recurse -Force -ErrorAction SilentlyContinue }
    }
    $PruneFiles = Get-ChildItem -LiteralPath $PythonTarget -Recurse -File -ErrorAction SilentlyContinue
    foreach ($File in @($PruneFiles)) {
        if ($File.Name -like '*.pdb' -or $File.Name -like '*_d.dll' -or $File.Name -like '*_d.pyd' -or $File.Name -like '*_d.exe') {
            Remove-Item -LiteralPath $File.FullName -Force -ErrorAction SilentlyContinue
        }
    }
    Assert-Path (Join-Path $PythonTarget 'python.exe') 'Bundled Python executable after pruning'
}

function Get-RuntimeRequirementFiles {
    $roots = @((Join-Path $ResourcesDir 'skills'))
    return @(Get-ChildItem -Path $roots -Recurse -File -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -in @('requirements.txt', 'requirements-runtime.txt') } |
        Sort-Object FullName -Unique)
}

function Install-BundledPythonEnvironment {
    param([string]$RuntimePython)
    $PythonRoot = Split-Path -Parent $RuntimePython
    $VenvRoot = Join-Path $PythonRoot '.poemai-venv'
    $VenvPython = Join-Path $VenvRoot 'Scripts\python.exe'
    if (-not (Test-Path -LiteralPath $VenvPython)) {
        Write-Host "[PoemAI] Creating isolated bundled Python environment at $VenvRoot"
        Invoke-Checked { & $RuntimePython -m venv $VenvRoot } 'Bundled Python virtual environment creation'
    }
    Assert-Path $VenvPython 'Bundled Python virtual environment executable'
    Invoke-Checked { & $VenvPython -m pip install --disable-pip-version-check --no-warn-script-location --upgrade pip setuptools wheel } 'Bundled Python venv bootstrap'
    $VenvPipArgs = @('-m', 'pip', 'install', '--disable-pip-version-check', '--no-warn-script-location')
    if ($Offline) {
        $VenvPipArgs += @('--no-index', '--find-links', $Wheelhouse)
    } else {
        $VenvPipArgs += '--no-cache-dir'
    }
    $VenvPipArgs += @('-r', $Requirements)
    Invoke-Checked { & $VenvPython @VenvPipArgs } 'Bundled Python venv dependency install'
    Invoke-Checked { & $VenvPython -m pip check } 'Bundled Python venv dependency check'
    Invoke-Checked { & $VenvPython -c "import mcp, PIL, pptx, requests, pydantic, win32com.client; print('PoemAI bundled Python environment ready')" } 'Bundled Python venv import check'
}

function Install-BundledExtensionPythonDependencies {
    param([string]$RuntimePython)
    $Files = @(Get-RuntimeRequirementFiles)
    foreach ($File in $Files) {
        $PipInstallArgs = @('-m', 'pip', 'install', '--disable-pip-version-check', '--no-warn-script-location')
        if ($Offline) { $PipInstallArgs += @('--no-index', '--find-links', (Resolve-Path -LiteralPath $Wheelhouse).Path) } else { $PipInstallArgs += '--no-cache-dir' }
        $PipInstallArgs += @('-r', $File.FullName)
        Write-Host "[PoemAI] Installing extension Python dependencies: $($File.FullName)"
        Invoke-Checked { & $RuntimePython @PipInstallArgs } "Python dependency install for $($File.FullName)"
    }
    Invoke-Checked { & $RuntimePython -m pip check } 'Bundled extension Python dependency check'
}

function Sync-UiResources {
    New-Item -ItemType Directory -Force -Path $IconsTarget, $LanguageTarget | Out-Null
    if (Test-Path -LiteralPath $IconsSource) {
        Get-ChildItem -LiteralPath $IconsSource -Recurse -File | Where-Object { $_.Extension -in '.svg', '.png', '.ico' } |
            ForEach-Object {
                $relative = Get-RelativePathCompat $IconsSource $_.FullName
                $destination = Join-Path $IconsTarget $relative
                New-Item -ItemType Directory -Force -Path (Split-Path -Parent $destination) | Out-Null
                Copy-Item -LiteralPath $_.FullName -Destination $destination -Force
            }
    }
    foreach ($Locale in @('en-US.json', 'zh-CN.json')) {
        Assert-Path (Join-Path $LanguageSource $Locale) "Language pack $Locale"
        Copy-FileWithRetry -Source (Join-Path $LanguageSource $Locale) -Destination (Join-Path $LanguageTarget $Locale)
    }
}

function Stage-BundledPython {
    if ($Offline) {
        if ([string]::IsNullOrWhiteSpace($Wheelhouse)) {
            throw '-Offline requires -Wheelhouse or POEMAI_PYTHON_WHEELHOUSE to point to a wheel directory.'
        }
        Assert-Path $Wheelhouse 'Python wheelhouse'
        $Wheelhouse = (Resolve-Path -LiteralPath $Wheelhouse).Path
    }

    $UseExistingRuntime = [string]::IsNullOrWhiteSpace($PythonHome)
    $SourceHome = if ($UseExistingRuntime) { $PythonTarget } else { (Resolve-Path $PythonHome).Path }
    # A previous release build may have staged a complete runtime under target/release.
    # Reuse it automatically when the source resources directory was pruned.
    if ($UseExistingRuntime -and -not (Test-Path -LiteralPath (Join-Path $SourceHome 'python.exe'))) {
        $ReleaseRuntime = Join-Path $Root 'target\release\resources\python'
        if (Test-Path -LiteralPath (Join-Path $ReleaseRuntime 'python.exe')) {
            Write-Host "[PoemAI] Reusing bundled Python from $ReleaseRuntime"
            $SourceHome = $ReleaseRuntime
            $UseExistingRuntime = $false
        }
    }
    $SourcePython = Join-Path $SourceHome 'python.exe'
    if (-not (Test-Path -LiteralPath $SourcePython)) {
        if ($UseExistingRuntime) {
            throw "Bundled Python runtime was not found: $SourcePython. Install CPython 3.12 x64 into crates\\poem-gui\\resources\\python, or pass -PythonHome with a source installation."
        }
        throw "python.exe was not found under POEMAI_PYTHON_HOME: $SourceHome"
    }
    Assert-Path (Join-Path $SourceHome 'Lib') 'CPython standard library'
    Assert-Path (Join-Path $SourceHome 'DLLs') 'CPython DLL directory'
    if (-not $UseExistingRuntime -and ([IO.Path]::GetFullPath($SourceHome)).TrimEnd('\\') -eq ([IO.Path]::GetFullPath($PythonTarget)).TrimEnd('\\')) {
        throw 'POEMAI_PYTHON_HOME must point to a separate source CPython installation, not crates\\poem-gui\\resources\\python.'
    }
    $Probe = (& $SourcePython -c "import struct, sys; print('{}.{}.{}|{}bit|{}|{}'.format(sys.version_info.major, sys.version_info.minor, sys.version_info.micro, struct.calcsize('P') * 8, sys.prefix, sys.base_prefix))").Trim()
    if ($LASTEXITCODE -ne 0) {
        throw "Unable to inspect Python at $SourcePython"
    }
    $ProbeParts = $Probe -split '\|', 4
    $Version = $ProbeParts[0]
    $PointerSize = $ProbeParts[1]
    $Prefix = $ProbeParts[2]
    $BasePrefix = $ProbeParts[3]
    if (-not $Version.StartsWith('3.12.') -or $PointerSize -ne '64bit') {
        throw "PoemPPT requires CPython 3.12 x64. Detected: $Probe"
    }
    if ([IO.Path]::GetFullPath($Prefix).TrimEnd('\') -ne [IO.Path]::GetFullPath($BasePrefix).TrimEnd('\')) {
        throw "Python runtime is a virtual environment. Use a full CPython 3.12 x64 installation: $SourceHome"
    }

    if (-not $UseExistingRuntime) {
        Write-Host "[PoemAI] Staging bundled Python $Version from $SourceHome"
        if (Test-Path -LiteralPath $PythonTarget) {
            Remove-Item -LiteralPath $PythonTarget -Recurse -Force
        }
        Copy-Tree $SourceHome $PythonTarget
    }
    else {
        Write-Host "[PoemAI] Using bundled Python $Version from $PythonTarget"
    }

    $RuntimePython = Join-Path $PythonTarget 'python.exe'
    Invoke-Checked { & $RuntimePython -m pip --version } 'Bundled Python pip verification'
    if ($Offline) {
        $BootstrapArgs = @('-m', 'pip', 'install', '--disable-pip-version-check', '--no-warn-script-location', '--no-index', '--find-links', (Resolve-Path -LiteralPath $Wheelhouse).Path, '--upgrade', 'pip', 'setuptools', 'wheel')
        Invoke-Checked { & $RuntimePython @BootstrapArgs } 'Bundled Python offline bootstrap'
    }
    else {
        Invoke-Checked { & $RuntimePython -m pip install --disable-pip-version-check --no-warn-script-location --upgrade pip setuptools wheel } 'Bundled Python bootstrap'
    }
    $PipArgs = @('-m', 'pip', 'install', '--disable-pip-version-check', '--no-warn-script-location')
    if ($Offline) {
        $PipArgs += @('--no-index', '--find-links', $Wheelhouse)
    }
    else {
        $PipArgs += '--no-cache-dir'
    }
    $PipArgs += @('-r', $Requirements)
    $BaseEnvironmentReady = $true
    try {
        Invoke-Checked { & $RuntimePython @PipArgs } 'Bundled Python dependency install'
        Invoke-Checked { & $RuntimePython -m pip check } 'Bundled Python dependency check'
        Invoke-Checked { & $RuntimePython -c "import mcp, PIL, pptx, requests, pydantic, win32com.client; print('PoemAI bundled Python runtime ready')" } 'Bundled Python import check'
    }
    catch {
        $BaseEnvironmentReady = $false
        Write-Host "[PoemAI] Base Python dependency set conflicted; using isolated venv instead: $($_.Exception.Message)"
    }
    if (-not $BaseEnvironmentReady) {
        Install-BundledPythonEnvironment $RuntimePython
    }
}

Write-Host "[PoemAI] Workspace: $Root"
Write-Host "[PoemAI] Distribution: $DistDir"
if ($ValidateOnly) {
    Assert-GuiResourceLayout $GuiDir $ResourcePaths
    $null = Get-PackagingNodeRuntime
    Write-Host '[PoemAI] GUI resource and host Node.js preflight passed.'
    exit 0
}
Sync-UiResources
Assert-Path $ResourcesDir 'PoemPPT resources directory'
Assert-GuiResourceLayout $GuiDir $ResourcePaths
Assert-Path $LanguageTarget 'External language resources'
Assert-Path $IconsTarget 'External icon resources'


Write-Host '[PoemAI] Python and Node.js are resolved from the host environment.'
if (-not $SkipFrontend) {
    if (-not (Test-Path -LiteralPath (Join-Path $UiDir 'node_modules'))) {
        Push-Location $UiDir
        try { Invoke-Checked { & npm.cmd install } 'Frontend dependency install' } finally { Pop-Location }
    }
    Push-Location $UiDir
    try { Invoke-Checked { & npm.cmd run build } 'Frontend build' } finally { Pop-Location }
}

if (-not $SkipTauri) {
    & (Join-Path $PSScriptRoot 'build-release-runtime.ps1') -IncludeSdk:$IncludeSdk -Offline:$Offline
}
$RuntimeReceiptPath = Join-Path $Root 'target\release\release-runtime-build.json'
if (Test-Path -LiteralPath $RuntimeReceiptPath) {
    $RuntimeReceipt = Get-Content -LiteralPath $RuntimeReceiptPath -Raw | ConvertFrom-Json
    if ($RuntimeReceipt.PSObject.Properties['sourceRoot']) {
        $FrozenResourceRoot = [IO.Path]::GetFullPath([string]$RuntimeReceipt.sourceRoot)
        if (-not $FrozenResourceRoot.StartsWith($Root+'\artifacts\',[StringComparison]::OrdinalIgnoreCase)) { throw 'Release resource snapshot is outside this workspace artifacts directory.' }
        $ResourcesDir = Join-Path $FrozenResourceRoot 'crates\poem-gui\resources'
        Assert-Path $ResourcesDir 'Verified release snapshot resources'
    }
}
# Validate even -SkipTauri: cached runtime files may come from different graphs.
& powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'verify-release-runtime.ps1') -Directory (Join-Path $Root 'target\release')
if ($LASTEXITCODE -ne 0) { throw 'Release runtime compatibility check failed.' }

if (-not (Test-Path -LiteralPath $GuiExe)) {
    throw "GUI executable was not generated: $GuiExe"
}

# Tauri's debug executable lives under target\debug. Reject an accidentally
# copied debug binary and make the expected profile visible in the package log.
$ReleaseTarget = [IO.Path]::GetFullPath((Join-Path $Root 'target\release'))
$ResolvedGuiExe = (Resolve-Path -LiteralPath $GuiExe).Path
if (-not $ResolvedGuiExe.StartsWith($ReleaseTarget + '\', [StringComparison]::OrdinalIgnoreCase)) {
    throw "GUI executable is not from the release target: $ResolvedGuiExe"
}
Write-Host "[PoemAI] Verified optimized GUI executable: $ResolvedGuiExe"

if (Test-Path -LiteralPath $DistDir) {
    $Removed = $false
    for ($Attempt = 1; $Attempt -le 5; $Attempt++) {
        try {
            Remove-Item -LiteralPath $DistDir -Recurse -Force -ErrorAction Stop
            $Removed = $true
            break
        } catch {
            if ($Attempt -eq 5) {
                throw "Unable to remove previous GUI distribution '$DistDir' after $Attempt attempts: $($_.Exception.Message)"
            }
            Write-Warning "Previous GUI distribution is temporarily locked; retrying cleanup ($Attempt/5)."
            Start-Sleep -Milliseconds 750
        }
    }
    if (-not $Removed -and (Test-Path -LiteralPath $DistDir)) {
        throw "Previous GUI distribution cleanup did not complete: $DistDir"
    }
}
New-Item -ItemType Directory -Force -Path $PortableDir | Out-Null
Copy-Item -LiteralPath $GuiExe -Destination (Join-Path $PortableDir 'PoemAI.exe') -Force
& powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'verify-release-runtime.ps1') -Directory $PortableDir -GuiOnly
if ($LASTEXITCODE -ne 0) { throw 'Portable GUI runtime compatibility check failed.' }
$BuildReceipt = Join-Path $Root 'target\release\release-runtime-build.json'
if (Test-Path -LiteralPath $BuildReceipt) { Copy-Item -LiteralPath $BuildReceipt -Destination (Join-Path $PortableDir 'release-runtime-build.json') -Force }
Copy-Tree $ResourcesDir (Join-Path $PortableDir 'resources')
Assert-GuiResourceLayout $PortableDir $ResourcePaths
if (Test-Path -LiteralPath (Join-Path $PortableDir 'resources\python\.poemai-venv\Scripts\python.exe')) {
    Write-Host '[PoemAI] Portable package includes the isolated Python environment.'
}

$Manifest = [ordered]@{
    product = 'PoemAI'
    generatedAtUtc = [DateTime]::UtcNow.ToString('o')
    executable = 'PoemAI.exe'
    runtimeLibraries = @()
    serviceModes = @('--app-server', '--memos-http-server', '--engine-host')
    resources = $ResourcePaths
}
$Manifest | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $PortableDir 'runtime-manifest.json') -Encoding UTF8

Write-Host ''
Write-Host '[PoemAI] GUI package complete.'
Write-Host "[PoemAI] Portable runtime: $PortableDir"
Write-Host '[PoemAI] The portable directory includes the Tauri resource inventory; Python/Node.js come from the host.'

