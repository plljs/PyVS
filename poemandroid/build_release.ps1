param([Parameter(ValueFromRemainingArguments = $true)][string[]]$GradleArguments)
$ErrorActionPreference = 'Stop'
# Signing credentials are encrypted with Windows DPAPI for the current user.
$signingConfigPath = Join-Path $env:USERPROFILE '.android\poem-release\signing.clixml'
if (-not (Test-Path -LiteralPath $signingConfigPath)) {
    throw "Release signing configuration is missing: $signingConfigPath"
}
$signingConfig = Import-Clixml -LiteralPath $signingConfigPath
if (-not (Test-Path -LiteralPath $signingConfig.Keystore)) {
    throw 'Release keystore is missing. Restore the original signing key before building.'
}
$signingVariables = @('POEM_ANDROID_KEYSTORE', 'POEM_ANDROID_KEY_ALIAS', 'POEM_ANDROID_KEYSTORE_PASSWORD', 'POEM_ANDROID_KEY_PASSWORD')
$previousValues = @{}
foreach ($name in $signingVariables) { $previousValues[$name] = [Environment]::GetEnvironmentVariable($name, 'Process') }
try {
    $env:POEM_ANDROID_KEYSTORE = $signingConfig.Keystore
    $env:POEM_ANDROID_KEY_ALIAS = $signingConfig.Alias
    $env:POEM_ANDROID_KEYSTORE_PASSWORD = $signingConfig.Credential.GetNetworkCredential().Password
    $env:POEM_ANDROID_KEY_PASSWORD = $env:POEM_ANDROID_KEYSTORE_PASSWORD
    # Release Kotlin compilation and universal packaging are memory-heavy; keep one worker and avoid a separate Kotlin daemon heap.
    & (Join-Path $PSScriptRoot 'build.bat') ':app:assembleRelease' '-Dorg.gradle.jvmargs=-Xmx4g -Dfile.encoding=UTF-8' '--max-workers=1' '-Pkotlin.compiler.execution.strategy=in-process' @GradleArguments
    $result = $LASTEXITCODE
} finally {
    foreach ($name in $signingVariables) { [Environment]::SetEnvironmentVariable($name, $previousValues[$name], 'Process') }
}
exit $result
