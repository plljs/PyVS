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
  if (context.scenario !== 'mcp.stdio_server_menu') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'MCP') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.stdio_server_menu_fixture') {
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

  const legacyModule = await import(pathToFileURL(context.legacySource).href)
  const appStateModule = await import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href)
  const connectionModule = await import(
    pathToFileURL(path.join(legacySrcRoot, 'services', 'mcp', 'MCPConnectionManager.tsx')).href
  )

  const MCPStdioServerMenu = legacyModule.MCPStdioServerMenu
  const AppStateProvider = appStateModule.AppStateProvider
  const getDefaultAppState = appStateModule.getDefaultAppState
  const MCPConnectionManager = connectionModule.MCPConnectionManager
  for (const [name, value] of Object.entries({
    MCPStdioServerMenu,
    AppStateProvider,
    getDefaultAppState,
    MCPConnectionManager,
  })) {
    if (typeof value !== 'function') {
      throw new Error(`legacy_mcp_stdio_menu_missing_export:${name}`)
    }
  }

  const config = {
    type: 'stdio',
    command: 'node',
    args: ['./servers/project-index.js', '--workspace', 'D:/work/poem'],
    env: {
      POEMAI_MCP_TOKEN: 'redacted-token',
    },
    scope: 'project',
  }

  const server = {
    name: 'project-index',
    config,
    client: {
      type: 'connected',
      name: 'project-index',
      capabilities: {
        tools: {},
        prompts: {},
        resources: {},
      },
      serverInfo: {
        name: 'project-index',
        version: '1.2.3',
      },
      instructions: 'Indexes the current project for search and symbol lookup.',
      cleanup: async () => {},
    },
  }

  const initialState = {
    ...getDefaultAppState(),
    mcp: {
      clients: [server.client],
      tools: [
        {
          name: 'mcp__project-index__search',
          description: 'Search indexed source files',
          isMcp: true,
          originalToolName: 'search',
        },
        {
          name: 'mcp__project-index__symbols',
          description: 'List symbols in a file',
          isMcp: true,
          originalToolName: 'symbols',
        },
        {
          name: 'mcp__project-index__references',
          description: 'Find symbol references',
          isMcp: true,
          originalToolName: 'references',
        },
      ],
      commands: [
        {
          type: 'local-jsx',
          name: 'project-index:refresh',
          description: 'Refresh the project index',
          isMcp: true,
          serverName: 'project-index',
          aliases: [],
          userFacingName() {
            return 'project-index:refresh'
          },
        },
      ],
      resources: {
        'project-index': [
          {
            server: 'project-index',
            uri: 'file:///D:/work/poem/Cargo.toml',
            name: 'Cargo.toml',
          },
          {
            server: 'project-index',
            uri: 'file:///D:/work/poem/src/main.rs',
            name: 'main.rs',
          },
        ],
      },
      pluginReconnectKey: 0,
    },
  }

  const node = React.createElement(
    AppStateProvider,
    { initialState },
    React.createElement(
      MCPConnectionManager,
      { dynamicMcpConfig: {}, isStrictMcpConfig: false },
      React.createElement(MCPStdioServerMenu, {
        server,
        serverToolsCount: 3,
        onViewTools: () => {},
        onCancel: () => {},
        onComplete: () => {},
      }),
    ),
  )

  return {
    node,
    columns: Math.max(context.columns, 100),
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
