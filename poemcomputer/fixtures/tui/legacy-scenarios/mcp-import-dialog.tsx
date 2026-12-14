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
  if (context.scenario !== 'mcp.import_dialog') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'MCP') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.import_dialog_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  Object.assign(process.stdin, {
    isTTY: true,
    ref: () => process.stdin,
    setEncoding: () => process.stdin,
    setRawMode: () => process.stdin,
    unref: () => process.stdin,
  })

  const terminalQuerierModule = await import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'terminal-querier.ts')).href)
  const TerminalQuerier = terminalQuerierModule.TerminalQuerier
  if (typeof TerminalQuerier === 'function') {
    TerminalQuerier.prototype.send = () => Promise.resolve(undefined)
    TerminalQuerier.prototype.flush = () => Promise.resolve()
  }

  const [mcpSettingsModule, importDialogModule, themeModule] = await Promise.all([
    import(pathToFileURL(context.legacySource).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'components', 'MCPServerDesktopImportDialog.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'components', 'design-system', 'ThemeProvider.tsx')).href),
  ])

  const MCPSettings = mcpSettingsModule.MCPSettings
  const MCPServerDesktopImportDialog = importDialogModule.MCPServerDesktopImportDialog
  const ThemeProvider = themeModule.ThemeProvider
  if (typeof MCPSettings !== 'function') {
    throw new Error('legacy_mcp_settings_missing_export')
  }
  if (typeof MCPServerDesktopImportDialog !== 'function') {
    throw new Error('legacy_mcp_import_dialog_missing_export')
  }
  if (typeof ThemeProvider !== 'function') {
    throw new Error('legacy_theme_provider_missing_export')
  }

  const servers = {
    filesystem: {
      type: 'stdio',
      command: 'npx',
      args: ['-y', '@modelcontextprotocol/server-filesystem', 'D:/work/poem'],
      env: {
        POEMAI_AUDIT: 'legacy-import-dialog',
      },
    },
    github: {
      type: 'http',
      url: 'https://api.githubcopilot.com/mcp/',
      headers: {
        Authorization: 'Bearer redacted-token',
      },
    },
    browser: {
      type: 'sse',
      url: 'https://mcp.example.test/sse',
    },
  }

  const node = React.createElement(
    ThemeProvider,
    null,
    React.createElement(MCPServerDesktopImportDialog, {
      servers,
      scope: 'user',
      onDone: () => {},
    }),
  )

  return {
    node,
    columns: Math.max(context.columns, 104),
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
