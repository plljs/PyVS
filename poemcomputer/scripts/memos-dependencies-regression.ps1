$ErrorActionPreference = 'Stop'
$workspace = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$testRoot = Join-Path ([IO.Path]::GetTempPath()) ('memos-dependencies-regression-' + [guid]::NewGuid().ToString('N'))
foreach ($relative in @('scripts/memos-local-services.ps1','dist/memos-local-services.ps1')) {
    $scriptPath = Join-Path $workspace $relative
    $parseTokens = $null; $parseErrors = $null
    [void][Management.Automation.Language.Parser]::ParseFile($scriptPath, [ref]$parseTokens, [ref]$parseErrors)
    if ($parseErrors.Count) { throw ($parseErrors | Out-String) }
    # No service flags: even nonexistent binaries must not trigger startup,
    # port allocation, credential creation, or any service data directory.
    $output = & powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $scriptPath -Action start -Root (Join-Path $testRoot 'missing-binaries') -DataRoot (Join-Path $testRoot 'state')
    if ($LASTEXITCODE -ne 0) { throw "$relative did not accept the all-disabled default" }
    $result = $output | ConvertFrom-Json
    if ($result.status -ne 'disabled' -or @($result.services).Count -ne 0) { throw "Unexpected default service plan from $relative" }
    if (Test-Path -LiteralPath $testRoot) { throw "Disabled startup unexpectedly created files under $testRoot" }
    Write-Output "PASS $relative : valid syntax; all-disabled startup spawns no services and creates no state."
}
