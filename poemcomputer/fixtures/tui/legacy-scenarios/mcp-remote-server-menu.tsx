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
  if (context.scenario !== 'mcp.remote_server_menu') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'MCP') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.remote_server_menu_fixture') {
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
  const inkModule = await import(pathToFileURL(path.join(legacySrcRoot, 'ink.ts')).href)

  const MCPRemoteServerMenu = legacyModule.MCPRemoteServerMenu
  const AppStateProvider = appStateModule.AppStateProvider
  const getDefaultAppState = appStateModule.getDefaultAppState
  const MCPConnectionManager = connectionModule.MCPConnectionManager
  const Box = inkModule.Box
  const Text = inkModule.Text
  for (const [name, value] of Object.entries({
    MCPRemoteServerMenu,
    AppStateProvider,
    getDefaultAppState,
    MCPConnectionManager,
    Box,
    Text,
  })) {
    if (typeof value !== 'function') {
      throw new Error(`legacy_mcp_remote_menu_missing_export:${name}`)
    }
  }

  const connectedConfig = {
    type: 'http',
    url: 'https://mcp.poem.example.com/project-index',
    headers: {
      Authorization: 'Bearer redacted-token',
      'X-Workspace': 'poem-rust',
    },
    oauth: {
      clientId: 'poemai-cli',
      callbackPort: 38987,
    },
    scope: 'project',
  }

  const connectedClient = {
    type: 'connected',
    name: 'remote-project-index',
    config: connectedConfig,
    capabilities: {
      tools: {},
      prompts: {},
      resources: {},
    },
    serverInfo: {
      name: 'remote-project-index',
      version: '2.4.0',
    },
    instructions: 'Remote index server with OAuth and project resources.',
    cleanup: async () => {},
  }

  const connectedServer = {
    name: 'remote-project-index',
    transport: 'http',
    scope: 'project',
    config: connectedConfig,
    client: connectedClient,
    isAuthenticated: true,
  }

  const needsAuthConfig = {
    type: 'sse',
    url: 'https://mcp.poem.example.com/design-events/sse',
    oauth: {
      clientId: 'poemai-cli-design',
      callbackPort: 38988,
      xaa: true,
    },
    scope: 'user',
  }

  const needsAuthClient = {
    type: 'needs-auth',
    name: 'design-events',
    config: needsAuthConfig,
  }

  const needsAuthServer = {
    name: 'design-events',
    transport: 'sse',
    scope: 'user',
    config: needsAuthConfig,
    client: needsAuthClient,
    isAuthenticated: false,
  }

  const dynamicMcpConfig = {
    'remote-project-index': connectedConfig,
    'design-events': needsAuthConfig,
  }

  const initialState = {
    ...getDefaultAppState(),
    mcp: {
      clients: [connectedClient, needsAuthClient],
      tools: [
        {
          name: 'mcp__remote-project-index__search',
          description: 'Search indexed source files on the remote server',
          isMcp: true,
          serverName: 'remote-project-index',
          originalToolName: 'search',
        },
        {
          name: 'mcp__remote-project-index__symbols',
          description: 'List symbols for a remote source file',
          isMcp: true,
          serverName: 'remote-project-index',
          originalToolName: 'symbols',
        },
        {
          name: 'mcp__remote-project-index__references',
          description: 'Find remote symbol references',
          isMcp: true,
          serverName: 'remote-project-index',
          originalToolName: 'references',
        },
        {
          name: 'mcp__remote-project-index__diagnostics',
          description: 'Read remote build diagnostics',
          isMcp: true,
          serverName: 'remote-project-index',
          originalToolName: 'diagnostics',
        },
      ],
      commands: [
        {
          type: 'local-jsx',
          name: 'remote-project-index:refresh',
          description: 'Refresh the remote project index',
          isMcp: true,
          serverName: 'remote-project-index',
          aliases: [],
          userFacingName() {
            return 'remote-project-index:refresh'
          },
        },
        {
          type: 'local-jsx',
          name: 'remote-project-index:summarize',
          description: 'Summarize remote workspace symbols',
          isMcp: true,
          serverName: 'remote-project-index',
          aliases: [],
          userFacingName() {
            return 'remote-project-index:summarize'
          },
        },
      ],
      resources: {
        'remote-project-index': [
          {
            server: 'remote-project-index',
            uri: 'https://mcp.poem.example.com/resources/Cargo.toml',
            name: 'Cargo.toml',
          },
          {
            server: 'remote-project-index',
            uri: 'https://mcp.poem.example.com/resources/src/main.rs',
            name: 'main.rs',
          },
          {
            server: 'remote-project-index',
            uri: 'https://mcp.poem.example.com/resources/src/lib.rs',
            name: 'lib.rs',
          },
        ],
        'design-events': [],
      },
      pluginReconnectKey: 0,
    },
  }

  const remoteMenu = React.createElement(
    Box,
    { flexDirection: 'column', gap: 1 },
    React.createElement(MCPRemoteServerMenu, {
      server: connectedServer,
      serverToolsCount: 4,
      onViewTools: () => {},
      onCancel: () => {},
      onComplete: () => {},
    }),
    React.createElement(
      Box,
      { flexDirection: 'column', marginTop: 1 },
      React.createElement(Text, { dimColor: true }, 'Needs-auth remote server branch'),
      React.createElement(MCPRemoteServerMenu, {
        server: needsAuthServer,
        serverToolsCount: 0,
        onViewTools: () => {},
        onCancel: () => {},
        onComplete: () => {},
        borderless: true,
      }),
    ),
  )

  const node = React.createElement(
    AppStateProvider,
    { initialState },
    React.createElement(
      MCPConnectionManager,
      { dynamicMcpConfig, isStrictMcpConfig: false },
      remoteMenu,
    ),
  )

  return {
    node,
    columns: Math.max(context.columns, 104),
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
