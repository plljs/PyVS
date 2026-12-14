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

const FILE_PATH = 'src/components/StructuredDiffList/FileListProbe.ts'
const FIRST_LINE = 'export type FileListProbe = { status: string }'
const FILE_CONTENT = [
  FIRST_LINE,
  '',
  'export function describeProbe(status: string): string {',
  '  return `probe:${status}`',
  '}',
  '',
  'export function summarizeProbe(files: string[]): string {',
  '  return files.join(", ")',
  '}',
  '',
  'export const probeDefaults = {',
  '  status: "queued",',
  '  visible: true,',
  '}',
].join('\n')

const HUNKS = [
  {
    oldStart: 1,
    newStart: 1,
    oldLines: 5,
    newLines: 6,
    lines: [
      ' export type FileListProbe = { status: string }',
      ' ',
      ' export function describeProbe(status: string): string {',
      '-  return `probe:${status}`',
      '+  const normalized = status.trim().toLowerCase()',
      '+  return `probe:${normalized}`',
      ' }',
    ],
  },
  {
    oldStart: 7,
    newStart: 8,
    oldLines: 7,
    newLines: 8,
    lines: [
      ' export function summarizeProbe(files: string[]): string {',
      '-  return files.join(", ")',
      '+  return files.map(file => file.replace(/^src\\//u, "")).join(", ")',
      ' }',
      ' ',
      ' export const probeDefaults = {',
      '-  status: "queued",',
      '+  status: "ready",',
      '   visible: true,',
      ' }',
    ],
  },
]

export async function renderLegacyTuiScenario(context: LegacyScenarioContext) {
  if (context.scenario !== 'diff.file_list') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'Diff') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.file_list_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  const structuredDiffListModule = await import(pathToFileURL(context.legacySource).href)
  const legacyInkModule = await import(pathToFileURL(path.join(legacySrcRoot, 'ink.ts')).href)
  const legacyAppStateModule = await import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href)

  const StructuredDiffList = structuredDiffListModule.StructuredDiffList
  const Box = legacyInkModule.Box
  const Text = legacyInkModule.Text
  const AppStateProvider = legacyAppStateModule.AppStateProvider

  if (typeof StructuredDiffList !== 'function') {
    throw new Error('legacy_diff_file_list_missing_export:StructuredDiffList')
  }
  for (const [name, value] of Object.entries({ Box, Text, AppStateProvider })) {
    if (typeof value !== 'function') {
      throw new Error(`legacy_diff_file_list_missing_export:${name}`)
    }
  }

  const width = Math.min(Math.max(context.columns, 80), 96)
  const node = (
    <AppStateProvider>
      <Box flexDirection="column" width="100%">
        <Text dimColor>file_list:multi_hunk:normal</Text>
        <StructuredDiffList
          hunks={HUNKS}
          dim={false}
          filePath={FILE_PATH}
          firstLine={FIRST_LINE}
          fileContent={FILE_CONTENT}
          width={width - 2}
        />
        <Text dimColor>file_list:multi_hunk:dim</Text>
        <StructuredDiffList
          hunks={HUNKS.map(hunk => ({ ...hunk, newStart: hunk.newStart + 20, oldStart: hunk.oldStart + 20 }))}
          dim={true}
          filePath={FILE_PATH}
          firstLine={FIRST_LINE}
          fileContent={FILE_CONTENT}
          width={width - 2}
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
