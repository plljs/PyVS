# SDK binaries must be owned by the same unified runtime build receipt.
function Get-SdkHostApiFileNames {
    @('poem-host.d.ts','host-contract.json','host-call.schema.json','host-error.schema.json','host-settings.schema.json','host-mcp.schema.json','host-tools.schema.json','host-storage.schema.json','host-migrations.schema.json','host-pages.schema.json','host-commands.schema.json','host-chat.schema.json','host-contributions.schema.json','host-workspace-resources.schema.json','host-extensions.schema.json','README.md')
}

function Assert-SdkRuntimeReceipt {
    param(
        [Parameter(Mandatory=$true)][string]$Directory,
        [Parameter(Mandatory=$true)][string]$ReceiptPath
    )
    $Receipt = Get-Content -LiteralPath $ReceiptPath -Raw -Encoding UTF8 -ErrorAction Stop | ConvertFrom-Json -ErrorAction Stop
    if (-not $Receipt.PSObject.Properties['files'] -or $null -eq $Receipt.files) { throw 'SDK runtime receipt has no file inventory. Rebuild with -IncludeSdk.' }
    foreach ($Name in @('poem-app-server.exe','poem-engine-host.exe','poem-plugin-host.exe')) {
        $Entry = $Receipt.files.PSObject.Properties[$Name]
        if (-not $Entry -or $Entry.Value -isnot [string] -or $Entry.Value -notmatch '^[a-fA-F0-9]{64}$') { throw "SDK host is not covered by the runtime receipt: $Name. Rebuild with -IncludeSdk." }
        $Actual = (Get-FileHash -LiteralPath (Join-Path $Directory $Name) -Algorithm SHA256 -ErrorAction Stop).Hash
        if ($Actual -ne $Entry.Value) { throw "SDK host differs from its verified build: $Name. Rebuild the complete runtime with -IncludeSdk." }
    }
}

function Assert-SdkHostApiReceipt {
    param(
        [Parameter(Mandatory=$true)][string]$Directory,
        [Parameter(Mandatory=$true)][string]$SourceInputsPath,
        [Parameter(Mandatory=$true)][string]$ReceiptPath
    )
    $Receipt = Get-Content -LiteralPath $ReceiptPath -Raw -Encoding UTF8 -ErrorAction Stop | ConvertFrom-Json
    $InputEntry = $Receipt.files.PSObject.Properties['release-source-inputs.json']
    if (-not $InputEntry -or (Get-FileHash -LiteralPath $SourceInputsPath -Algorithm SHA256).Hash -ne $InputEntry.Value) { throw 'SDK source inventory does not match the runtime receipt.' }
    $Inputs = Get-Content -LiteralPath $SourceInputsPath -Raw -Encoding UTF8 | ConvertFrom-Json
    foreach ($Name in Get-SdkHostApiFileNames) {
        $Relative = 'crates/poem-plugins/sdk/' + $Name
        $Entries = @($Inputs | Where-Object { $_.path.Replace('\','/') -ceq $Relative })
        if ($Entries.Count -ne 1 -or $Entries[0].sha256 -notmatch '^[a-fA-F0-9]{64}$') { throw "SDK API file is not owned by this build: $Name. Rebuild the complete SDK." }
        if ((Get-FileHash -LiteralPath (Join-Path $Directory $Name) -Algorithm SHA256).Hash -ne $Entries[0].sha256) { throw "SDK API file differs from compiled source: $Name" }
    }
}
