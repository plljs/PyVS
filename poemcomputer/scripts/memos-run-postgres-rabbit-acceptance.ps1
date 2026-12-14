param([string]$LogPrefix='20261016-native-storage')
$ErrorActionPreference='Stop'
$taskWorkspace=[IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
Push-Location $taskWorkspace
try {
    $taskCases=@(
        @('poem-api','postgres_real_service','postgres'),
        @('poem-api','postgres_real_process_kill','postgres-process-kill'),
        @('poem-api','postgres_real_cancellation_races','postgres-cancel-races'),
        @('poem-cli','postgres_real_optimizer','postgres-optimizer'),
        @('poem-cli','postgres_real_cube_factory_mos_lifecycle_and_embedding_search','postgres-cube'),
        @('poem-api','real_broker_confirms_returns_routes_consumption_and_reconnect','rabbit')
    )
    foreach($taskCase in $taskCases){
        $taskLog=Join-Path $taskWorkspace "docs/memos-migration/$LogPrefix-$($taskCase[2]).log"
        & cargo test -p $taskCase[0] $taskCase[1] --lib --offline -- --ignored --nocapture *> $taskLog
        if($LASTEXITCODE -ne 0){throw "Acceptance failed; see $taskLog"}
        $taskResults=Select-String -LiteralPath $taskLog -Pattern 'test result: ok\. [1-9][0-9]* passed; 0 failed'
        if(!$taskResults){throw "Acceptance did not execute a passing test; see $taskLog"}
        Write-Output "Passed: $($taskCase[1]); $taskLog"
    }
} finally {Pop-Location}
