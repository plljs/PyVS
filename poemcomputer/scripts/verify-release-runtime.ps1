[CmdletBinding()]
param([Parameter(Mandatory=$true)][string]$Directory, [switch]$GuiOnly)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$RuntimeDirectory = (Resolve-Path -LiteralPath $Directory).Path
# The runtime is two self-contained executables; there are no DLLs to load-check.
# Accept either the cargo output names or the packaged names.
$Groups = @(,@('poem-gui-app.exe', 'PoemAI.exe'))
if (-not $GuiOnly) { $Groups += ,@('poem-cli-app.exe', 'poemcli.exe') }
foreach ($Group in $Groups) {
    $Found = $Group | Where-Object { Test-Path -LiteralPath (Join-Path $RuntimeDirectory $_) -PathType Leaf } | Select-Object -First 1
    if (-not $Found) { throw "Missing runtime executable: $($Group -join ' or '). Rebuild the CLI/GUI executables." }
    Write-Host "[PoemAI] Runtime executable present: $Found"
}
