param([switch]$SkipBuild)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Push-Location $repo
try {
    if (-not $SkipBuild) {
        & cargo build -p poem-cli --example plugin_package_probe
        if ($LASTEXITCODE -ne 0) { throw 'Package probe build failed' }
        & cargo build --release -p poem-plugin-sdk --example echo
        if ($LASTEXITCODE -ne 0) { throw 'Rust sample build failed' }
        & dotnet build docs/examples/plugins/dotnet-echo/src/PoemEcho.csproj -c Release -o docs/examples/plugins/dotnet-echo/bin --nologo
        if ($LASTEXITCODE -ne 0) { throw '.NET sample build failed' }
    }
    New-Item -ItemType Directory -Force docs/examples/plugins/rust-echo/bin | Out-Null
    Copy-Item -LiteralPath target/release/examples/echo.exe -Destination docs/examples/plugins/rust-echo/bin/poem-rust-echo.exe -Force
    foreach ($name in @('node-echo', 'python-echo', 'rust-echo', 'dotnet-echo')) {
        & ./target/debug/examples/plugin_package_probe.exe (Join-Path $repo "docs/examples/plugins/$name")
        if ($LASTEXITCODE -ne 0) { throw "Package execution failed: $name" }
        Write-Output "PASS $name"
    }
} finally { Pop-Location }
