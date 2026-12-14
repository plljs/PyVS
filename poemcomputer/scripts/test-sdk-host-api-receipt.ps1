$ErrorActionPreference='Stop'
Set-StrictMode -Version Latest
. (Join-Path $PSScriptRoot 'sdk-runtime-receipt.ps1')
$Fixture=Join-Path ([IO.Path]::GetTempPath()) ('poem-sdk-api-'+[guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $Fixture | Out-Null
try {
    $Inputs=@()
    foreach($Name in Get-SdkHostApiFileNames) {
        [IO.File]::WriteAllText((Join-Path $Fixture $Name),$Name)
        $Inputs+=@{path='crates/poem-plugins/sdk/'+$Name;sha256=(Get-FileHash -LiteralPath (Join-Path $Fixture $Name) -Algorithm SHA256).Hash}
    }
    $InputPath=Join-Path $Fixture 'inputs.json'; $ReceiptPath=Join-Path $Fixture 'receipt.json'
    function Save-Evidence {
        ConvertTo-Json -InputObject $Inputs | Set-Content -LiteralPath $InputPath -Encoding utf8
        @{files=@{'release-source-inputs.json'=(Get-FileHash -LiteralPath $InputPath -Algorithm SHA256).Hash}} | ConvertTo-Json | Set-Content -LiteralPath $ReceiptPath -Encoding utf8
    }
    function Assert-Fixture { Assert-SdkHostApiReceipt -Directory $Fixture -SourceInputsPath $InputPath -ReceiptPath $ReceiptPath }
    function Reject { $Failed=$false; try { Assert-Fixture } catch { $Failed=$true }; if(-not $Failed){throw 'Mismatched SDK API accepted.'} }
    Save-Evidence
    Assert-Fixture
    # Native Windows source discovery emits single backslashes, unlike the
    # initial forward-slash fixture. Both spellings must identify the same file.
    $Inputs=@($Inputs | ForEach-Object { @{path=$_.path.Replace([char]47,[char]92);sha256=$_.sha256} })
    Save-Evidence
    Assert-Fixture
    $SchemaPath=Join-Path $Fixture 'host-mcp.schema.json'
    [IO.File]::WriteAllText($SchemaPath,'changed MCP schema'); Reject
    [IO.File]::WriteAllText($SchemaPath,'host-mcp.schema.json')
    $CompleteInputs=$Inputs
    $Inputs=@($Inputs | Where-Object { $_.path -notlike '*host-mcp.schema.json' }); Save-Evidence; Reject
    $Inputs=$CompleteInputs; Save-Evidence
    [IO.File]::Delete($SchemaPath); Reject
    [IO.File]::WriteAllText($SchemaPath,'host-mcp.schema.json'); Assert-Fixture
    $CommandSchemaPath=Join-Path $Fixture 'host-commands.schema.json'
    [IO.File]::Delete($CommandSchemaPath); Reject
    [IO.File]::WriteAllText($CommandSchemaPath,'host-commands.schema.json'); Assert-Fixture
    $ContributionSchemaPath=Join-Path $Fixture 'host-contributions.schema.json'
    [IO.File]::Delete($ContributionSchemaPath); Reject
    [IO.File]::WriteAllText($ContributionSchemaPath,'host-contributions.schema.json'); Assert-Fixture
    $ResourceSchemaPath=Join-Path $Fixture 'host-workspace-resources.schema.json'
    [IO.File]::Delete($ResourceSchemaPath); Reject
    [IO.File]::WriteAllText($ResourceSchemaPath,'host-workspace-resources.schema.json'); Assert-Fixture
    $ExtensionSchemaPath=Join-Path $Fixture 'host-extensions.schema.json'
    [IO.File]::Delete($ExtensionSchemaPath); Reject
    [IO.File]::WriteAllText($ExtensionSchemaPath,'host-extensions.schema.json'); Assert-Fixture
    $ChatSchemaPath=Join-Path $Fixture 'host-chat.schema.json'
    [IO.File]::Delete($ChatSchemaPath); Reject
    [IO.File]::WriteAllText($ChatSchemaPath,'host-chat.schema.json'); Assert-Fixture
    [IO.File]::WriteAllText((Join-Path $Fixture 'poem-host.d.ts'),'another build'); Reject
    [IO.File]::WriteAllText((Join-Path $Fixture 'poem-host.d.ts'),'poem-host.d.ts')
    Add-Content -LiteralPath $InputPath -Value ' '; Reject
    Save-Evidence
    $Inputs=@($Inputs | Where-Object { $_.path -notlike '*README.md' }); Save-Evidence; Reject
    Write-Output 'PASS: SDK API receipt accepts exact files and rejects changed API/inventory, missing MCP schema, changed schema and omitted ownership.'
} finally {
    foreach($File in Get-ChildItem -LiteralPath $Fixture -File){Remove-Item -LiteralPath $File.FullName}
    Remove-Item -LiteralPath $Fixture
}
