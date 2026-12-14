[CmdletBinding()]
param(
  [ValidateSet('start','stop','status','clean')][string]$Action='start',
  [string]$Root,
  [string]$DataRoot,
  [switch]$Redis,[switch]$Postgres,[switch]$Neo4j,[switch]$RabbitMq,[switch]$Qdrant,[switch]$Yes
)
$ErrorActionPreference='Stop'; Set-StrictMode -Version Latest
$scriptRoot=Split-Path -Parent $MyInvocation.MyCommand.Path
if([string]::IsNullOrWhiteSpace($Root)){$Root=Join-Path $scriptRoot 'services'}
if([string]::IsNullOrWhiteSpace($DataRoot)){$DataRoot=Join-Path $env:LOCALAPPDATA 'PoemAI\memos-services'}
$Root=[IO.Path]::GetFullPath($Root);$DataRoot=[IO.Path]::GetFullPath($DataRoot)
$statePath=Join-Path $DataRoot 'services.json';$lockPath=Join-Path $DataRoot 'instance.lock'
function Read-State { if(Test-Path $statePath){return (Get-Content -Raw $statePath|ConvertFrom-Json)};return [pscustomobject]@{instance_id='';services=@()} }
function Write-State($s){$s|ConvertTo-Json -Depth 10|Set-Content -Encoding UTF8 $statePath}
function New-Password { $b=New-Object byte[] 32;$rng=[Security.Cryptography.RandomNumberGenerator]::Create();try{$rng.GetBytes($b)}finally{$rng.Dispose()};[Convert]::ToBase64String($b).TrimEnd('=').Replace('+','a').Replace('/','b') }
function Get-FreePort([int]$preferred,[int]$offset){for($p=$preferred+$offset;$p -lt $preferred+$offset+300;$p++){ $listener=$null;try{$listener=[Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback,$p);$listener.Start();$listener.Stop();return $p}catch{if($listener){$listener.Stop()}}};throw 'Could not reserve a free loopback port' }
function Test-Tcp([int]$port){$c=$null;try{$c=[Net.Sockets.TcpClient]::new();$t=$c.ConnectAsync('127.0.0.1',$port);return ($t.Wait(400) -and $c.Connected)}catch{return $false}finally{if($c){$c.Dispose()}}}
function Test-OwnedProcess($item){try{$p=Get-CimInstance Win32_Process -Filter "ProcessId=$([int]$item.pid)" -ErrorAction Stop;if(!$p -or !$p.CommandLine -or !$item.process_marker){return $false};$canonical=$item.executable.Replace('/','\');$hasImage=$p.CommandLine.IndexOf($canonical,[StringComparison]::OrdinalIgnoreCase)-ge 0;$hasMarker=$p.CommandLine.IndexOf([string]$item.process_marker,[StringComparison]::OrdinalIgnoreCase)-ge 0;return $hasImage -and $hasMarker}catch{return $false}}
function Stop-State($s){$remaining=@();foreach($item in @($s.services)){try{switch($item.name){redis {$cli=Join-Path $Root 'redis\redis-cli.exe';if(Test-Path $cli){& $cli -h 127.0.0.1 -p ([int]$item.port) -a (Get-Content -Raw $item.credential_file).Trim() shutdown save 2>$null}} postgres {$ctl=Join-Path $Root 'postgres\bin\pg_ctl.exe';if(Test-Path $ctl){& $ctl -D $item.data -m fast -w stop 2>$null}} neo4j {$neo=Join-Path $Root 'neo4j\bin\neo4j.ps1';if(Test-Path $neo){$env:NEO4J_CONF=Split-Path $item.config;$env:JAVA_HOME=Join-Path $Root 'java';$env:NEO4J_HOME=Split-Path (Split-Path $neo); & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $neo stop 2>$null}} rabbitmq {$ctl=Join-Path $Root 'rabbitmq\sbin\rabbitmqctl.bat';if(Test-Path $ctl){$env:ERLANG_HOME=Join-Path $Root 'erlang';$env:ERL_EPMD_PORT=[string]$item.epmd_port;$env:RABBITMQ_NODENAME=$item.node;$env:RABBITMQ_ERLANG_COOKIE=(Get-Content -Raw $item.credential_file).Trim(); & $ctl stop 2>$null}}}}catch{};if(Test-OwnedProcess $item){Stop-Process -Id ([int]$item.pid) -Force -ErrorAction SilentlyContinue};$activePorts=@($item.port,$item.bolt_port,$item.grpc_port)|Where-Object{$_};$stillListening=@($activePorts|Where-Object{Test-Tcp ([int]$_)});if($stillListening.Count){Write-Warning "Could not confirm $($item.name) shutdown on ports $($stillListening -join ', '); preserving service state";$remaining+=,$item}};$s.services=$remaining;Write-State $s;if($remaining.Count -eq 0){Remove-Item -LiteralPath (Join-Path $DataRoot 'memos-local-config.json') -Force -ErrorAction SilentlyContinue;Remove-Item -LiteralPath (Join-Path $DataRoot 'endpoints.json') -Force -ErrorAction SilentlyContinue}}
function Write-RedisConfig($path,$port,$dir,$password){@("bind 127.0.0.1","protected-mode yes","port $port","requirepass $password","dir `"$dir`"",'appendonly yes','appendfsync everysec','save ""')|Set-Content -Encoding ASCII $path}
function Wait-Healthy($name,$port,$proc){$deadline=(Get-Date).AddSeconds(35);do{if($name -ne 'postgres' -and $proc.HasExited){throw "$name exited during startup (code $($proc.ExitCode))"};if(Test-Tcp $port){return};Start-Sleep -Milliseconds 250}while((Get-Date)-lt $deadline);throw "$name did not listen on 127.0.0.1:$port"}
# 将文件 ACL 收紧到当前用户（只读/写，去掉继承）；失败只警告，不中断服务启动。
function Set-OwnerOnlyAcl($path){
 try{
  & icacls.exe $path /inheritance:r /grant:r "$($env:USERNAME):(R,W)" | Out-Null
  if($LASTEXITCODE -ne 0){Write-Warning "Could not restrict ACL on ${path} (icacls exit $LASTEXITCODE)"}
 }catch{Write-Warning "Could not restrict ACL on ${path}: $($_.Exception.Message)"}
}
function Read-ServiceCredential($name,$dir){
  $path=Join-Path $dir 'credential.txt'
  if(!(Test-Path -LiteralPath $path)){
    $markers=@{postgres='pgdata\PG_VERSION';neo4j='data\databases\system';rabbitmq='mnesia'}
    if($markers.ContainsKey($name) -and (Test-Path -LiteralPath (Join-Path $dir $markers[$name]))){throw "$name has existing data but credential.txt is missing; restore the original credential before starting. Existing data was preserved."}
    [IO.File]::WriteAllText($path,(New-Password),[Text.Encoding]::UTF8)
  }
  $password=(Get-Content -Raw -LiteralPath $path).Trim()
  if([string]::IsNullOrWhiteSpace($password)){throw "$name credential.txt is empty; restore the original credential"}
  return $password
}
function Confirm-Healthy($name,$item){
  switch($name){
    redis {$cli=Join-Path $Root 'redis\redis-cli.exe';if(!(Test-Path $cli)){throw 'Redis health checker missing'};$reply=& $cli -h 127.0.0.1 -p ([int]$item.port) -a (Get-Content -Raw $item.credential_file).Trim() ping 2>$null;if($LASTEXITCODE -ne 0 -or $reply -notmatch 'PONG'){throw 'Redis authentication health check failed'}}
    postgres {
      $psql=Join-Path $Root 'postgres\bin\psql.exe';if(!(Test-Path $psql)){throw 'PostgreSQL psql.exe missing from bundled runtime'}
      $previous=$env:PGPASSWORD
      try{$env:PGPASSWORD=(Get-Content -Raw $item.credential_file).Trim();& $psql -X -w -h 127.0.0.1 -p ([int]$item.port) -d postgres -U poemai -v ON_ERROR_STOP=1 -tAc 'SELECT 1' | Out-Null;if($LASTEXITCODE -ne 0){throw 'PostgreSQL authenticated query failed'}}finally{$env:PGPASSWORD=$previous}
    }
    neo4j {
      $password=(Get-Content -Raw $item.credential_file).Trim();$pair=[Convert]::ToBase64String([Text.Encoding]::ASCII.GetBytes("neo4j:$password"))
      $response=Invoke-WebRequest -UseBasicParsing -Method Post -Uri "http://127.0.0.1:$($item.port)/db/neo4j/tx/commit" -Headers @{Authorization="Basic $pair"} -ContentType 'application/json' -Body '{"statements":[{"statement":"RETURN 1"}]}' -TimeoutSec 5
      $body=$response.Content|ConvertFrom-Json
      if($response.StatusCode -ne 200 -or @($body.errors).Count -ne 0 -or @($body.results).Count -eq 0){throw 'Neo4j authenticated query failed'}
    }
    rabbitmq {
      $env:ERLANG_HOME=Join-Path $Root 'erlang';$env:ERL_EPMD_PORT=[string]$item.epmd_port;$env:RABBITMQ_NODENAME=$item.node;$env:RABBITMQ_ERLANG_COOKIE=(Get-Content -Raw $item.credential_file).Trim()
      $diag=Join-Path $Root 'rabbitmq\sbin\rabbitmq-diagnostics.bat';$ctl=Join-Path $Root 'rabbitmq\sbin\rabbitmqctl.bat'
      if(!(Test-Path $diag) -or !(Test-Path $ctl)){throw 'RabbitMQ health checker missing'}
      & $diag -q ping 2>$null|Out-Null;if($LASTEXITCODE -ne 0){throw 'RabbitMQ diagnostics ping failed'}
      & $ctl authenticate_user poemai $env:RABBITMQ_ERLANG_COOKIE 2>$null|Out-Null;if($LASTEXITCODE -ne 0){throw 'RabbitMQ user authentication failed'}
    }
    qdrant {$r=Invoke-WebRequest -UseBasicParsing -Uri "http://127.0.0.1:$($item.port)/healthz" -TimeoutSec 5;if($r.StatusCode -ne 200){throw 'Qdrant health check failed'}}
    default {throw "Unknown service: $name"}
  }
}
# clean 的安全检查：拒绝空路径、盘符根、UNC 根，以及层级过浅的路径（至少 3 个非空段）。
function Test-SafeCleanRoot($path){
 if([string]::IsNullOrWhiteSpace($path)){return $false}
 $full=[IO.Path]::GetFullPath($path).TrimEnd('')
 $root=[IO.Path]::GetPathRoot($full).TrimEnd('')
 if([string]::IsNullOrWhiteSpace($full) -or $full -eq $root -or $full -match '^[A-Za-z]:$'){return $false}
 $segments=@($full.Split([char[]]@('','/')) | Where-Object {$_ -ne ''})
 return $segments.Count -ge 3
}
if($Action -eq 'status'){Read-State|ConvertTo-Json -Depth 10;exit 0}
$selected=@();if($Redis){$selected+='redis'};if($Postgres){$selected+='postgres'};if($Neo4j){$selected+='neo4j'};if($RabbitMq){$selected+='rabbitmq'};if($Qdrant){$selected+='qdrant'};if(!$selected.Count -and $Action -eq 'start'){Write-Output '{"services":[],"status":"disabled"}';exit 0}
$required=@{redis=@('redis\redis-server.exe','redis\redis-cli.exe');postgres=@('postgres\bin\pg_ctl.exe','postgres\bin\initdb.exe','postgres\bin\pg_isready.exe','postgres\bin\psql.exe');neo4j=@('neo4j\bin\neo4j.ps1','neo4j\bin\neo4j-admin.ps1','java\bin\java.exe');rabbitmq=@('rabbitmq\sbin\rabbitmq-server.bat','rabbitmq\sbin\rabbitmqctl.bat','rabbitmq\sbin\rabbitmq-diagnostics.bat','erlang\bin\erl.exe');qdrant=@('qdrant\qdrant.exe')}
if($Action -eq 'start'){foreach($name in $selected){foreach($relative in $required[$name]){if(!(Test-Path (Join-Path $Root $relative))){throw "Selected local service '$name' cannot start; required bundled runtime file missing: $relative"}}}}
New-Item -ItemType Directory -Force -Path $DataRoot | Out-Null
$sha=[Security.Cryptography.SHA256]::Create();try{$rootHash=[BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($DataRoot.ToLowerInvariant()))).Replace('-','').Substring(0,24)}finally{$sha.Dispose()}
$mutexName='Local\PoemAI-MemOS-'+$rootHash
$mutex=New-Object Threading.Mutex($false,$mutexName)
if(!$mutex.WaitOne(0)){throw 'Another PoemAI local service manager is active'}
try{
 if($Action -eq 'clean'){
  if(!(Test-SafeCleanRoot $DataRoot)){throw "Refusing to clean '$DataRoot': path is empty, a drive or UNC root, or too shallow (needs at least 3 path segments)."}
  if(!$Yes){
   $answer=Read-Host "This permanently deletes '$DataRoot' (a timestamped backup copy is made first). Type YES to continue"
   if($answer -cne 'YES'){throw 'clean cancelled; nothing was changed'}
  }
 }
 $state=Read-State
 if($Action -in @('stop','clean')){Stop-State $state;if(@($state.services).Count -gt 0){throw 'Some local service endpoints remain active; service state has been preserved'};if(@($state.services).Count -eq 0){Remove-Item -LiteralPath $lockPath -Force -ErrorAction SilentlyContinue};if($Action -eq 'clean' -and @($state.services).Count -eq 0){$backup=$DataRoot+'.bak-'+(Get-Date -Format 'yyyyMMdd-HHmmss');if(Test-Path -LiteralPath $backup){throw "Backup path already exists: $backup"};Copy-Item -LiteralPath $DataRoot -Destination $backup -Recurse -Force;if(!(Test-Path -LiteralPath $backup)){throw "Backup was not created; $DataRoot preserved"};Write-Output "Backup written to $backup";Remove-Item -LiteralPath $DataRoot -Recurse -Force};exit 0}
 Stop-State $state
 if(@($state.services).Count -gt 0){throw 'Existing local services did not stop cleanly; refusing to replace their state or start duplicate instances'}
 $instance=[guid]::NewGuid().ToString('N');$state.instance_id=$instance;$state.services=@()
 $offset=0
 foreach($name in $selected){
  $token="poemai-$instance-$name"
  # Keep each service's database and credentials stable across GUI restarts.
  # The per-launch token remains unique for logs and process identification.
  $dir=Join-Path $DataRoot $name;New-Item -ItemType Directory -Force -Path $dir|Out-Null
  $passwordPath=Join-Path $dir 'credential.txt';$password=Read-ServiceCredential $name $dir
  $exe='';$args=@();$port=0;$envs=@{};$processMarker=''
  switch($name){
   redis {$exe=Join-Path $Root 'redis\redis-server.exe';$port=Get-FreePort 26379 $offset;$offset++;$conf=Join-Path $dir ("redis-$token.conf");Write-RedisConfig $conf $port $dir $password;$args=@($conf);$processMarker=$conf}
   postgres {$exe=Join-Path $Root 'postgres\bin\pg_ctl.exe';$port=Get-FreePort 25432 $offset;$offset++;$data=Join-Path $dir 'pgdata';$processMarker="app.poemai_instance=$instance";$init=Join-Path $Root 'postgres\bin\initdb.exe';if(!(Test-Path (Join-Path $data 'PG_VERSION'))){if(!(Test-Path $init)){throw 'Selected PostgreSQL runtime is missing initdb.exe'};New-Item -ItemType Directory -Force -Path $data|Out-Null;$pw=Join-Path $dir 'init-password.tmp';[IO.File]::WriteAllText($pw,$password);try{$ip=Start-Process -FilePath $init -ArgumentList @('-D',$data,'-U','poemai','--pwfile',$pw,'--auth-host=scram-sha-256','--auth-local=scram-sha-256','--encoding=UTF8','--no-instructions') -Wait -PassThru -WindowStyle Hidden;if($ip.ExitCode -ne 0){throw 'PostgreSQL initdb failed'}}finally{Remove-Item -LiteralPath $pw -Force -ErrorAction SilentlyContinue}};$args=@('-D',$data,'-l',(Join-Path $dir 'postgres.log'),'start','-o',"-h 127.0.0.1 -p $port -c $processMarker",'-w')}
   neo4j {$exe=Join-Path $Root 'neo4j\bin\neo4j.ps1';$port=Get-FreePort 27474 $offset;$offset++;$bolt=Get-FreePort 27687 ($offset+1);$offset+=2;$confDir=Join-Path $dir 'conf';$neoData=Join-Path $dir 'data';$neoLogs=Join-Path $dir 'logs';New-Item -ItemType Directory -Force -Path $confDir,$neoData,$neoLogs|Out-Null;$conf=Join-Path $confDir 'neo4j.conf';@("server.default_listen_address=127.0.0.1","server.http.listen_address=127.0.0.1:$port","server.http.advertised_address=127.0.0.1:$port","server.bolt.listen_address=127.0.0.1:$bolt","server.bolt.advertised_address=127.0.0.1:$bolt",'server.https.enabled=false','dbms.security.auth_enabled=true','server.memory.heap.initial_size=256m','server.memory.heap.max_size=512m','server.memory.pagecache.size=128m',"server.directories.data=$($neoData.Replace('\','/'))","server.directories.logs=$($neoLogs.Replace('\','/'))")|Set-Content -Encoding UTF8 $conf;$envs['NEO4J_CONF']=$confDir;$args=@('console')}
   rabbitmq {$exe=Join-Path $Root 'rabbitmq\sbin\rabbitmq-server.bat';$port=Get-FreePort 25672 $offset;$offset++;$distPort=Get-FreePort 35672 $offset;$offset++;$epmdPort=Get-FreePort 4369 $offset;$offset++;if(!(Test-Path $exe)){throw 'Selected RabbitMQ runtime is missing'};$erlHome=Join-Path $Root 'erlang';if(!(Test-Path (Join-Path $erlHome 'bin\erl.exe'))){throw 'Selected RabbitMQ requires bundled Erlang'};$envs['ERLANG_HOME']=$erlHome;$envs['ERL_EPMD_PORT']="$epmdPort";$envs['RABBITMQ_ERLANG_COOKIE']=$password;$envs['RABBITMQ_NODENAME']="poemai_$rootHash@localhost";$processMarker="poemai_$rootHash@localhost";$envs['RABBITMQ_MNESIA_BASE']=Join-Path $dir 'mnesia';$envs['RABBITMQ_LOG_BASE']=Join-Path $dir 'logs';$envs['RABBITMQ_DEFAULT_USER']='poemai';$envs['RABBITMQ_DEFAULT_PASS']=$password;$envs['RABBITMQ_SERVER_ADDITIONAL_ERL_ARGS']="+S 2:2 +SDcpu 1 +SDio 1 -kernel inet_dist_listen_min $distPort inet_dist_listen_max $distPort";$cfg=Join-Path $dir 'rabbitmq.conf';@("listeners.tcp.1 = 127.0.0.1:$port",'distribution.listener.interface = 127.0.0.1','loopback_users.guest = false')|Set-Content -Encoding ASCII $cfg;$envs['RABBITMQ_CONFIG_FILE']=$cfg}
   qdrant {$exe=Join-Path $Root 'qdrant\qdrant.exe';$port=Get-FreePort 26333 $offset;$offset++;$grpc=Get-FreePort 26334 $offset;$offset++;$cfg=Join-Path $dir "qdrant-$token.yaml";$storage=Join-Path $dir 'storage';New-Item -ItemType Directory -Force -Path $storage|Out-Null;@("storage:`n  storage_path: `"$($storage.Replace('\','/'))`"", "service:`n  host: 127.0.0.1`n  http_port: $port`n  grpc_port: $grpc`n  enable_tls: false")|Set-Content -Encoding UTF8 $cfg;$conf=$cfg;$processMarker=$cfg;$args=@('--config-path',$cfg)}
  }
  if(!(Test-Path $exe)){throw "Selected service $name executable missing: $exe"}
  # 子进程在 Start-Process 时继承环境变量；启动后还原，避免污染脚本自身进程环境。
  $savedEnv=@{};foreach($key in @('POEMAI_LOCAL_INSTANCE','JAVA_HOME','NEO4J_HOME','NEO4J_CONF','NEO4J_DATA','NEO4J_LOGS')+@($envs.Keys)){$savedEnv[$key]=[Environment]::GetEnvironmentVariable($key)}
  try{
  $env:POEMAI_LOCAL_INSTANCE=$token;foreach($key in $envs.Keys){Set-Item -Path "Env:$key" -Value $envs[$key]}
  $log=Join-Path $dir 'service.stdout.log';$err=Join-Path $dir 'service.stderr.log'
  # 保留：neo4j-admin set-initial-password 只接受位置参数，无法在不改变其行为的前提下改用环境变量或文件。
  # 代价：一次性初始化期间密码会短暂出现在本机进程参数中。
  if($name -eq 'neo4j'){ $javaHome=Join-Path $Root 'java';$env:JAVA_HOME=$javaHome;$env:NEO4J_HOME=Split-Path (Split-Path $exe);$env:NEO4J_CONF=$confDir;$env:NEO4J_DATA=$neoData;$env:NEO4J_LOGS=$neoLogs;$admin=Join-Path $Root 'neo4j\bin\neo4j-admin.ps1';if(!(Test-Path (Join-Path (Join-Path $neoData 'databases') 'system'))){$adminOut=Join-Path $dir 'neo4j-admin.out.log';$adminErr=Join-Path $dir 'neo4j-admin.err.log';$adminProc=Start-Process -FilePath 'powershell.exe' -ArgumentList @('-NoProfile','-ExecutionPolicy','Bypass','-File',$admin,'dbms','set-initial-password',$password) -WorkingDirectory (Split-Path $exe) -RedirectStandardOutput $adminOut -RedirectStandardError $adminErr -WindowStyle Hidden -Wait -PassThru;if($adminProc.ExitCode -ne 0){throw "Neo4j initial password setup failed (see $adminErr)"}};$proc=Start-Process -FilePath 'powershell.exe' -ArgumentList @('-NoProfile','-ExecutionPolicy','Bypass','-File',$exe,'console') -WorkingDirectory (Split-Path $exe) -RedirectStandardOutput $log -RedirectStandardError $err -WindowStyle Hidden -PassThru }
  elseif($name -eq 'rabbitmq'){ $proc=Start-Process -FilePath 'cmd.exe' -ArgumentList (@('/d','/s','/c',('""'+$exe+'" '+($args -join ' ')+'"'))) -WorkingDirectory (Split-Path $exe) -RedirectStandardOutput $log -RedirectStandardError $err -WindowStyle Hidden -PassThru }
  else {$proc=Start-Process -FilePath $exe -ArgumentList $args -WorkingDirectory (Split-Path $exe) -RedirectStandardOutput $log -RedirectStandardError $err -WindowStyle Hidden -PassThru}
  }finally{foreach($key in $savedEnv.Keys){[Environment]::SetEnvironmentVariable($key,$savedEnv[$key])}}
  $item=[pscustomobject]@{name=$name;pid=$proc.Id;executable=[IO.Path]::GetFullPath($proc.Path);process_token=$token;process_marker=$processMarker;instance_id=$instance;host='127.0.0.1';port=$port;bolt_port=$(if($name -eq 'neo4j'){$bolt}else{$null});grpc_port=$(if($name -eq 'qdrant'){$grpc}else{$null});epmd_port=$(if($name -eq 'rabbitmq'){$epmdPort}else{$null});data=$(if($name -eq 'postgres'){Join-Path $dir 'pgdata'}elseif($name -eq 'neo4j'){$neoData}elseif($name -eq 'qdrant'){$storage}else{$dir});credential_file=$passwordPath;config=$(if($name -in @('neo4j','qdrant')){$conf}else{$null});node=$(if($name -eq 'rabbitmq'){"poemai_$rootHash@localhost"}else{$null});started_at=[DateTime]::UtcNow.ToString('o')}
  $state.services+=,$item;Write-State $state
  try { Wait-Healthy $name $port $proc;$healthDeadline=(Get-Date).AddSeconds(35);while($true){try{Confirm-Healthy $name $item;break}catch{if((Get-Date)-ge $healthDeadline){throw};Start-Sleep -Milliseconds 250}};$item|Add-Member -NotePropertyName healthy -NotePropertyValue $true -Force;Write-State $state } catch { Stop-State $state; throw }
 }
 Write-State $state;$public=Join-Path $DataRoot 'endpoints.json';ConvertTo-Json -InputObject @($state.services|Select-Object name,host,port,healthy,credential_file,config,node) -Depth 6|Set-Content -Encoding UTF8 $public
  $cfg=[ordered]@{instance_id=$instance;services=[ordered]@{}};foreach($item in $state.services){$credential=(Get-Content -Raw $item.credential_file).Trim();$cfg.services[$item.name]=[ordered]@{host=$item.host;port=$item.port;healthy=$item.healthy;username=$(if($item.name -in @('postgres','rabbitmq')){'poemai'}elseif($item.name -eq 'neo4j'){'neo4j'}else{$null});password=$credential;database=$(if($item.name -eq 'postgres'){'postgres'}else{$null});credential_file=$item.credential_file;config=$item.config;node=$item.node;bolt_port=$(if($item.name -eq 'neo4j'){$item.bolt_port}else{$null})}};$cfg|ConvertTo-Json -Depth 8|Set-Content -Encoding UTF8 (Join-Path $DataRoot 'memos-local-config.json');Set-OwnerOnlyAcl (Join-Path $DataRoot 'memos-local-config.json');[pscustomobject]@{instance_id=$instance;state_path=$statePath;endpoints_path=$public;config_path=(Join-Path $DataRoot 'memos-local-config.json');services=$state.services}|ConvertTo-Json -Depth 10
 Set-Content -Encoding UTF8 $lockPath (@{manager_pid=$PID;instance_id=$instance;state_path=$statePath}|ConvertTo-Json)
}finally{$mutex.ReleaseMutex();$mutex.Dispose()}
