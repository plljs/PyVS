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

const FILE_PATH = 'src/components/StructuredDiff/SyntaxColorProbe.ts'
const FIRST_LINE = 'type Status = "idle" | "running" | "done"'
const FILE_CONTENT = [
  FIRST_LINE,
  '',
  'export function describeStatus(status: Status, count: number): string {',
  '  if (status === "running" && count > 1) {',
  '    return `processing ${count} files`',
  '  }',
  '  return "waiting"',
  '}',
].join('\n')

const PATCH = {
  oldStart: 1,
  newStart: 1,
  oldLines: 8,
  newLines: 10,
  lines: [
    ' type Status = "idle" | "running" | "done"',
    ' ',
    ' export function describeStatus(status: Status, count: number): string {',
    '-  if (status === "running" && count > 1) {',
    '-    return `processing ${count} files`',
    '+  const label = status === "running" ? "processing" : "queued"',
    '+  if (status === "running" && count > 0) {',
    '+    return `${label} ${count.toString()} files`',
    '   }',
    '-  return "waiting"',
    '+  return label',
    ' }',
  ],
}

export async function renderLegacyTuiScenario(context: LegacyScenarioContext) {
  if (context.scenario !== 'diff.syntax_color') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'Diff') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.syntax_color_snapshot') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  const colorDiffModule = await import(pathToFileURL(context.legacySource).href)
  if (typeof colorDiffModule.expectColorDiff !== 'function') {
    throw new Error('legacy_color_diff_expect_export_missing')
  }
  if (colorDiffModule.expectColorDiff() === null) {
    throw new Error('legacy_color_diff_unavailable')
  }

  const structuredDiffModule = await import(pathToFileURL(path.join(legacySrcRoot, 'components', 'StructuredDiff.tsx')).href)
  const legacyInkModule = await import(pathToFileURL(path.join(legacySrcRoot, 'ink.ts')).href)
  const legacyAppStateModule = await import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href)

  const StructuredDiff = structuredDiffModule.StructuredDiff
  const Box = legacyInkModule.Box
  const Text = legacyInkModule.Text
  const AppStateProvider = legacyAppStateModule.AppStateProvider

  if (!StructuredDiff || (typeof StructuredDiff !== 'function' && typeof StructuredDiff !== 'object')) {
    throw new Error('legacy_diff_syntax_color_missing_export:StructuredDiff')
  }

  for (const [name, value] of Object.entries({ Box, Text, AppStateProvider })) {
    if (typeof value !== 'function') {
      throw new Error(`legacy_diff_syntax_color_missing_export:${name}`)
    }
  }

  const width = Math.min(Math.max(context.columns, 80), 96)
  const diffWidth = width - 2
  const node = (
    <AppStateProvider>
      <Box flexDirection="column" width="100%">
        <Text dimColor>syntax_color:typescript:normal</Text>
        <StructuredDiff
          patch={PATCH}
          dim={false}
          filePath={FILE_PATH}
          firstLine={FIRST_LINE}
          fileContent={FILE_CONTENT}
          width={diffWidth}
        />
        <Text dimColor>syntax_color:typescript:dim</Text>
        <StructuredDiff
          patch={{ ...PATCH, newStart: 12, oldStart: 12 }}
          dim={true}
          filePath={FILE_PATH}
          firstLine={FIRST_LINE}
          fileContent={FILE_CONTENT}
          width={diffWidth}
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
