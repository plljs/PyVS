import { pathToFileURL } from 'node:url'
import * as path from 'node:path'
import * as React from 'react'

type LegacyScenarioContext = {
  scenario: string
  legacySource: string
  ui: string
  gate: string
  columns: number
}

const FILE_PATH = 'src/components/StructuredDiff/SideBySideSizingProbe.ts'
const FIRST_LINE = 'export function renderSizingProbe(input: string): string {'
const FILE_CONTENT = [
  FIRST_LINE,
  '  const normalized = input.trim().toLowerCase()',
  '  const segments = normalized.split(":")',
  '  return segments.map(segment => segment.padEnd(12, ".")).join(" | ")',
  '}',
  '',
  'export const sizingProbeDefaults = {',
  '  mode: "wide-terminal",',
  '  columns: 120,',
  '}',
].join('\n')

const PATCH = {
  oldStart: 101,
  newStart: 101,
  oldLines: 10,
  newLines: 12,
  lines: [
    ' export function renderSizingProbe(input: string): string {',
    '-  const normalized = input.trim().toLowerCase()',
    '-  const segments = normalized.split(":")',
    '-  return segments.map(segment => segment.padEnd(12, ".")).join(" | ")',
    '+  const normalized = input.trim().replaceAll("\\\\", "/").toLowerCase()',
    '+  const segments = normalized.split(":").filter(Boolean)',
    '+  const padded = segments.map(segment => segment.padEnd(18, "."))',
    '+  return padded.join(" | ")',
    ' }',
    ' ',
    ' export const sizingProbeDefaults = {',
    '-  mode: "wide-terminal",',
    '+  mode: "fullscreen-split-gutter",',
    '   columns: 120,',
    ' }',
  ],
}

export async function renderLegacyTuiScenario(context: LegacyScenarioContext) {
  if (context.scenario !== 'diff.side_by_side_sizing') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'Diff') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.side_by_side_sizing_snapshot') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  process.env.POEM_CODE_NO_FLICKER = '1'

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  const colorDiffModule = await import(pathToFileURL(path.join(legacySrcRoot, 'components', 'StructuredDiff', 'colorDiff.ts')).href)
  if (typeof colorDiffModule.expectColorDiff !== 'function') {
    throw new Error('legacy_color_diff_expect_export_missing')
  }
  if (colorDiffModule.expectColorDiff() === null) {
    throw new Error('legacy_color_diff_unavailable')
  }

  const structuredDiffModule = await import(pathToFileURL(context.legacySource).href)
  const legacyInkModule = await import(pathToFileURL(path.join(legacySrcRoot, 'ink.ts')).href)
  const legacyAppStateModule = await import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href)

  const StructuredDiff = structuredDiffModule.StructuredDiff
  const Box = legacyInkModule.Box
  const Text = legacyInkModule.Text
  const AppStateProvider = legacyAppStateModule.AppStateProvider

  if (!StructuredDiff || (typeof StructuredDiff !== 'function' && typeof StructuredDiff !== 'object')) {
    throw new Error('legacy_diff_side_by_side_sizing_missing_export:StructuredDiff')
  }
  for (const [name, value] of Object.entries({ Box, Text, AppStateProvider })) {
    if (typeof value !== 'function') {
      throw new Error(`legacy_diff_side_by_side_sizing_missing_export:${name}`)
    }
  }

  const width = Math.min(Math.max(context.columns, 120), 120)
  const wideDiffWidth = width - 2
  const narrowDiffWidth = 44
  const node = (
    <AppStateProvider>
      <Box flexDirection="column" width="100%">
        <Text dimColor>side_by_side_sizing:fullscreen_split:columns={wideDiffWidth}</Text>
        <StructuredDiff
          patch={PATCH}
          dim={false}
          filePath={FILE_PATH}
          firstLine={FIRST_LINE}
          fileContent={FILE_CONTENT}
          width={wideDiffWidth}
        />
        <Text dimColor>side_by_side_sizing:fullscreen_split_dim:columns={wideDiffWidth}</Text>
        <StructuredDiff
          patch={{ ...PATCH, oldStart: 998, newStart: 1001 }}
          dim={true}
          filePath={FILE_PATH}
          firstLine={FIRST_LINE}
          fileContent={FILE_CONTENT}
          width={wideDiffWidth}
        />
        <Text dimColor>side_by_side_sizing:narrow_content:columns={narrowDiffWidth}</Text>
        <StructuredDiff
          patch={{ ...PATCH, oldStart: 1200, newStart: 1200 }}
          dim={false}
          filePath={FILE_PATH}
          firstLine={FIRST_LINE}
          fileContent={FILE_CONTENT}
          width={narrowDiffWidth}
        />
      </Box>
    </AppStateProvider>
  )

  return {
    node,
    columns: width,
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
