param([string]$LogPrefix='20261016-real-services')
$ErrorActionPreference='Stop'
$taskWorkspace=[IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$taskRoot=Join-Path $taskWorkspace '.memos-services'
$taskInstance=Get-Content (Join-Path $taskRoot 'neo4j-instance.json') -Raw | ConvertFrom-Json
$env:MEMOS_NEO4J_ACCEPTANCE_ENDPOINT=$taskInstance.endpoint
$env:MEMOS_NEO4J_ACCEPTANCE_USER=$taskInstance.user
$env:MEMOS_NEO4J_ACCEPTANCE_PASSWORD=(Get-Content -LiteralPath $taskInstance.password_file -Raw).Trim()
$env:MEMOS_REDIS_ACCEPTANCE_HOST='127.0.0.1'
$env:MEMOS_REDIS_ACCEPTANCE_PORT='26379'
$env:MEMOS_REDIS_ACCEPTANCE_PASSWORD=(Get-Content (Join-Path $taskRoot 'redis-linux/password.txt') -Raw).Trim()
$taskRedisScript=Join-Path $PSScriptRoot 'memos-start-redis.sh'
$env:MEMOS_REDIS_ACCEPTANCE_WSL_SCRIPT=(& wsl.exe -d Ubuntu -- wslpath -a $taskRedisScript.Replace('\','/') | Out-String).Trim()
if($LASTEXITCODE -ne 0 -or !$env:MEMOS_REDIS_ACCEPTANCE_WSL_SCRIPT.StartsWith('/')){throw 'Cannot resolve isolated WSL Redis script'}
$taskDeadline=[DateTime]::UtcNow.AddSeconds(45)
while($true){
    try {$taskVersion=Invoke-RestMethod -Uri $taskInstance.endpoint -TimeoutSec 3; break}
    catch {if([DateTime]::UtcNow -ge $taskDeadline){throw};Start-Sleep -Milliseconds 250}
}
Write-Output "Real Neo4j $($taskVersion.neo4j_version) $($taskVersion.neo4j_edition)"
function Invoke-Acceptance {
    param([string]$taskPackage,[string]$taskFilter,[string]$taskLog,[switch]$taskSerial)
    $taskCommand=@('test','-p',$taskPackage,$taskFilter,'--lib','--offline','--','--ignored','--nocapture')
    if($taskSerial){$taskCommand+='--test-threads=1'}
    & cargo @taskCommand *> $taskLog
    if($LASTEXITCODE -ne 0){throw "Acceptance failed: $taskFilter; see $taskLog"}
    Write-Output "Passed: $taskFilter; $taskLog"
}
Push-Location $taskWorkspace
try {
    $taskLogs=Join-Path $taskWorkspace 'docs/memos-migration'
    Invoke-Acceptance 'poem-api' 'memos_neo4j::acceptance' (Join-Path $taskLogs "$LogPrefix-neo4j.log")
    Invoke-Acceptance 'poem-cli' 'real_neo4j_organizer' (Join-Path $taskLogs "$LogPrefix-tree.log")
    # Redis restart acceptance is intentionally serial with every other Redis test.
    Invoke-Acceptance 'poem-api' 'memos_redis_streams::acceptance' (Join-Path $taskLogs "$LogPrefix-redis.log") -taskSerial
    Invoke-Acceptance 'poem-cli' 'real_redis_durable_queue' (Join-Path $taskLogs "$LogPrefix-worker.log")
} finally {Pop-Location}
