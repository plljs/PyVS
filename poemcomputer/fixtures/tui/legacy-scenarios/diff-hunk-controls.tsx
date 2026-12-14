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

const FILE_PATH = 'src/workflows/HunkControlProbe.ts'
const FIRST_LINE = 'export type ReviewAction = "accept" | "reject" | "defer"'
const FILE_CONTENT = [
  FIRST_LINE,
  '',
  'export function summarizeReview(action: ReviewAction, selectedHunk: number): string {',
  '  const prefix = action === "accept" ? "approved" : "needs-work"',
  '  return `${prefix}:${selectedHunk}`',
  '}',
  '',
  'export const hunkControls = {',
  '  selected: 2,',
  '  allowPartialApply: true,',
  '}',
].join('\n')

const SELECTED_HUNK = {
  oldStart: 3,
  newStart: 3,
  oldLines: 9,
  newLines: 11,
  lines: [
    ' export function summarizeReview(action: ReviewAction, selectedHunk: number): string {',
    '-  const prefix = action === "accept" ? "approved" : "needs-work"',
    '-  return `${prefix}:${selectedHunk}`',
    '+  const prefix = action === "accept" ? "approved" : action === "reject" ? "rejected" : "deferred"',
    '+  const suffix = selectedHunk > 0 ? `hunk-${selectedHunk}` : "file"',
    '+  return `${prefix}:${suffix}`',
    ' }',
    ' ',
    ' export const hunkControls = {',
    '-  selected: 2,',
    '+  selected: 1,',
    '   allowPartialApply: true,',
    ' }',
  ],
}

const REJECT_PREVIEW_HUNK = {
  oldStart: 16,
  newStart: 18,
  oldLines: 7,
  newLines: 7,
  lines: [
    ' export function renderDecisionBadge(action: ReviewAction): string {',
    '-  if (action === "accept") return "Apply"',
    '-  return "Skip"',
    '+  if (action === "accept") return "Accept hunk"',
    '+  if (action === "reject") return "Reject hunk"',
    '+  return "Review later"',
    ' }',
  ],
}

function applyStdinShim() {
  Object.assign(process.stdin, {
    isTTY: true,
    ref: () => process.stdin,
    setEncoding: () => process.stdin,
    setRawMode: () => process.stdin,
    unref: () => process.stdin,
  })
}

export async function renderLegacyTuiScenario(context: LegacyScenarioContext) {
  if (context.scenario !== 'diff.hunk_controls') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'Diff') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.hunk_control_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  process.env.POEM_CODE_NO_FLICKER = '1'
  applyStdinShim()

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  const terminalQuerierModule = await import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'terminal-querier.ts')).href)
  const TerminalQuerier = terminalQuerierModule.TerminalQuerier
  if (typeof TerminalQuerier === 'function') {
    TerminalQuerier.prototype.send = () => Promise.resolve(undefined)
    TerminalQuerier.prototype.flush = () => Promise.resolve()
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
    throw new Error('legacy_diff_hunk_controls_missing_export:StructuredDiff')
  }
  for (const [name, value] of Object.entries({ Box, Text, AppStateProvider })) {
    if (typeof value !== 'function') {
      throw new Error(`legacy_diff_hunk_controls_missing_export:${name}`)
    }
  }

  const width = Math.min(Math.max(context.columns, 96), 112)
  const diffWidth = width - 4
  const node = (
    <AppStateProvider>
      <Box flexDirection="column" width="100%">
        <Text dimColor>hunk_controls:file={FILE_PATH}</Text>
        <Box flexDirection="row">
          <Text bold color="background" inverse>
            {' '}
            Accept selected hunk
            {' '}
          </Text>
          <Text> </Text>
          <Text dimColor>Reject hunk</Text>
          <Text dimColor>  selected=1/2  mode=partial apply</Text>
        </Box>
        <StructuredDiff
          patch={SELECTED_HUNK}
          dim={false}
          filePath={FILE_PATH}
          firstLine={FIRST_LINE}
          fileContent={FILE_CONTENT}
          width={diffWidth}
        />
        <Box flexDirection="row">
          <Text dimColor>Accept hunk</Text>
          <Text> </Text>
          <Text bold color="background" inverse>
            {' '}
            Reject selected hunk
            {' '}
          </Text>
          <Text dimColor>  selected=2/2  mode=partial apply</Text>
        </Box>
        <StructuredDiff
          patch={REJECT_PREVIEW_HUNK}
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
