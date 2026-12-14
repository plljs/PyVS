$ErrorActionPreference='Stop'
Set-StrictMode -Version Latest
. (Join-Path $PSScriptRoot 'sdk-runtime-receipt.ps1')
$Fixture=Join-Path ([IO.Path]::GetTempPath()) ('poem-sdk-receipt-'+[guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $Fixture | Out-Null
try {
    $Hashes=[ordered]@{}
    foreach($Name in @('poem-app-server.exe','poem-engine-host.exe','poem-plugin-host.exe')) {
        [IO.File]::WriteAllText((Join-Path $Fixture $Name),$Name)
        $Hashes[$Name]=(Get-FileHash -LiteralPath (Join-Path $Fixture $Name) -Algorithm SHA256).Hash
    }
    $ReceiptPath=Join-Path $Fixture 'receipt.json'
    function Save-Receipt { @{files=$Hashes} | ConvertTo-Json | Set-Content -LiteralPath $ReceiptPath -Encoding utf8 }
    function Expect-Rejection {
        $Rejected=$false
        try { Assert-SdkRuntimeReceipt -Directory $Fixture -ReceiptPath $ReceiptPath } catch { $Rejected=$true }
        if(-not $Rejected){throw 'Unverified SDK accepted.'}
    }
    Save-Receipt
    Assert-SdkRuntimeReceipt -Directory $Fixture -ReceiptPath $ReceiptPath
    [IO.File]::WriteAllText((Join-Path $Fixture 'poem-plugin-host.exe'),'other build')
    Expect-Rejection
    [IO.File]::WriteAllText((Join-Path $Fixture 'poem-plugin-host.exe'),'poem-plugin-host.exe')
    $Hashes.Remove('poem-plugin-host.exe'); Save-Receipt; Expect-Rejection
    $Hashes['poem-plugin-host.exe']='invalid'; Save-Receipt; Expect-Rejection
    $Hashes['poem-plugin-host.exe']=(Get-FileHash -LiteralPath (Join-Path $Fixture 'poem-plugin-host.exe') -Algorithm SHA256).Hash
    Save-Receipt
    Remove-Item -LiteralPath (Join-Path $Fixture 'poem-engine-host.exe')
    Expect-Rejection
    [IO.File]::WriteAllText($ReceiptPath,'{}'); Expect-Rejection
    Write-Output 'PASS: SDK receipt accepts exact hosts; rejects replacement, legacy omission, malformed hash, missing host and missing inventory.'
} finally {
    foreach($File in Get-ChildItem -LiteralPath $Fixture -File){Remove-Item -LiteralPath $File.FullName}
    Remove-Item -LiteralPath $Fixture
}
