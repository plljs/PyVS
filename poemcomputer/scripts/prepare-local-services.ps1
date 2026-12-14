[CmdletBinding()]
param(
  [string]$Destination,
  [string]$ArchiveCacheDirectory,
  [switch]$Download,
  [switch]$ListUrls,
  [switch]$KeepArchives
)
$ErrorActionPreference = 'Stop'
if ([string]::IsNullOrWhiteSpace($Destination)) { $Destination = Join-Path $PSScriptRoot '..\dist\services' }
$Destination = [IO.Path]::GetFullPath($Destination)
New-Item -ItemType Directory -Force -Path $Destination | Out-Null
if ([string]::IsNullOrWhiteSpace($ArchiveCacheDirectory)) { $ArchiveCacheDirectory = $Destination }
$ArchiveCacheDirectory = [IO.Path]::GetFullPath($ArchiveCacheDirectory)
New-Item -ItemType Directory -Force -Path $ArchiveCacheDirectory | Out-Null

# URLs are intentionally overrideable: vendors change Windows packaging and
# Redis Windows distributions have different licensing than the server binary.
$manifest = @(
  @{ Name='rabbitmq'; Archive='rabbitmq-server-windows-4.2.0.zip'; Url=$(if($env:POEMAI_RABBITMQ_URL){$env:POEMAI_RABBITMQ_URL}else{'https://github.com/rabbitmq/rabbitmq-server/releases/download/v4.2.0/rabbitmq-server-windows-4.2.0.zip'}); Sha256=$(if($env:POEMAI_RABBITMQ_SHA256){$env:POEMAI_RABBITMQ_SHA256}else{'75241116aa173850224daef49f8e54eeb020f247aa99bce876c587ec486c2122'}); Required=$true },
  @{ Name='erlang'; Archive='otp_win64_28.3.3.zip'; Url=$(if($env:POEMAI_ERLANG_URL){$env:POEMAI_ERLANG_URL}else{'https://github.com/erlang/otp/releases/download/OTP-28.3.3/otp_win64_28.3.3.zip'}); Sha256=$(if($env:POEMAI_ERLANG_SHA256){$env:POEMAI_ERLANG_SHA256}else{'564b81bb1c3966b7fe0c6e577f062fa662ffda74a82f03b3a78d6f983f49fe3f'}); Required=$true },
  @{ Name='java'; Archive='OpenJDK21U-jdk_x64_windows_hotspot_21.0.12.1_1.zip'; Url=$(if($env:POEMAI_JAVA_URL){$env:POEMAI_JAVA_URL}else{'https://github.com/adoptium/temurin21-binaries/releases/download/jdk-21.0.12.1%2B1/OpenJDK21U-jdk_x64_windows_hotspot_21.0.12.1_1.zip'}); Sha256=$(if($env:POEMAI_JAVA_SHA256){$env:POEMAI_JAVA_SHA256}else{'f9d6e191ab098c0d416e7d588a24420a8621cd2f4720dab2459b8b7b2d2d8b4e'}); Required=$true },
  @{ Name='postgres'; Archive='postgresql-18.1-1-windows-x64-binaries.zip'; Url=$(if($env:POEMAI_POSTGRES_URL){$env:POEMAI_POSTGRES_URL}else{'https://get.enterprisedb.com/postgresql/postgresql-18.1-1-windows-x64-binaries.zip'}); Sha256=$(if($env:POEMAI_POSTGRES_SHA256){$env:POEMAI_POSTGRES_SHA256}else{'b2a7302ecb78088209edd96a936ec360fc12c58ec27dc8cc4e8ce5aefb9f8d3b'}); Required=$true },
  @{ Name='redis'; Archive='Redis-x64-5.0.14.1.zip'; Url=$(if($env:POEMAI_REDIS_URL){$env:POEMAI_REDIS_URL}else{'https://github.com/tporadowski/redis/releases/download/v5.0.14.1/Redis-x64-5.0.14.1.zip'}); Sha256=$(if($env:POEMAI_REDIS_SHA256){$env:POEMAI_REDIS_SHA256}else{'018ea18a35876383cbb5f4cd0258adfc87747cf9d619bce1cf73a2e36f720ccf'}); Required=$true },
  @{ Name='neo4j'; Archive='neo4j-community-2026.09.0-windows.zip'; Url='https://dist.neo4j.org/neo4j-community-2026.09.0-windows.zip'; Sha256='020929aded4ba31a3b111918f4a4c85aa4dfb55a866d4bb8f6e593878335626e'; Required=$true },
  @{ Name='qdrant'; Archive='qdrant-x86_64-pc-windows-msvc.zip'; Url='https://github.com/qdrant/qdrant/releases/download/v1.19.2/qdrant-x86_64-pc-windows-msvc.zip'; Sha256='7d86596f16c6e85d45a50312f5e16ccb51e059b62e3d7308110cb65b4c799a4d'; Required=$false }
)
function Resolve-LocalArchive {
  param([string]$ArchiveName)
  foreach ($candidate in @((Join-Path $ArchiveCacheDirectory $ArchiveName),(Join-Path $Destination $ArchiveName))) {
    if (-not (Test-Path -LiteralPath $candidate -PathType Leaf)) { continue }
    # A valid ZIP is binary and starts with PK. Small text placeholders must
    # never be mistaken for cached archives or suppress the download path.
    if ((Get-Item -LiteralPath $candidate).Length -lt 22) { continue }
    $stream = [IO.File]::OpenRead($candidate)
    try {
      $header = New-Object byte[] 4
      if ($stream.Read($header,0,4) -eq 4 -and $header[0] -eq 0x50 -and $header[1] -eq 0x4B) { return $candidate }
    } finally { $stream.Dispose() }
  }
  return $null
}
function Test-PlaceholderFile {
  param([string]$Path)
  if ((Get-Item -LiteralPath $Path).Length -gt 400) { return $false }
  $text = [IO.File]::ReadAllText($Path)
  return $text -match '^version https://[^\r\n]+\r?\noid sha256:[a-f0-9]{64}\r?\nsize \d+\r?\n?$'
}
function Test-TreeContainsPlaceholder {
  param([string]$Path)
  if (-not (Test-Path -LiteralPath $Path -PathType Container)) { return $false }
  foreach ($file in Get-ChildItem -LiteralPath $Path -File -Recurse -Force -ErrorAction SilentlyContinue) {
    if ($file.Length -le 400 -and (Test-PlaceholderFile -Path $file.FullName)) { return $true }
  }
  return $false
}
function Test-ServiceTree {
  param([string]$Name,[string]$Path)
  $required = switch ($Name) {
    redis { @('redis-server.exe','redis-cli.exe') }
    postgres { @('bin\pg_ctl.exe','bin\initdb.exe','bin\pg_isready.exe','bin\psql.exe') }
    rabbitmq { @('sbin\rabbitmq-server.bat','sbin\rabbitmqctl.bat','sbin\rabbitmq-diagnostics.bat') }
    erlang { @('bin\erl.exe') }
    java { @('bin\java.exe') }
    neo4j { @('bin\neo4j.ps1','bin\neo4j-admin.ps1') }
    qdrant { @('qdrant.exe') }
    default { @() }
  }
  if (-not (Test-Path -LiteralPath $Path -PathType Container)) { return $false }
  foreach ($relative in $required) { if (-not (Test-Path -LiteralPath (Join-Path $Path $relative) -PathType Leaf)) { return $false } }
  return -not (Test-TreeContainsPlaceholder -Path $Path)
}
function Get-VerifiedArchive {
  param($Item)
  $archive = Resolve-LocalArchive $Item.Archive
  if ($archive) {
    $actual = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash
    if ($actual -eq $Item.Sha256.ToUpperInvariant()) { return $archive }
    if (-not $Download) { throw "Local $($Item.Name) archive failed SHA256 verification; rerun with -Download to replace it." }
    Remove-Item -LiteralPath $archive -Force
  }
  if (-not $Download) { return $null }
  if ([string]::IsNullOrWhiteSpace($Item.Url) -or [string]::IsNullOrWhiteSpace($Item.Sha256)) { throw "Download metadata is incomplete for $($Item.Name)" }
  $archive = Join-Path $ArchiveCacheDirectory $Item.Archive
  try { Invoke-WebRequest -UseBasicParsing -Uri $Item.Url -OutFile $archive }
  catch { throw "Unable to download $($Item.Name). Download manually from $($Item.Url), save as $($Item.Archive), then retry. $($_.Exception.Message)" }
  $actual = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash
  if ($actual -ne $Item.Sha256.ToUpperInvariant()) { Remove-Item -LiteralPath $archive -Force; throw "SHA256 mismatch for downloaded $($Item.Name)" }
  return $archive
}
function Expand-LocalZip {
  param([string]$Archive,[string]$Stage)
  $tar = Get-Command tar.exe -ErrorAction SilentlyContinue
  if ($tar) {
    & $tar.Source -xf $Archive -C $Stage
    if ($LASTEXITCODE -ne 0) { throw "ZIP extraction failed for $Archive (tar exit $LASTEXITCODE)" }
    return
  }
  Expand-Archive -LiteralPath $Archive -DestinationPath $Stage -Force
}
# PostgreSQL default digest is pinned from the local 18.1-1 ZIP verified by the maintainer.
# Override POEMAI_POSTGRES_SHA256 when intentionally using a different archive.
if($ListUrls){
  $manifest|Select-Object @{n='service';e={$_.Name}},@{n='expected_zip_name';e={$_.Archive}},@{n='download_url';e={$_.Url}},@{n='sha256';e={$_.Sha256}}|Format-List
  Write-Host "`nManual download steps:"
  Write-Host "Download ZIP archives into $ArchiveCacheDirectory using the expected names shown above."
  Write-Host "PostgreSQL 18.1-1 uses a pinned SHA256; set `$env:POEMAI_POSTGRES_SHA256 only when overriding the archive."
  Write-Host "Then run: powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`" -Destination `"$Destination`" -ArchiveCacheDirectory `"$ArchiveCacheDirectory`" -Download -KeepArchives"
  exit 0
}
$neo4jItem = $manifest | Where-Object Name -eq 'neo4j' | Select-Object -First 1
$neo4jTarget = Join-Path $Destination 'neo4j'
if (-not (Test-ServiceTree -Name 'neo4j' -Path $neo4jTarget)) {
  $neo4jArchive = Get-VerifiedArchive $neo4jItem
  $localArchive = -not [string]::IsNullOrWhiteSpace($neo4jArchive)
  if(-not $localArchive -and -not $Download){
    Write-Host "Missing valid local neo4j archive; place $($neo4jItem.Archive) in $ArchiveCacheDirectory or rerun with -Download."
  }
  if($localArchive){
    Write-Host "Using local neo4j archive: $neo4jArchive"
    if (Test-Path -LiteralPath $neo4jTarget) { Remove-Item -LiteralPath $neo4jTarget -Recurse -Force }
    $neoStage=Join-Path $Destination '.neo4j-stage';New-Item -ItemType Directory -Force -Path $neoStage | Out-Null
    Expand-LocalZip -Archive $neo4jArchive -Stage $neoStage
    $neoMarker=Get-ChildItem -LiteralPath $neoStage -Filter 'neo4j.ps1' -File -Recurse|Select-Object -First 1
    if(!$neoMarker){throw 'Neo4j archive layout unexpected; expected bin\neo4j.ps1'}
    $neoInner=$neoMarker.Directory.Parent
    if(Test-Path -LiteralPath $neo4jTarget){Remove-Item -LiteralPath $neo4jTarget -Recurse -Force}
    Move-Item -LiteralPath $neoInner.FullName -Destination $neo4jTarget
    Remove-Item -LiteralPath $neoStage -Recurse -Force
    if (-not $KeepArchives -and $neo4jArchive.StartsWith($ArchiveCacheDirectory,[StringComparison]::OrdinalIgnoreCase)) { Remove-Item -Force $neo4jArchive }
  }
}
foreach ($item in $manifest) {
  # Neo4j has a different archive layout and is normalized below.  Keep it
  # out of the generic marker switch so a manual download is handled by the
  # dedicated extractor instead of being reported as an unexpected layout.
  if ($item.Name -eq 'neo4j') { continue }
  $target = Join-Path $Destination $item.Name
  if (Test-ServiceTree -Name $item.Name -Path $target) { continue }
  $archive = Get-VerifiedArchive $item
  $localArchive = -not [string]::IsNullOrWhiteSpace($archive)
  if ($localArchive -and (Test-Path -LiteralPath $target)) { Remove-Item -LiteralPath $target -Recurse -Force }
  if(-not $localArchive -and -not $Download) { if($item.Required){Write-Host "Missing required runtime $($item.Name) archive; place $($item.Archive) in $ArchiveCacheDirectory or rerun with -Download"}; continue }
  if(-not $localArchive){
    if ([string]::IsNullOrWhiteSpace($item.Url) -or [string]::IsNullOrWhiteSpace($item.Sha256)) { throw "Download metadata is incomplete for $($item.Name)" }
    $archive = Join-Path $ArchiveCacheDirectory $item.Archive
    try { Invoke-WebRequest -UseBasicParsing -Uri $item.Url -OutFile $archive }
    catch { throw "Unable to download $($item.Name). Download manually from $($item.Url), save as $($item.Archive) in $Destination, then rerun -Download. $($_.Exception.Message)" }
    $localArchive = $false
  }
  if($localArchive){ Write-Host "Using local $($item.Name) archive: $archive" }
  else {
    $actual = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash
    if ($actual -ne $item.Sha256.ToUpperInvariant()) { Remove-Item -Force $archive; throw "SHA256 mismatch for downloaded $($item.Name)" }
  }
  $stage=Join-Path $Destination ('.stage-'+$item.Name+'-'+[guid]::NewGuid().ToString('N'))
  New-Item -ItemType Directory -Force -Path $stage | Out-Null
  Expand-LocalZip -Archive $archive -Stage $stage
  $marker = switch($item.Name) {
    redis { Get-ChildItem -LiteralPath $stage -Filter 'redis-server.exe' -File -Recurse | Select-Object -First 1 }
    postgres { Get-ChildItem -LiteralPath $stage -Filter 'pg_ctl.exe' -File -Recurse | Select-Object -First 1 }
    rabbitmq { Get-ChildItem -LiteralPath $stage -Filter 'rabbitmq-server.bat' -File -Recurse | Select-Object -First 1 }
    erlang { Get-ChildItem -LiteralPath $stage -Filter 'erl.exe' -File -Recurse | Select-Object -First 1 }
    java { Get-ChildItem -LiteralPath $stage -Filter 'java.exe' -File -Recurse | Select-Object -First 1 }
    qdrant { Get-ChildItem -LiteralPath $stage -Filter 'qdrant.exe' -File -Recurse | Select-Object -First 1 }
  }
  if(!$marker){Remove-Item -LiteralPath $stage -Recurse -Force;throw "Archive for $($item.Name) has an unexpected layout"}
  $sourceRoot=$marker.Directory
  # Qdrant's Windows release places qdrant.exe at the archive root, while
  # the other listed bundles place their executable one directory below it.
  if($item.Name -in @('postgres','rabbitmq','erlang','java')){$sourceRoot=$sourceRoot.Parent}
  if(!$sourceRoot){Remove-Item -LiteralPath $stage -Recurse -Force;throw "Cannot normalize archive layout for $($item.Name)"}
  if($sourceRoot.FullName -eq $stage){Move-Item -LiteralPath $stage -Destination $target}
  else {Move-Item -LiteralPath $sourceRoot.FullName -Destination $target;Remove-Item -LiteralPath $stage -Recurse -Force}
  if (-not $KeepArchives) { Remove-Item -Force $archive }
}
$neo4jPresent=Test-Path (Join-Path $Destination 'neo4j\bin\neo4j.ps1')
if($Download -and -not $neo4jPresent){
  if($env:POEMAI_NEO4J_URL -and $env:POEMAI_NEO4J_SHA256){
    $archive=Join-Path $ArchiveCacheDirectory 'neo4j-custom.zip';Invoke-WebRequest -Uri $env:POEMAI_NEO4J_URL -OutFile $archive
    $actual=(Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash
    if($actual -ne $env:POEMAI_NEO4J_SHA256.ToUpperInvariant()){Remove-Item -Force $archive;throw 'SHA256 mismatch for neo4j'}
    $stage=Join-Path $Destination '.neo4j-custom-stage';New-Item -ItemType Directory -Force -Path $stage|Out-Null;Expand-LocalZip -Archive $archive -Stage $stage
    $marker=Get-ChildItem -LiteralPath $stage -Filter 'neo4j.ps1' -File -Recurse|Select-Object -First 1
    if(!$marker){throw 'Neo4j archive layout did not contain bin\neo4j.ps1'}
    $inner=$marker.Directory.Parent
    Move-Item -LiteralPath $inner.FullName -Destination (Join-Path $Destination 'neo4j');Remove-Item -LiteralPath $stage -Recurse -Force
    if (-not $KeepArchives) { Remove-Item -LiteralPath $archive -Force }
  } else { throw 'Neo4j runtime is required for -Download; set POEMAI_NEO4J_URL and POEMAI_NEO4J_SHA256' }
}
$missing=@('redis\redis-server.exe','postgres\bin\pg_ctl.exe','rabbitmq\sbin\rabbitmq-server.bat','erlang\bin\erl.exe','neo4j\bin\neo4j.ps1','java\bin\java.exe')|Where-Object{!(Test-Path (Join-Path $Destination $_))}
if($Download -and $missing.Count){throw "Incomplete local service package; missing: $($missing -join ', ')"}
$postgresReady=(Test-Path (Join-Path $Destination 'postgres\bin\pg_isready.exe')) -and (Test-Path (Join-Path $Destination 'postgres\bin\psql.exe'))
if($Download -and !$postgresReady){throw 'PostgreSQL package is incomplete: bin\pg_isready.exe and bin\psql.exe are required for protocol readiness checks'}
$remainingPlaceholders = @(Get-ChildItem -LiteralPath $Destination -File -Recurse -Force -ErrorAction SilentlyContinue | Where-Object { $_.Length -le 400 -and (Test-PlaceholderFile -Path $_.FullName) })
if ($remainingPlaceholders.Count) { throw "Local service package still contains $($remainingPlaceholders.Count) placeholder file(s); verify the ZIP archive cache and rerun preparation." }
$records=@($manifest|ForEach-Object{@{name=$_.Name;sha256=$_.Sha256;url=$_.Url;present=(Test-Path (Join-Path $Destination $_.Name))}})
@{ generatedAt=(Get-Date).ToUniversalTime().ToString('o'); services=$records } |
  ConvertTo-Json -Depth 5 | Set-Content -Encoding UTF8 (Join-Path $Destination 'manifest.json')
Write-Host "Local service runtime prepared at $Destination"
