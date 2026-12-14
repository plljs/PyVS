param([ValidateRange(1,16)][int]$Connections=16)
$ErrorActionPreference='Stop'
$taskRoot=Join-Path $PSScriptRoot '..\.memos-services'
$taskRoot=[IO.Path]::GetFullPath($taskRoot)
New-Item -ItemType Directory -Force -Path $taskRoot | Out-Null
$taskExpectedHash='020929aded4ba31a3b111918f4a4c85aa4dfb55a866d4bb8f6e593878335626e'
$taskLength=274827729L
$taskPartCount=16
$taskChunk=[long][math]::Ceiling($taskLength/$taskPartCount)
$taskParts=@(0..($taskPartCount-1) | ForEach-Object -Parallel {
    $ErrorActionPreference='Stop'
    $ProgressPreference='SilentlyContinue'
    $taskIndex=$_
    $taskStart=[long]$taskIndex*$using:taskChunk
    $taskEnd=[math]::Min($using:taskLength-1,$taskStart+$using:taskChunk-1)
    $taskFile=Join-Path $using:taskRoot ('neo4j-2026.09.0.part.{0:d2}' -f $taskIndex)
    $taskExpected=$taskEnd-$taskStart+1
    if (!(Test-Path -LiteralPath $taskFile) -or (Get-Item -LiteralPath $taskFile).Length -ne $taskExpected) {
        $taskReply=Invoke-WebRequest -Uri 'https://dist.neo4j.org/neo4j-community-2026.09.0-windows.zip' -Headers @{Range="bytes=$taskStart-$taskEnd"} -OutFile $taskFile -PassThru -TimeoutSec 1800
        if ($taskReply.StatusCode -ne 206 -or $taskReply.Headers['Content-Range'] -ne "bytes $taskStart-$taskEnd/$using:taskLength") {throw "Invalid part $taskIndex response"}
    }
    if ((Get-Item -LiteralPath $taskFile).Length -ne $taskExpected) {throw "Invalid part $taskIndex length"}
    [pscustomobject]@{Index=$taskIndex;Path=$taskFile}
} -ThrottleLimit $Connections)
if ($taskParts.Count -ne $taskPartCount) {throw 'Incomplete download'}
$taskArchive=Join-Path $taskRoot 'neo4j-community-2026.09.0-verified.zip'
$taskOutput=[IO.File]::Create($taskArchive)
try {
    foreach ($taskPart in ($taskParts | Sort-Object Index)) {
        $taskInput=[IO.File]::OpenRead($taskPart.Path)
        try {$taskInput.CopyTo($taskOutput)} finally {$taskInput.Dispose()}
    }
} finally {$taskOutput.Dispose()}
$taskHash=(Get-FileHash -LiteralPath $taskArchive -Algorithm SHA256).Hash.ToLowerInvariant()
if ($taskHash -ne $taskExpectedHash) {throw 'Neo4j official SHA256 mismatch'}
[pscustomobject]@{Archive=$taskArchive;SHA256=$taskHash;Bytes=(Get-Item -LiteralPath $taskArchive).Length}
