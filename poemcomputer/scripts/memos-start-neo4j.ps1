param([switch]$Stop,[string]$JavaHome='')
$ErrorActionPreference='Stop'
$taskRoot=[IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\.memos-services'))
$taskNeo=Join-Path $taskRoot 'neo4j-community-2026.09.0'
$taskState=Join-Path $taskRoot 'neo4j-instance.json'
if ($Stop) {
    $taskJava=Get-CimInstance Win32_Process | Where-Object {$_.Name -eq 'java.exe' -and $_.CommandLine -and $_.CommandLine.Contains($taskNeo)}
    foreach($taskProcess in $taskJava){Stop-Process -Id $taskProcess.ProcessId}
    if(Test-Path $taskState){
        $taskPrevious=Get-Content $taskState -Raw | ConvertFrom-Json
        $taskWrapper=Get-CimInstance Win32_Process -Filter "ProcessId=$($taskPrevious.wrapper_pid)" -ErrorAction SilentlyContinue
        if($taskWrapper -and $taskWrapper.CommandLine.Contains($taskNeo)){Stop-Process -Id $taskWrapper.ProcessId}
    }
    'Stopped isolated Neo4j instance'
    return
}
if (!(Test-Path -LiteralPath (Join-Path $taskNeo 'bin/neo4j.ps1'))){throw 'Download and extract official Neo4j archive first'}
$taskRunning=Get-CimInstance Win32_Process | Where-Object {$_.Name -eq 'java.exe' -and $_.CommandLine -and $_.CommandLine.Contains($taskNeo)}
if($taskRunning){throw 'Isolated Neo4j is already running; use existing instance state'}
$taskHttpListener=[Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback,0)
$taskBoltListener=[Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback,0)
try {
    $taskHttpListener.Start();$taskBoltListener.Start()
    $taskHttpPort=$taskHttpListener.LocalEndpoint.Port
    $taskBoltPort=$taskBoltListener.LocalEndpoint.Port
} finally {$taskHttpListener.Stop();$taskBoltListener.Stop()}
$taskEndpoint="http://127.0.0.1:$taskHttpPort"
if(!$JavaHome){$JavaHome=$env:JAVA_HOME}
if(!$JavaHome){
    $taskJavaSettings=(& java -XshowSettings:properties -version 2>&1 | Out-String)
    $JavaHome=[regex]::Match($taskJavaSettings,'(?m)^\s*java\.home\s*=\s*(.+)$').Groups[1].Value.Trim()
}
if(!(Test-Path -LiteralPath (Join-Path $JavaHome 'bin/java.exe'))){throw 'Set -JavaHome to a supported JDK'}
$env:JAVA_HOME=$JavaHome
$env:NEO4J_HOME=$taskNeo
$taskPasswordFile=Join-Path $taskRoot 'neo4j-test-password.txt'
if (!(Test-Path $taskPasswordFile)){[IO.File]::WriteAllText($taskPasswordFile,[Guid]::NewGuid().ToString('N'))}
$taskPassword=(Get-Content $taskPasswordFile -Raw).Trim()
@'
server.default_listen_address=127.0.0.1
server.http.enabled=true
server.http.listen_address=127.0.0.1:HTTP_PORT
server.http.advertised_address=127.0.0.1:HTTP_PORT
server.bolt.enabled=true
server.bolt.listen_address=127.0.0.1:BOLT_PORT
server.bolt.advertised_address=127.0.0.1:BOLT_PORT
server.https.enabled=false
server.memory.heap.initial_size=256m
server.memory.heap.max_size=512m
server.memory.pagecache.size=128m
dbms.security.auth_enabled=true
dbms.usage_report.enabled=false
'@.Replace('HTTP_PORT',"$taskHttpPort").Replace('BOLT_PORT',"$taskBoltPort") | Set-Content -Encoding utf8 (Join-Path $taskNeo 'conf/neo4j.conf')
& (Join-Path $taskNeo 'bin/neo4j-admin.ps1') dbms set-initial-password $taskPassword
if($LASTEXITCODE -ne 0){throw 'Neo4j initial authentication setup failed'}
$taskPwsh=(Get-Process -Id $PID).Path
$taskProcess=Start-Process -FilePath $taskPwsh -ArgumentList @('-NoProfile','-File',"`"$(Join-Path $taskNeo 'bin/neo4j.ps1')`"",'console') -WorkingDirectory $taskNeo -WindowStyle Hidden -RedirectStandardOutput (Join-Path $taskRoot 'neo4j-console.log') -RedirectStandardError (Join-Path $taskRoot 'neo4j-console.err.log') -PassThru
[pscustomobject]@{wrapper_pid=$taskProcess.Id;home=$taskNeo;endpoint=$taskEndpoint;bolt_port=$taskBoltPort;user='neo4j';password_file=$taskPasswordFile} | ConvertTo-Json | Set-Content -Encoding utf8 $taskState
[pscustomobject]@{PID=$taskProcess.Id;Endpoint=$taskEndpoint;State=$taskState}
