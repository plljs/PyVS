param(
    [int]$Runs = 3,
    [switch]$Full,
    [int]$TimeoutSeconds = 900
)

$ErrorActionPreference = 'Stop'

if ($Runs -lt 1) {
    throw 'Runs must be at least 1.'
}
if ($TimeoutSeconds -lt 1) {
    throw 'TimeoutSeconds must be at least 1.'
}

$workspace = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$targetRoot = Join-Path $workspace 'target\isolated-cli-tests'
$toolUserProfile = if ($env:USERPROFILE) { $env:USERPROFILE } else { [Environment]::GetFolderPath('UserProfile') }
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $toolUserProfile '.cargo' }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $toolUserProfile '.rustup' }
$isolatedNames = @(
    'POEM_CONFIG_DIR', 'CLAUDE_CONFIG_DIR', 'HOME', 'USERPROFILE', 'CARGO_HOME',
    'RUSTUP_HOME', 'TEMP', 'TMP', 'EDITOR', 'VISUAL', 'CARGO_TARGET_DIR'
)
$originalEnvironment = @{}
foreach ($name in $isolatedNames) {
    $originalEnvironment[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
}

try {
    for ($run = 1; $run -le $Runs; $run++) {
        $root = Join-Path $targetRoot ("run-{0}" -f $run)
        $config = Join-Path $root 'config'
        $testHome = Join-Path $root 'home'
        $temp = Join-Path $root 'temp'
        New-Item -ItemType Directory -Force -Path $config, $testHome, $temp | Out-Null

        $env:POEM_CONFIG_DIR = $config
        $env:CLAUDE_CONFIG_DIR = $config
        $env:HOME = $testHome
        $env:USERPROFILE = $testHome
        $env:CARGO_HOME = $cargoHome
        $env:RUSTUP_HOME = $rustupHome
        $env:TEMP = $temp
        $env:TMP = $temp
        Remove-Item Env:EDITOR -ErrorAction SilentlyContinue
        Remove-Item Env:VISUAL -ErrorAction SilentlyContinue
        Remove-Item Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue

        $arguments = @('test', '-p', 'poem-cli', '--lib', '--color', 'never', '--', '--test-threads=1')
        if ($Full) {
            $arguments = @('test', '-p', 'poem-cli', '--color', 'never', '--', '--test-threads=1')
        }
        Write-Host "[isolated-cli-tests] run $run/$Runs (timeout=${TimeoutSeconds}s)"
        $process = Start-Process -FilePath 'cargo' -ArgumentList $arguments -WorkingDirectory $workspace -NoNewWindow -PassThru
        if (-not $process.WaitForExit($TimeoutSeconds * 1000)) {
            try {
                $process.Kill($true)
                $process.WaitForExit()
            }
            catch {
                Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
            }
            throw "CLI test run $run exceeded ${TimeoutSeconds}s and was terminated."
        }
        if ($process.ExitCode -ne 0) {
            exit $process.ExitCode
        }
    }
}
finally {
    foreach ($name in $isolatedNames) {
        $value = $originalEnvironment[$name]
        if ($null -eq $value) {
            Remove-Item "Env:$name" -ErrorAction SilentlyContinue
        }
        else {
            [Environment]::SetEnvironmentVariable($name, $value, 'Process')
        }
    }
}
