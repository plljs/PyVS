param([string]$Root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path)
$ErrorActionPreference = 'Stop'
$patterns = @('todo!(', 'unimplemented!(', 'panic!(', 'production stub')
$violations = [System.Collections.Generic.List[string]]::new()
$files = @(
    foreach ($crate in Get-ChildItem -LiteralPath (Join-Path $Root 'crates') -Directory) {
        $sourceRoot = Join-Path $crate.FullName 'src'
        if (Test-Path -LiteralPath $sourceRoot) {
            Get-ChildItem -LiteralPath $sourceRoot -Recurse -File -Filter '*.rs' |
                Where-Object { $_.FullName -notmatch '[\\/](tests?|fixtures?)[\\/]' }
        }
        $buildScript = Join-Path $crate.FullName 'build.rs'
        if (Test-Path -LiteralPath $buildScript) {
            Get-Item -LiteralPath $buildScript
        }
    }
)
foreach ($file in $files) {
    $inTests = $false
    $lineNumber = 0
    foreach ($line in Get-Content -LiteralPath $file.FullName) {
        $lineNumber++
        if ($line -match '^\s*#\[cfg\(test\)\]') { $inTests = $true; continue }
        if ($inTests) { continue }
        if ($line -match 'POEM_PRODUCTION_STUB_ALLOW') { continue }
        $lower = $line.ToLowerInvariant()
        foreach ($pattern in $patterns) {
            $matched = $lower.Contains($pattern)
            if ($pattern -eq 'panic!(') { $matched = $matched -and $lower.Contains('not implemented') }
            if ($matched) {
                $violations.Add("$($file.FullName):${lineNumber}: $($line.Trim())")
                break
            }
        }
    }
}
if ($violations.Count -gt 0) {
    Write-Error ("Production stub gate failed:`n" + ($violations -join "`n"))
}
Write-Output "Production stub gate passed: $($files.Count) Rust source files scanned."
