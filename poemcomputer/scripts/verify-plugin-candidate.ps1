[CmdletBinding()]
param([Parameter(Mandatory=$true)][string]$Directory,[switch]$RequireCurrentInputs)
$ErrorActionPreference='Stop'
Set-StrictMode -Version Latest
$Root=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
. (Join-Path $PSScriptRoot 'build-source-inputs.ps1')
$Candidate=(Resolve-Path -LiteralPath $Directory).Path
$State=Get-Content -LiteralPath (Join-Path $Candidate 'candidate-build.json') -Raw -Encoding UTF8 | ConvertFrom-Json
if(-not ([string]$State.status).StartsWith('verified_')){throw 'Candidate build/staging is not verified.'}
$App=Join-Path $Candidate 'app';$Tree=Join-Path $Candidate 'source-tree'
$Receipt=Get-Content -LiteralPath (Join-Path $App 'release-runtime-build.json') -Raw -Encoding UTF8 | ConvertFrom-Json
if($Receipt.buildId -cne $State.buildId){throw 'Candidate and receipt build identities differ.'}
if($Receipt.PSObject.Properties['sourceRoot'] -and [IO.Path]::GetFullPath($Receipt.sourceRoot) -ine [IO.Path]::GetFullPath($Tree)){throw 'Receipt belongs to another source tree.'}
function Read-InputMap([string]$Path){
    $Entries=Get-Content -LiteralPath $Path -Raw -Encoding UTF8 | ConvertFrom-Json
    $Map=[Collections.Generic.Dictionary[string,string]]::new([StringComparer]::Ordinal)
    foreach($Entry in $Entries){
        $Name=([string]$Entry.path).Replace('\','/')
        if([IO.Path]::IsPathRooted($Name) -or $Name.Contains(':') -or @($Name.Split('/') | Where-Object {$_ -in @('','.','..')}).Count -or $Entry.sha256 -notmatch '^[a-fA-F0-9]{64}$' -or $Map.ContainsKey($Name)){throw 'Invalid or duplicate source input.'}
        $Map.Add($Name,[string]$Entry.sha256)
    }
    if(-not $Map.Count){throw 'Empty source inventory.'}
    return ,$Map
}
$Mapping=@{'poem-cli-app.exe'='poemcli.exe';'poem-gui-app.exe'='PoemAI.exe';'locale-zh-CN.json'='resources/language/zh-CN.json';'locale-en-US.json'='resources/language/en-US.json'}
foreach($File in $Receipt.files.PSObject.Properties){
    $Relative=if($Mapping.ContainsKey($File.Name)){$Mapping[$File.Name]}elseif($File.Name.StartsWith('runtime-resources/')){'resources/'+$File.Name.Substring(18)}else{$File.Name}
    $Resolved=[IO.Path]::GetFullPath((Join-Path $App $Relative))
    if(-not $Resolved.StartsWith($App+'\',[StringComparison]::OrdinalIgnoreCase)){throw 'Runtime file escapes candidate.'}
    if((Get-FileHash -LiteralPath $Resolved -Algorithm SHA256).Hash -ne $File.Value){throw "Runtime hash differs: $($File.Name)"}
}
$Expected=Read-InputMap (Join-Path $Tree 'snapshot-source-inputs.json')
$Compiled=Read-InputMap (Join-Path $App 'release-source-inputs.json')
if($Expected.Count -ne $Compiled.Count){throw 'Snapshot and compiled input counts differ.'}
foreach($Name in $Expected.Keys){if(-not $Compiled.ContainsKey($Name) -or $Compiled[$Name] -ne $Expected[$Name]){throw "Compiled source differs from snapshot: $Name"}}
$Frozen=@(Get-BuildSourcePaths -Root $Tree | ForEach-Object {$_.Replace('\','/')})
$Difference=@(Compare-Object @($Expected.Keys) $Frozen -CaseSensitive)
if($Difference.Count){throw ('Frozen source inventory differs: '+(($Difference | Select-Object -First 3 | ConvertTo-Json -Compress)))}
foreach($Name in $Expected.Keys){if((Get-FileHash -LiteralPath (Join-Path $Tree $Name) -Algorithm SHA256).Hash -ne $Expected[$Name]){throw "Frozen source changed: $Name"}}
$Current=@(Get-BuildSourcePaths -Root $Root | ForEach-Object {$_.Replace('\','/')})
$CurrentMatches=@(Compare-Object @($Expected.Keys) $Current -CaseSensitive).Count -eq 0
if($CurrentMatches){foreach($Name in $Expected.Keys){if((Get-FileHash -LiteralPath (Join-Path $Root $Name) -Algorithm SHA256).Hash -ne $Expected[$Name]){$CurrentMatches=$false;break}}}
if($RequireCurrentInputs -and -not $CurrentMatches){throw 'Verified snapshot is not the current workspace.'}
[ordered]@{buildId=$Receipt.buildId;sourceInputCount=$Expected.Count;runtimeFileCount=@($Receipt.files.PSObject.Properties).Count;snapshotAndCompiledInputsMatch=$true;runtimeHashesVerified=$true;currentRootMatchesSnapshot=$CurrentMatches;functionalReadinessVerified=$false;actualWebViewVerified=$false} | ConvertTo-Json
