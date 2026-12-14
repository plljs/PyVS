function Assert-GuiLanguageResources {
    param([Parameter(Mandatory=$true)][string]$GuiDirectory)
    foreach ($Locale in @('zh-CN','en-US')) {
        $Source = Join-Path $GuiDirectory "ui/src/locales/$Locale.json"
        $Resource = Join-Path $GuiDirectory "resources/language/$Locale.json"
        foreach ($File in @($Source,$Resource)) {
            if (-not (Test-Path -LiteralPath $File -PathType Leaf)) { throw "Missing language input: $File" }
            # JSON keys are case-sensitive; ConvertFrom-Json on Windows
            # PowerShell rejects valid locale keys differing only in case.
            & node -e "JSON.parse(require('fs').readFileSync(process.argv[1], 'utf8').replace(/^\uFEFF/,''))" $File
            if ($LASTEXITCODE -ne 0) { throw "Invalid language JSON: $File" }
        }
        if ((Get-FileHash -LiteralPath $Source -Algorithm SHA256).Hash -ne (Get-FileHash -LiteralPath $Resource -Algorithm SHA256).Hash) {
            throw "Language source/resource mismatch for $Locale. Reconcile the translations before building; frontend generation must not modify captured inputs."
        }
    }
}

function Assert-NoBundledExtensions {
    param([string]$ResourceRoot)
    if (Test-Path -LiteralPath (Join-Path $ResourceRoot 'bundled-plugins.json')) {
        throw 'Built-in Skill/MCP inventories are no longer supported. Install extensions through the plugin manager.'
    }
    foreach ($Name in @('skills', 'mcp')) {
        $Path = Join-Path $ResourceRoot $Name
        if ((Test-Path -LiteralPath $Path) -and @(Get-ChildItem -LiteralPath $Path -Force).Count -gt 0) {
            throw "Built-in $Name resources are no longer supported: $Path"
        }
    }
}

function Get-GuiResourcePaths {
    param([string]$GuiDirectory)
    $Config = Get-Content -LiteralPath (Join-Path $GuiDirectory 'tauri.conf.json') -Raw | ConvertFrom-Json
    $Paths = @($Config.bundle.resources)
    if ($Paths.Count -eq 0) { throw 'Tauri resource inventory is empty.' }
    foreach ($Path in $Paths) {
        if ($Path -match '^resources/(skills|mcp)(/|$)' -or $Path -eq 'resources/bundled-plugins.json') {
            throw "Built-in Skill/MCP resources must not be packaged: $Path"
        }
        if ($Path -isnot [string] -or $Path -notmatch '^resources/[A-Za-z0-9._/-]+$' -or $Path.Split('/') -contains '..') {
            throw "Unsupported Tauri resource path: $Path"
        }
    }
    return $Paths
}

function Assert-GuiResourceLayout {
    param([string]$BaseDirectory, [string[]]$ResourcePaths)
    Assert-NoBundledExtensions (Join-Path $BaseDirectory 'resources')
    foreach ($Relative in $ResourcePaths) {
        $ResourcePath = Join-Path $BaseDirectory $Relative
        if (-not (Test-Path -LiteralPath $ResourcePath)) { throw "GUI resource not found: $ResourcePath" }
    }
}

function Get-PackagingNodeRuntime {
    $Node = @(Get-Command node.exe -CommandType Application -ErrorAction Stop)[0].Source
    $Npm = @(Get-Command npm.cmd -CommandType Application -ErrorAction Stop)[0].Source
    $NpmCli = Join-Path (Split-Path -Parent $Npm) 'node_modules\npm\bin\npm-cli.js'
    if (-not (Test-Path -LiteralPath $NpmCli -PathType Leaf)) { throw "Host npm CLI not found: $NpmCli" }
    return @{ Node = $Node; NpmCli = $NpmCli }
}
