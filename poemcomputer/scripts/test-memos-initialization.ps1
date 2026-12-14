# Isolated tests: no service startup and no real user data.
$ErrorActionPreference='Stop'
$tokens=$null;$errors=$null
$ast=[System.Management.Automation.Language.Parser]::ParseFile((Join-Path $PSScriptRoot 'memos-local-services.ps1'),[ref]$tokens,[ref]$errors)
if($errors.Count){throw ($errors|Out-String)}
foreach($name in @('New-Password','Read-ServiceCredential','Confirm-Healthy')){
  $definition=$ast.Find({param($node) $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq $name},$true)
  Invoke-Expression $definition.Extent.Text
}
$fixture=Join-Path ([IO.Path]::GetTempPath()) ('poem-memos-init-'+[guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $fixture|Out-Null
$Root=Join-Path $fixture 'runtime'
function Expect-Failure($block){$failed=$false;try{& $block}catch{$failed=$true};if(!$failed){throw 'Expected initialization failure'}}
$fresh=Join-Path $fixture 'fresh';New-Item -ItemType Directory -Path $fresh|Out-Null
$first=Read-ServiceCredential postgres $fresh
if($first.Length -lt 32 -or (Read-ServiceCredential postgres $fresh) -cne $first){throw 'Credentials must persist'}
foreach($name in @('postgres','neo4j','rabbitmq')){
  $dir=Join-Path $fixture $name;New-Item -ItemType Directory -Path $dir|Out-Null
  $marker=@{postgres='pgdata\PG_VERSION';neo4j='data\databases\system';rabbitmq='mnesia'}[$name]
  $target=Join-Path $dir $marker;New-Item -ItemType Directory -Force -Path (Split-Path $target)|Out-Null
  New-Item -ItemType File -Path $target|Out-Null
  Expect-Failure {Read-ServiceCredential $name $dir}
  if(Test-Path (Join-Path $dir 'credential.txt')){throw 'Existing data must not receive a replacement secret'}
}
$item=[pscustomobject]@{port=12345;credential_file=(Join-Path $fresh 'credential.txt');epmd_port=12346;node='fixture'}
Expect-Failure {Confirm-Healthy redis $item}
Expect-Failure {Confirm-Healthy postgres $item}
Expect-Failure {Confirm-Healthy rabbitmq $item}
$script:mockErrors=@();$script:requestChecked=$false
function Invoke-WebRequest {
  param([switch]$UseBasicParsing,$Method,$Uri,$Headers,$ContentType,$Body,$TimeoutSec)
  if($Method -ne 'Post' -or $Uri -notlike '*/db/neo4j/tx/commit' -or !$Headers.Authorization -or ($Body|ConvertFrom-Json).statements[0].statement -ne 'RETURN 1'){throw 'Incorrect Neo4j probe'}
  $script:requestChecked=$true
  return [pscustomobject]@{StatusCode=200;Content=(@{errors=$script:mockErrors;results=@(@{data=@()})}|ConvertTo-Json -Depth 8)}
}
Confirm-Healthy neo4j $item
if(!$script:requestChecked){throw 'Neo4j query was not checked'}
$script:mockErrors=@(@{code='Unauthorized';message='fixture'})
Expect-Failure {Confirm-Healthy neo4j $item}
Write-Output 'PASS: stable credentials, missing credential protection (3 services), required health tools (3 services), Neo4j authenticated query and application errors'
Write-Output "Isolated fixture retained: $fixture"
