param(
  [string]$LegacyRoot = "D:/Desktop/PoemAI/PoemAI",
  [string]$ScenarioModule = $env:POEM_TUI_LEGACY_SCENARIO_MODULE,
  [string]$BunBinary = $env:POEM_TUI_LEGACY_BUN_BINARY,
  [string]$BootstrapPath = "target/tui-legacy-snapshots/legacy-static-render-bridge.generated.tsx"
)

$ErrorActionPreference = "Stop"

function Fail-Closed {
  param(
    [string]$Reason,
    [int]$ExitCode = 2
  )
  Write-Error "blocked: $Reason"
  exit $ExitCode
}

function Resolve-WorkspacePath {
  param([string]$PathText)
  if ([string]::IsNullOrWhiteSpace($PathText)) {
    return $null
  }
  if ([System.IO.Path]::IsPathRooted($PathText)) {
    return $PathText
  }
  return (Join-Path (Get-Location) $PathText)
}

function Resolve-BunBinary {
  param(
    [string]$RequestedBun,
    [string]$ResolvedLegacyRoot
  )
  if (-not [string]::IsNullOrWhiteSpace($RequestedBun)) {
    $candidate = Resolve-WorkspacePath $RequestedBun
    if (Test-Path -LiteralPath $candidate -PathType Leaf) {
      return $candidate
    }
    Fail-Closed "POEM_TUI_LEGACY_BUN_BINARY does not point to an executable file: $RequestedBun"
  }

  $legacyBundledBun = Join-Path $ResolvedLegacyRoot "bin/bun.exe"
  if (Test-Path -LiteralPath $legacyBundledBun -PathType Leaf) {
    return $legacyBundledBun
  }

  $pathBun = Get-Command bun -ErrorAction SilentlyContinue
  if ($pathBun -and $pathBun.Source) {
    if ($pathBun.Source.EndsWith("bun.ps1")) {
      $npmBunExe = Join-Path (Split-Path -Parent $pathBun.Source) "node_modules/bun/bin/bun.exe"
      if (Test-Path -LiteralPath $npmBunExe -PathType Leaf) {
        return $npmBunExe
      }
    }
    return $pathBun.Source
  }

  Fail-Closed "no Bun runtime found; set POEM_TUI_LEGACY_BUN_BINARY or install bun on PATH"
}

$resolvedLegacyRoot = Resolve-WorkspacePath $LegacyRoot
if (-not (Test-Path -LiteralPath $resolvedLegacyRoot -PathType Container)) {
  Fail-Closed "legacy root does not exist: $LegacyRoot"
}

$legacyStaticRender = Join-Path $resolvedLegacyRoot "src/utils/staticRender.tsx"
if (-not (Test-Path -LiteralPath $legacyStaticRender -PathType Leaf)) {
  Fail-Closed "legacy staticRender.tsx is missing: $legacyStaticRender"
}

foreach ($requiredEnv in @(
    "POEM_TUI_LEGACY_SNAPSHOT_OUT",
    "POEM_TUI_LEGACY_SOURCE",
    "POEM_TUI_LEGACY_SCENARIO",
    "POEM_TUI_LEGACY_UI",
    "POEM_TUI_LEGACY_GATE"
  )) {
  if ([string]::IsNullOrWhiteSpace([Environment]::GetEnvironmentVariable($requiredEnv))) {
    Fail-Closed "missing required collector environment variable: $requiredEnv"
  }
}

if ($BootstrapPath -eq "target/tui-legacy-snapshots/legacy-static-render-bridge.generated.tsx") {
  $selectorId = "$($env:POEM_TUI_LEGACY_UI)-$($env:POEM_TUI_LEGACY_GATE)-$PID" -replace '[^A-Za-z0-9_.-]', '-'
  $BootstrapPath = "target/tui-legacy-snapshots/legacy-static-render-bridge.$selectorId.generated.tsx"
}

$resolvedScenarioModule = Resolve-WorkspacePath $ScenarioModule
if (-not (Test-Path -LiteralPath $resolvedScenarioModule -PathType Leaf)) {
  Fail-Closed "missing real scenario module; set POEM_TUI_LEGACY_SCENARIO_MODULE to a TS/TSX module that exports renderLegacyTuiScenario/default"
}

$resolvedLegacySource = Resolve-WorkspacePath $env:POEM_TUI_LEGACY_SOURCE
if (-not (Test-Path -LiteralPath $resolvedLegacySource -PathType Leaf)) {
  Fail-Closed "legacy source does not exist: $($env:POEM_TUI_LEGACY_SOURCE)"
}
$env:POEM_TUI_LEGACY_SOURCE = $resolvedLegacySource

$resolvedSnapshotOut = Resolve-WorkspacePath $env:POEM_TUI_LEGACY_SNAPSHOT_OUT
$snapshotDir = Split-Path -Parent $resolvedSnapshotOut
if ($snapshotDir) {
  New-Item -ItemType Directory -Force -Path $snapshotDir | Out-Null
}
$env:POEM_TUI_LEGACY_SNAPSHOT_OUT = $resolvedSnapshotOut

$resolvedBootstrapPath = Resolve-WorkspacePath $BootstrapPath
$bootstrapDir = Split-Path -Parent $resolvedBootstrapPath
if ($bootstrapDir) {
  New-Item -ItemType Directory -Force -Path $bootstrapDir | Out-Null
}
$bridgeLogPath = Join-Path $bootstrapDir "legacy-static-render-bridge.last.log"
$bridgeBaseName = [System.IO.Path]::GetFileNameWithoutExtension($resolvedBootstrapPath)
$legacyBridgeLauncherPath = Join-Path $bootstrapDir "$bridgeBaseName.launcher.generated.mjs"
$probePath = Join-Path $bootstrapDir "$bridgeBaseName.probe.generated.tsx"

$resolvedBun = Resolve-BunBinary -RequestedBun $BunBinary -ResolvedLegacyRoot $resolvedLegacyRoot

$bootstrap = @'
import * as fs from 'node:fs/promises'
import * as path from 'node:path'
import { PassThrough } from 'node:stream'
import { pathToFileURL } from 'node:url'
import * as React from 'react'

type LegacyScenarioResult =
  | unknown
  | {
      node?: unknown
      element?: unknown
      columns?: number
      renderer?: 'renderToAnsiString' | 'renderToString'
    }

function requireEnv(name: string): string {
  const value = process.env[name]
  if (!value || value.trim() === '') {
    throw new Error(`missing_env:${name}`)
  }
  return value
}

function normalizePathForHeader(value: string): string {
  return value.replaceAll('\\', '/')
}

function requirePositiveInteger(value: number, name: string): number {
  if (!Number.isInteger(value) || value <= 0) {
    throw new Error(`invalid_${name}:${value}`)
  }
  return value
}

function isRenderEnvelope(value: LegacyScenarioResult): value is {
  node?: unknown
  element?: unknown
  columns?: number
  renderer?: 'renderToAnsiString' | 'renderToString'
} {
  return (
    !!value &&
    typeof value === 'object' &&
    ('node' in value || 'element' in value || 'columns' in value || 'renderer' in value)
  )
}

function extractFirstFrame(output: string): string {
  const syncStart = '\x1B[?2026h'
  const syncEnd = '\x1B[?2026l'
  const startIndex = output.indexOf(syncStart)
  if (startIndex === -1) {
    return output
  }
  const contentStart = startIndex + syncStart.length
  const endIndex = output.indexOf(syncEnd, contentStart)
  if (endIndex === -1) {
    return output
  }
  return output.slice(contentStart, endIndex)
}

async function renderWithLegacyInkFallback(
  legacyRoot: string,
  node: unknown,
  columns: number,
): Promise<string> {
  const ink = await import(pathToFileURL(path.join(legacyRoot, 'src', 'ink.ts')).href)
  if (typeof ink.render !== 'function') {
    throw new Error('legacy_ink_render_missing')
  }

  let output = ''
  const stream = new PassThrough()
  ;(stream as unknown as { columns: number }).columns = columns
  stream.on('data', chunk => {
    output += chunk.toString()
  })

  const instance = await ink.render(React.createElement(React.Fragment, null, node), {
    stdout: stream as unknown as NodeJS.WriteStream,
    patchConsole: false,
  })
  await new Promise(resolve => setTimeout(resolve, 50))
  instance.unmount?.()
  await new Promise(resolve => setTimeout(resolve, 0))
  return extractFirstFrame(output)
}

async function main(): Promise<void> {
  console.log('bridge_step:main_start')
  const legacyRoot = requireEnv('POEM_TUI_LEGACY_ROOT')
  const staticRenderPath = path.join(legacyRoot, 'src', 'utils', 'staticRender.tsx')
  const scenarioModulePath = requireEnv('POEM_TUI_LEGACY_SCENARIO_MODULE')
  const snapshotOut = requireEnv('POEM_TUI_LEGACY_SNAPSHOT_OUT')
  const scenario = requireEnv('POEM_TUI_LEGACY_SCENARIO')
  const legacySource = requireEnv('POEM_TUI_LEGACY_SOURCE')
  const ui = requireEnv('POEM_TUI_LEGACY_UI')
  const gate = requireEnv('POEM_TUI_LEGACY_GATE')
  const columns = requirePositiveInteger(Number.parseInt(process.env.POEM_TUI_LEGACY_COLUMNS ?? '80', 10), 'columns')
  console.log(`bridge_step:env_loaded:scenario=${scenario}:ui=${ui}:gate=${gate}:columns=${columns}`)

  const staticRenderStats = await fs.stat(staticRenderPath)
  const scenarioModuleStats = await fs.stat(scenarioModulePath)
  const legacySourceStats = await fs.stat(legacySource)
  console.log('bridge_step:stats_loaded')
  const staticRender = await import(pathToFileURL(staticRenderPath).href)
  console.log(`bridge_step:static_render_imported:exports=${Object.keys(staticRender).join(',')}`)
  const scenarioModule = await import(pathToFileURL(scenarioModulePath).href)
  console.log(`bridge_step:scenario_imported:exports=${Object.keys(scenarioModule).join(',')}`)
  const factory = scenarioModule.renderLegacyTuiScenario ?? scenarioModule.default
  if (typeof factory !== 'function') {
    throw new Error('scenario_module_missing_factory: expected renderLegacyTuiScenario or default function')
  }
  console.log('bridge_step:factory_resolved')

  const renderedResult = (await factory({
    scenario,
    legacySource,
    ui,
    gate,
    columns,
  })) as LegacyScenarioResult
  console.log('bridge_step:scenario_rendered')

  const node =
    isRenderEnvelope(renderedResult)
      ? renderedResult.node ?? renderedResult.element
      : renderedResult
  const selectedColumns =
    isRenderEnvelope(renderedResult) && typeof renderedResult.columns === 'number'
      ? requirePositiveInteger(renderedResult.columns, 'columns')
      : columns
  const rendererName =
    isRenderEnvelope(renderedResult) && renderedResult.renderer === 'renderToString'
      ? 'renderToString'
      : 'renderToAnsiString'

  if (node === undefined || node === null || node === false) {
    throw new Error('scenario_module_returned_no_renderable_node')
  }
  if (typeof staticRender[rendererName] !== 'function') {
    throw new Error(`legacy_static_render_missing:${rendererName}`)
  }
  console.log(`bridge_step:renderer_selected:${rendererName}:columns=${selectedColumns}`)

  const originalExit = process.exit
  let interceptedExitCode: string | number | null | undefined = undefined
  ;(process as unknown as { exit: typeof process.exit }).exit = ((code?: string | number | null | undefined) => {
    interceptedExitCode = code
    console.log(`bridge_step:process_exit_intercepted:${code ?? 0}`)
    return undefined as never
  }) as typeof process.exit
  let frame: string
  let rendererExecution = rendererName
  const renderTimeoutMs = Number.parseInt(process.env.POEM_TUI_LEGACY_RENDER_TIMEOUT_MS ?? '10000', 10)
  const keepAlive = setInterval(() => {}, 1000)
  try {
    const rendered = await Promise.race([
      staticRender[rendererName](node, selectedColumns).then((value: string) => ({
        kind: 'frame' as const,
        value,
      })),
      new Promise<{ kind: 'timeout' }>(resolve =>
        setTimeout(() => resolve({ kind: 'timeout' }), renderTimeoutMs),
      ),
    ])
    if (rendered.kind === 'frame') {
      frame = rendered.value
    } else {
      console.log(`bridge_step:static_render_timeout_fallback:legacy_ink_frame:timeout_ms=${renderTimeoutMs}`)
      rendererExecution = `${rendererName}+legacyInkFrameFallback`
      frame = await renderWithLegacyInkFallback(legacyRoot, node, selectedColumns)
    }
  } finally {
    clearInterval(keepAlive)
    ;(process as unknown as { exit: typeof process.exit }).exit = originalExit
  }
  if (interceptedExitCode !== undefined && interceptedExitCode !== null && interceptedExitCode !== 0) {
    throw new Error(`legacy_static_render_exit_code:${interceptedExitCode}`)
  }
  console.log(`bridge_step:frame_rendered:chars=${typeof frame === 'string' ? frame.length : -1}`)
  if (typeof frame !== 'string' || frame.trim().length === 0) {
    throw new Error('legacy_static_render_returned_empty_frame')
  }
  if (frame.includes('template:true') || frame.includes('Rust snapshot reused as legacy evidence')) {
    throw new Error('legacy_static_render_returned_forbidden_substitute_marker')
  }
  if (frame.includes('configAccessedBeforeAllowed') || frame.includes('在允许之前访问了配置')) {
    throw new Error('legacy_static_render_returned_config_gate_error_frame')
  }

  const header = [
    `scenario: ${scenario}`,
    `ui: ${ui}`,
    `gate: ${gate}`,
    `legacy_source: ${normalizePathForHeader(legacySource)}`,
    `legacy_renderer: ${rendererName}`,
    `legacy_renderer_execution: ${rendererExecution}`,
    'capture_kind: legacy_ink_render',
    `scenario_module: ${normalizePathForHeader(scenarioModulePath)}`,
    `scenario_module_bytes: ${scenarioModuleStats.size}`,
    `legacy_static_render: ${normalizePathForHeader(staticRenderPath)}`,
    `legacy_static_render_bytes: ${staticRenderStats.size}`,
    `legacy_renderer_module: ${normalizePathForHeader(staticRenderPath)}`,
    `legacy_renderer_export: ${rendererName}`,
    `legacy_columns: ${selectedColumns}`,
    `legacy_source_bytes: ${legacySourceStats.size}`,
    'capture_body_format: fenced_ansi',
    '',
    '```ansi',
    frame.replace(/\s+$/u, ''),
    '```',
    '',
  ].join('\n')

  await fs.mkdir(path.dirname(snapshotOut), { recursive: true })
  await fs.writeFile(snapshotOut, header, 'utf8')
  const writtenStats = await fs.stat(snapshotOut)
  console.log(`snapshot_written:${snapshotOut}:bytes=${writtenStats.size}`)
}

main().catch(error => {
  console.error(`blocked: legacy_static_render_bridge_failed:${error instanceof Error ? error.message : String(error)}`)
  process.exit(2)
})
'@

Set-Content -LiteralPath $resolvedBootstrapPath -Value $bootstrap -Encoding UTF8

$env:POEM_TUI_LEGACY_ROOT = $resolvedLegacyRoot
$env:POEM_TUI_LEGACY_SCENARIO_MODULE = $resolvedScenarioModule
$bootstrapFileUrl = ([System.Uri]$resolvedBootstrapPath).AbsoluteUri
$launcher = @"
await import('$bootstrapFileUrl')
"@
Set-Content -LiteralPath $legacyBridgeLauncherPath -Value $launcher -Encoding UTF8

$probe = @'
import * as fs from 'node:fs/promises'
import * as path from 'node:path'
import { pathToFileURL } from 'node:url'

async function checkFile(label: string, filePath: string): Promise<void> {
  try {
    const stats = await fs.stat(filePath)
    console.log(`probe:${label}:stat_ok:size=${stats.size}:directory=${stats.isDirectory()}`)
    if (!stats.isDirectory()) {
      const text = await fs.readFile(filePath, 'utf8')
      console.log(`probe:${label}:read_ok:chars=${text.length}`)
    }
  } catch (error) {
    console.log(`probe:${label}:read_failed:${error instanceof Error ? error.message : String(error)}`)
  }
}

async function checkImport(label: string, filePath: string): Promise<void> {
  try {
    const imported = await import(pathToFileURL(filePath).href)
    console.log(`probe:${label}:import_ok:exports=${Object.keys(imported).join(',')}`)
  } catch (error) {
    console.log(`probe:${label}:import_failed:${error instanceof Error ? error.message : String(error)}`)
  }
}

async function main(): Promise<void> {
  const legacyRoot = process.env.POEM_TUI_LEGACY_ROOT
  const legacySource = process.env.POEM_TUI_LEGACY_SOURCE
  const scenarioModule = process.env.POEM_TUI_LEGACY_SCENARIO_MODULE
  if (!legacyRoot || !legacySource || !scenarioModule) {
    throw new Error('probe_missing_required_env')
  }
  const staticRender = path.join(legacyRoot, 'src', 'utils', 'staticRender.tsx')
  const tsconfig = path.join(legacyRoot, 'tsconfig.json')
  await checkFile('legacy_root', legacyRoot)
  await checkFile('legacy_tsconfig', tsconfig)
  await checkFile('legacy_static_render', staticRender)
  await checkFile('legacy_source', legacySource)
  await checkFile('scenario_module', scenarioModule)
  await checkImport('legacy_static_render', staticRender)
  await checkImport('legacy_source', legacySource)
  await checkImport('scenario_module', scenarioModule)
}

main().catch(error => {
  console.log(`probe:failed:${error instanceof Error ? error.message : String(error)}`)
  process.exit(2)
})
'@
Set-Content -LiteralPath $probePath -Value $probe -Encoding UTF8

$previousLocation = Get-Location
$previousErrorActionPreference = $ErrorActionPreference
$bridgeOutputText = ""
$bridgeExitCode = 1
try {
  $ErrorActionPreference = "Continue"
  Set-Location -LiteralPath $resolvedLegacyRoot
  for ($attempt = 1; $attempt -le 5; $attempt += 1) {
    $bridgeOutput = & $resolvedBun run $legacyBridgeLauncherPath 2>&1
    $bridgeExitCode = $LASTEXITCODE
    $bridgeOutputText = ($bridgeOutput | Out-String)
    if ($bridgeExitCode -eq 0 -and $bridgeOutputText -match "snapshot_written:") {
      break
    }
    if ($bridgeOutputText -notmatch "EPERM reading") {
      break
    }
    if ($attempt -lt 5) {
      Start-Sleep -Milliseconds (500 * $attempt)
    }
  }
}
finally {
  $ErrorActionPreference = $previousErrorActionPreference
  Set-Location -LiteralPath $previousLocation
}
$probeOutputText = ""
if ($bridgeExitCode -ne 0 -or $bridgeOutputText -notmatch "snapshot_written:") {
  $previousLocation = Get-Location
  $previousErrorActionPreference = $ErrorActionPreference
  try {
    $ErrorActionPreference = "Continue"
    Set-Location -LiteralPath $resolvedLegacyRoot
    $probeOutput = & $resolvedBun run $probePath 2>&1
  }
  finally {
    $ErrorActionPreference = $previousErrorActionPreference
    Set-Location -LiteralPath $previousLocation
  }
  $probeOutputText = ($probeOutput | Out-String)
}
@(
  "legacy_static_render_bridge_log_version: 1",
  "ui: $($env:POEM_TUI_LEGACY_UI)",
  "gate: $($env:POEM_TUI_LEGACY_GATE)",
  "scenario: $($env:POEM_TUI_LEGACY_SCENARIO)",
  "working_directory: $resolvedLegacyRoot",
  "bun_binary: $resolvedBun",
  "bootstrap: $resolvedBootstrapPath",
  "bootstrap_file_url: $bootstrapFileUrl",
  "launcher: $legacyBridgeLauncherPath",
  "probe: $probePath",
  "snapshot_out: $resolvedSnapshotOut",
  "scenario_module: $resolvedScenarioModule",
  "legacy_source: $resolvedLegacySource",
  "exit_code: $bridgeExitCode",
  "",
  "stdout_stderr:",
  $bridgeOutputText,
  "",
  "diagnostic_probe:",
  $probeOutputText
) | Set-Content -LiteralPath $bridgeLogPath -Encoding UTF8
if ($bridgeExitCode -ne 0) {
  $bridgeReason = $bridgeOutputText.Trim()
  if ([string]::IsNullOrWhiteSpace($bridgeReason)) {
    $bridgeReason = "no stderr/stdout captured"
  }
  $probeSummary = $probeOutputText.Trim()
  if (-not [string]::IsNullOrWhiteSpace($probeSummary)) {
    $bridgeReason = "$bridgeReason probe=$probeSummary"
  }
  if ($probeOutputText -match "probe:legacy_static_render:read_ok" -and $probeOutputText -match "probe:legacy_static_render:import_failed:.*EPERM") {
    $bridgeReason = "diagnosis=bun_tsx_loader_eperm_after_fs_read_ok $bridgeReason"
  } elseif ($bridgeOutputText -match "legacy_static_render_timeout_ms:\d+") {
    $bridgeReason = "diagnosis=legacy_static_render_timeout_waiting_for_ink_exit $bridgeReason"
  }
  Fail-Closed "legacy staticRender bridge failed for $($env:POEM_TUI_LEGACY_UI):$($env:POEM_TUI_LEGACY_GATE) exit=$bridgeExitCode log=$bridgeLogPath detail=$bridgeReason"
}

if ($bridgeOutputText -notmatch "snapshot_written:") {
  Fail-Closed "legacy staticRender bridge exited without executing snapshot writer: $resolvedBootstrapPath log=$bridgeLogPath diagnosis=bridge_completed_without_snapshot_written"
}

if (-not (Test-Path -LiteralPath $resolvedSnapshotOut -PathType Leaf)) {
  Fail-Closed "legacy staticRender bridge did not write snapshot: $resolvedSnapshotOut log=$bridgeLogPath"
}

$snapshotText = Get-Content -LiteralPath $resolvedSnapshotOut -Raw
if ($snapshotText -notmatch "legacy_static_render:" -or $snapshotText -notmatch "scenario_module:" -or $snapshotText -notmatch "legacy_renderer_export:" -or $snapshotText -notmatch "legacy_columns:\s*\d+" -or $snapshotText -notmatch "capture_body_format:\s*fenced_ansi" -or $snapshotText -notmatch "capture_kind:\s*legacy_ink_render") {
  Fail-Closed "legacy staticRender bridge wrote incomplete provenance"
}

Write-Output "legacy_static_render_bridge=ok ui=$($env:POEM_TUI_LEGACY_UI) gate=$($env:POEM_TUI_LEGACY_GATE)"
