param([switch]$Check)
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$revision = '28.2.13676358'
$ndk = if ($env:ANDROID_NDK_HOME) { $env:ANDROID_NDK_HOME } else { Join-Path $root "environment/android-sdk/ndk/$revision" }
$properties = Join-Path $ndk 'source.properties'
if (!(Test-Path -LiteralPath $properties) -or !(Select-String -LiteralPath $properties -Pattern "^Pkg.Revision\s*=\s*$([regex]::Escape($revision))\s*$")) {
    throw "Install Android NDK $revision under environment/android-sdk/ndk, or set ANDROID_NDK_HOME to that revision."
}
$bin = Join-Path $ndk 'toolchains/llvm/prebuilt/windows-x86_64/bin'
$compiler = Join-Path $bin 'aarch64-linux-android29-clang.cmd'
$strip = Join-Path $bin 'llvm-strip.exe'
$work = Join-Path $root 'build/sandbox-poemfs-windows'
$source = Join-Path $root 'app/src/main/cpp/poemfs/poemfs.c'
$target = Join-Path $root 'app/src/main/jniLibs/arm64-v8a/libpoemfs.so'
$manifest = Join-Path $PSScriptRoot 'poemfs.properties'
New-Item -ItemType Directory -Path $work -Force | Out-Null
$object = Join-Path $work 'poemfs.so'
$built = Join-Path $work 'libpoemfs.so'
$flags = @('-O2', '-fPIC', '-shared', "-ffile-prefix-map=$work=.", "-ffile-prefix-map=$root=.",
    '-Wno-unused-command-line-argument', '-Wall', '-Wextra', '-Werror',
    '-Wl,-z,max-page-size=16384', '-Wl,-z,noexecstack', '-Wl,--build-id=none', '-Wl,-soname,libpoemfs.so')
& $compiler @flags -o $object $source
if ($LASTEXITCODE -ne 0) { throw "Poem filesystem compilation failed ($LASTEXITCODE)." }
& $strip -o $built $object
if ($LASTEXITCODE -ne 0) { throw "Poem filesystem stripping failed ($LASTEXITCODE)." }
$sourceHash = (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash.ToLowerInvariant()
$artifactHash = (Get-FileHash -LiteralPath $built -Algorithm SHA256).Hash.ToLowerInvariant()
$metadata = "ndk.revision=$revision`nsource.sha256=$sourceHash`nartifact.sha256=$artifactHash`n"
if ($Check) {
    if ((Get-FileHash -LiteralPath $target -Algorithm SHA256).Hash.ToLowerInvariant() -ne $artifactHash) {
        throw 'Bundled libpoemfs.so differs from the current source build.'
    }
    if (!(Test-Path -LiteralPath $manifest) -or [IO.File]::ReadAllText($manifest).Replace("`r`n", "`n") -ne $metadata) {
        throw 'Filesystem source/artifact metadata is stale.'
    }
    Write-Output "Poem filesystem verified: $artifactHash"
} else {
    Copy-Item -LiteralPath $built -Destination $target -Force
    [IO.File]::WriteAllText($manifest, $metadata, [Text.Encoding]::ASCII)
    Write-Output "Poem filesystem rebuilt: $artifactHash"
}
