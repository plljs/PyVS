# Shared source inventory for release and isolated candidate builds.
# Use native traversal so packaging does not require ripgrep on PATH.
function Get-BuildInputChanges {
    param([Parameter(Mandatory=$true)][string]$BeforeJson, [Parameter(Mandatory=$true)][string]$AfterJson)
    $Before = @{}
    $After = @{}
    foreach ($Entry in (ConvertFrom-Json $BeforeJson)) { $Before[[string]$Entry.path] = [string]$Entry.sha256 }
    foreach ($Entry in (ConvertFrom-Json $AfterJson)) { $After[[string]$Entry.path] = [string]$Entry.sha256 }
    foreach ($Path in @(@($Before.Keys) + @($After.Keys) | Sort-Object -Unique)) {
        if (-not $Before.ContainsKey($Path)) { "added: $Path" }
        elseif (-not $After.ContainsKey($Path)) { "removed: $Path" }
        elseif ($Before[$Path] -ne $After[$Path]) { "modified: $Path" }
    }
}

function Get-BuildSourcePaths {
    param([Parameter(Mandatory = $true)][string]$Root)
    $ResolvedRoot = (Resolve-Path -LiteralPath $Root -ErrorAction Stop).Path.TrimEnd('\', '/')
    # Rust executable sources live in src/bin; dependency binaries are already
    # excluded with node_modules/target and must not hide source entry points.
    $ExcludedDirectories = @('.git', '.poemai', '.poem', '__pycache__', 'node_modules', 'target', 'dist', 'obj')
    $PendingDirectories = New-Object 'System.Collections.Generic.Stack[string]'
    foreach ($Name in @('crates', 'scripts', 'xtask', 'vendor', '.cargo', 'Cargo.toml', 'Cargo.lock')) {
        $Entry = Get-Item -LiteralPath (Join-Path $ResolvedRoot $Name) -Force -ErrorAction Stop
        if ($Entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Build input reparse points are unsupported: $($Entry.FullName)" }
        if ($Entry.PSIsContainer) { $PendingDirectories.Push($Entry.FullName) }
        else { $Entry.FullName.Substring($ResolvedRoot.Length + 1) }
    }
    while ($PendingDirectories.Count -gt 0) {
        foreach ($Entry in Get-ChildItem -LiteralPath $PendingDirectories.Pop() -Force -ErrorAction Stop) {
            if ($Entry.Name -clike '*.tmp.*.poemai' -or $Entry.Name -clike '*.tsbuildinfo') { continue }
            if ($Entry.PSIsContainer -and $ExcludedDirectories -ccontains $Entry.Name) { continue }
            if ($Entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Build input reparse points are unsupported: $($Entry.FullName)" }
            if ($Entry.PSIsContainer) { $PendingDirectories.Push($Entry.FullName) }
            else { $Entry.FullName.Substring($ResolvedRoot.Length + 1) }
        }
    }
}

function New-BuildSourceSnapshot {
    param([Parameter(Mandatory=$true)][string]$Root, [Parameter(Mandatory=$true)][string]$Destination)
    $SnapshotRoot = (Resolve-Path -LiteralPath $Root -ErrorAction Stop).Path
    if (Test-Path -LiteralPath $Destination) { throw 'Source snapshot destination already exists.' }
    $InputPaths = @(Get-BuildSourcePaths -Root $SnapshotRoot | Sort-Object -Unique)
    $Inputs = @($InputPaths | ForEach-Object { [ordered]@{path=$_;sha256=(Get-FileHash -LiteralPath (Join-Path $SnapshotRoot $_) -Algorithm SHA256).Hash} })
    New-Item -ItemType Directory -Path $Destination -ErrorAction Stop | Out-Null
    foreach ($InputFile in $Inputs) {
        $SourceFile = Join-Path $SnapshotRoot $InputFile.path
        $SnapshotFile = Join-Path $Destination $InputFile.path
        New-Item -ItemType Directory -Path ([IO.Path]::GetDirectoryName($SnapshotFile)) -Force | Out-Null
        $copied = $false
        for ($attempt = 1; $attempt -le 4 -and -not $copied; $attempt++) {
            # Editors, formatters and source synchronizers can save a file
            # between the inventory hash and Copy-Item. Rebase this one input
            # to the newest complete hash and retry before failing the build.
            $InputFile.sha256 = (Get-FileHash -LiteralPath $SourceFile -Algorithm SHA256).Hash
            Copy-Item -LiteralPath $SourceFile -Destination $SnapshotFile -Force -ErrorAction Stop
            $copied = (Get-FileHash -LiteralPath $SnapshotFile -Algorithm SHA256).Hash -eq $InputFile.sha256
            if (-not $copied -and $attempt -lt 4) { Start-Sleep -Milliseconds (150 * $attempt) }
        }
        if (-not $copied) { throw "Build input changed while copying: $($InputFile.path). Retry after saving files." }
    }
    $CurrentPaths = @(Get-BuildSourcePaths -Root $SnapshotRoot | Sort-Object -Unique)
    if (@(Compare-Object $InputPaths $CurrentPaths -CaseSensitive).Count) { throw 'Build input inventory changed while preparing snapshot.' }
    foreach ($InputFile in $Inputs) {
        if ((Get-FileHash -LiteralPath (Join-Path $SnapshotRoot $InputFile.path) -Algorithm SHA256).Hash -ne $InputFile.sha256) { throw "Build input changed while preparing snapshot: $($InputFile.path). Retry after saving files." }
    }
    ConvertTo-Json -InputObject $Inputs -Depth 5 | Set-Content -LiteralPath (Join-Path $Destination 'snapshot-source-inputs.json') -Encoding UTF8
    return (Resolve-Path -LiteralPath $Destination).Path
}
