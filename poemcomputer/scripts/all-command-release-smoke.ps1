param([string]$Executable = (Join-Path (Split-Path $PSScriptRoot -Parent) 'dist\poemcli.exe'))
$ErrorActionPreference = 'Stop'
$workspaceRoot = Split-Path $PSScriptRoot -Parent
$runRoot = Join-Path $workspaceRoot ('artifacts\all-command-smoke-' + [guid]::NewGuid().ToString('N'))
$configRoot = Join-Path $runRoot 'config'
$bundleRoot = Join-Path $runRoot 'resources'
New-Item -ItemType Directory -Path $runRoot,$configRoot,$bundleRoot -Force | Out-Null
$previousConfig = $env:POEM_CONFIG_DIR
$previousBundle = $env:POEMAI_BUNDLE_ROOT
$cases = @(
    @{name='version'; arguments=@('--version'); code=0},
    @{name='tui-version'; arguments=@('--tui','--version'); code=0},
    @{name='goal-status'; arguments=@('goal','status'); code=0},
    @{name='goal-help'; arguments=@('goal','--help'); code=0},
    @{name='compose-missing-agent'; arguments=@('compose','--agents','nonexistent-agent','verify'); code=1},
    @{name='resume-missing'; arguments=@('resume','nonexistent-session'); code=1},
    @{name='config-first-local'; arguments=@('config','set','model','smoke-model','--source','local'); code=0},
    @{name='config-reload'; arguments=@('config','get','model'); code=0},
    @{name='mcp-extra-argument'; arguments=@('mcp','tools','ignored'); code=2},
    @{name='login-missing-value'; arguments=@('login','--api-key'); code=2},
    @{name='import-missing-file'; arguments=@('import','nonexistent-bundle.json'); code=1},
    @{name='memory-invalid-ttl'; arguments=@('memory','put','key','value','--ttl','invalid'); code=2}
)
$results = @()
try {
    $env:POEM_CONFIG_DIR = $configRoot
    $env:POEMAI_BUNDLE_ROOT = $bundleRoot
    Push-Location $runRoot
    try {
        foreach ($case in $cases) {
            $arguments = $case.arguments
            $output = & $Executable @arguments 2>&1 | Out-String
            $code = $LASTEXITCODE
            $logPath = Join-Path $runRoot ($case.name + '.log')
            $output | Set-Content -LiteralPath $logPath
            $results += [pscustomobject]@{name=$case.name;exitCode=$code;expectedExitCode=$case.code;log=$logPath;passed=($code -eq $case.code)}
        }
        $settings = Get-Content -LiteralPath (Join-Path $runRoot '.poem\settings.local.json') -Raw | ConvertFrom-Json
        if ($settings.api.model -ne 'smoke-model') { throw 'Local configuration did not persist the model' }
        $reload = Get-Content -LiteralPath (Join-Path $runRoot 'config-reload.log') -Raw
        if ($reload -notmatch 'smoke-model') { throw 'New CLI process did not reload the model' }
    } finally { Pop-Location }
} finally {
    $env:POEM_CONFIG_DIR = $previousConfig
    $env:POEMAI_BUNDLE_ROOT = $previousBundle
}
$results | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $workspaceRoot 'artifacts\all-command-release-smoke.json')
if ($results | Where-Object { -not $_.passed }) { throw 'Release smoke test failed; see artifacts/all-command-release-smoke.json' }
Write-Output "PASS $($results.Count) release command cases; isolated workspace: $runRoot"

exit 0
