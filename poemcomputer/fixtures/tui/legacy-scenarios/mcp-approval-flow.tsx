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

export async function renderLegacyTuiScenario(context: LegacyScenarioContext) {
  if (context.scenario !== 'mcp.approval_flow') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'MCP') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.approval_flow_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..', '..')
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

  Object.assign(process.stdin, {
    isTTY: true,
    ref: () => process.stdin,
    setEncoding: () => process.stdin,
    setRawMode: () => process.stdin,
    unref: () => process.stdin,
  })

  const [
    legacyModule,
    appStateModule,
    terminalSizeModule,
    keybindingModule,
    loadKeybindingsModule,
  ] = await Promise.all([
    import(pathToFileURL(context.legacySource).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'components', 'TerminalSizeContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'keybindings', 'KeybindingContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'keybindings', 'loadUserBindings.ts')).href),
  ])

  const ElicitationDialog = legacyModule.ElicitationDialog
  const { AppStateProvider, getDefaultAppState } = appStateModule
  const { TerminalSizeContext } = terminalSizeModule
  const { KeybindingProvider } = keybindingModule
  const { loadKeybindingsSyncWithWarnings } = loadKeybindingsModule

  for (const [name, value] of Object.entries({
    ElicitationDialog,
    AppStateProvider,
    getDefaultAppState,
    KeybindingProvider,
    loadKeybindingsSyncWithWarnings,
  })) {
    if (typeof value !== 'function') {
      throw new Error(`legacy_mcp_approval_flow_missing_export:${name}`)
    }
  }
  if (!TerminalSizeContext?.Provider) {
    throw new Error('legacy_mcp_approval_flow_missing_export:TerminalSizeContext')
  }

  const abortController = new AbortController()
  const event = {
    serverName: 'github-enterprise',
    requestId: 'approval-flow-42',
    signal: abortController.signal,
    params: {
      mode: 'form',
      message:
        'Authorize the GitHub Enterprise MCP server to create an issue, assign reviewers, and attach workspace metadata.',
      requestedSchema: {
        type: 'object',
        properties: {
          issue_title: {
            type: 'string',
            title: 'Issue title',
            description: 'Title that will be sent to GitHub Enterprise.',
            minLength: 8,
            default: 'Rust migration parity audit follow-up',
          },
          priority: {
            type: 'string',
            title: 'Priority',
            description: 'Choose how urgently the server should file this approval.',
            enum: ['low', 'normal', 'high'],
            enumNames: ['Low', 'Normal', 'High'],
            default: 'high',
          },
          include_paths: {
            type: 'array',
            title: 'Include paths',
            description: 'Workspace evidence the server may attach.',
            items: {
              type: 'string',
              enum: ['Cargo.toml', 'crates/poem-cli/src/main.rs', 'fixtures/tui/legacy-tui-snapshot-contract.json'],
              enumNames: ['Cargo manifest', 'CLI entrypoint', 'TUI audit contract'],
            },
            minItems: 1,
            maxItems: 3,
            uniqueItems: true,
            default: ['Cargo.toml', 'fixtures/tui/legacy-tui-snapshot-contract.json'],
          },
          notify_team: {
            type: 'boolean',
            title: 'Notify migration team',
            description: 'Send a follow-up notification after the issue is created.',
            default: true,
          },
          due_date: {
            type: 'string',
            format: 'date',
            title: 'Due date',
            description: 'Date the MCP server should use for the approval task.',
            default: '2026-06-12',
          },
        },
        required: ['issue_title', 'priority', 'include_paths', 'notify_team'],
      },
    },
    respond: () => {},
  }

  const initialState = {
    ...getDefaultAppState(),
    elicitation: {
      queue: [event],
    },
  }

  const columns = Math.max(context.columns, 118)
  const { bindings } = loadKeybindingsSyncWithWarnings()
  const keybindingProviderProps = {
    bindings,
    pendingChordRef: { current: null },
    pendingChord: null,
    setPendingChord: () => {},
    activeContexts: new Set(),
    registerActiveContext: () => {},
    unregisterActiveContext: () => {},
    handlerRegistryRef: { current: new Map() },
  }

  const node = (
    <AppStateProvider initialState={initialState}>
      <TerminalSizeContext.Provider value={{ columns, rows: 34 }}>
        <KeybindingProvider {...keybindingProviderProps}>
          <ElicitationDialog
            event={event}
            onResponse={() => {}}
            onWaitingDismiss={() => {}}
          />
        </KeybindingProvider>
      </TerminalSizeContext.Provider>
    </AppStateProvider>
  )

  return {
    node,
    columns,
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
