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
  if (context.scenario !== 'mcp.agent_server_menu') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'MCP') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.agent_server_menu_fixture') {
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
    connectionModule,
    terminalSizeModule,
    keybindingModule,
    loadKeybindingsModule,
  ] = await Promise.all([
    import(pathToFileURL(context.legacySource).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'services', 'mcp', 'MCPConnectionManager.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'components', 'TerminalSizeContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'keybindings', 'KeybindingContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'keybindings', 'loadUserBindings.ts')).href),
  ])

  const MCPAgentServerMenu = legacyModule.MCPAgentServerMenu
  const { AppStateProvider, getDefaultAppState } = appStateModule
  const { MCPConnectionManager } = connectionModule
  const { TerminalSizeContext } = terminalSizeModule
  const { KeybindingProvider } = keybindingModule
  const { loadKeybindingsSyncWithWarnings } = loadKeybindingsModule

  for (const [name, value] of Object.entries({
    MCPAgentServerMenu,
    AppStateProvider,
    getDefaultAppState,
    MCPConnectionManager,
    KeybindingProvider,
    loadKeybindingsSyncWithWarnings,
  })) {
    if (typeof value !== 'function') {
      throw new Error(`legacy_mcp_agent_menu_missing_export:${name}`)
    }
  }
  if (!TerminalSizeContext?.Provider) {
    throw new Error('legacy_terminal_size_context_missing')
  }

  const agentServer = {
    name: 'design-review',
    sourceAgents: ['frontend-architect', 'ux-auditor'],
    transport: 'http',
    url: 'https://mcp.poem.local/design-review',
    needsAuth: true,
    isAuthenticated: false,
  }

  const initialState = {
    ...getDefaultAppState(),
    mcp: {
      clients: [],
      tools: [],
      commands: [],
      resources: {},
      pluginReconnectKey: 0,
    },
  }

  const columns = Math.max(context.columns, 104)
  const { bindings } = loadKeybindingsSyncWithWarnings()
  const keybindingProviderProps = {
    bindings,
    pendingChordRef: { current: null },
    pendingChord: null,
    setPendingChord: () => {},
    activeContexts: new Set(['Confirmation']),
    registerActiveContext: () => {},
    unregisterActiveContext: () => {},
    handlerRegistryRef: { current: new Map() },
  }

  const node = React.createElement(
    AppStateProvider,
    { initialState },
    React.createElement(
      TerminalSizeContext.Provider,
      { value: { columns, rows: 32 } },
      React.createElement(
        KeybindingProvider,
        keybindingProviderProps,
        React.createElement(
          MCPConnectionManager,
          { dynamicMcpConfig: {}, isStrictMcpConfig: false },
          React.createElement(MCPAgentServerMenu, {
            agentServer,
            onCancel: () => {},
            onComplete: () => {},
          }),
        ),
      ),
    ),
  )

  return {
    node,
    columns,
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
