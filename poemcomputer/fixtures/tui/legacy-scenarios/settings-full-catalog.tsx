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
  if (context.scenario !== 'settings.full_catalog') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'Settings') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.full_catalog_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  await import(pathToFileURL(path.join(legacySrcRoot, 'global-setup.js')).href)
  ;(globalThis as typeof globalThis & { MACRO?: Record<string, string> }).MACRO = {
    VERSION: '1.0.0-legacy-snapshot',
    BUILD_TIME: '2026-04-01T12:00:00.000Z',
    PACKAGE_URL: '@poemai-ai/poem-code',
    NATIVE_PACKAGE_URL: '@poemai-ai/poem-code-native',
    FEEDBACK_CHANNEL: 'https://github.com/poemai/poem-code/issues',
    ISSUES_EXPLAINER: 'open a Poem Code issue',
    VERSION_CHANGELOG: '',
  }
  process.env.USER_TYPE = 'ant'
  process.env.POEM_CODE_NO_FLICKER = '1'
  process.env.POEM_CODE_DISABLE_FILE_CHECKPOINTING = '1'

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

  const [
    legacyModule,
    appStateModule,
    terminalSizeModule,
    keybindingModule,
    loadKeybindingsModule,
    toolModule,
  ] = await Promise.all([
    import(pathToFileURL(context.legacySource).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'components', 'TerminalSizeContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'keybindings', 'KeybindingContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'keybindings', 'loadUserBindings.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'Tool.ts')).href),
  ])

  const Settings = legacyModule.Settings
  const { AppStateProvider, getDefaultAppState } = appStateModule
  const { TerminalSizeContext } = terminalSizeModule
  const { KeybindingProvider } = keybindingModule
  const { loadKeybindingsSyncWithWarnings } = loadKeybindingsModule
  const { getEmptyToolPermissionContext } = toolModule

  if (typeof Settings !== 'function') {
    throw new Error('legacy_settings_missing_export')
  }
  if (typeof AppStateProvider !== 'function' || typeof getDefaultAppState !== 'function') {
    throw new Error('legacy_app_state_provider_missing')
  }
  if (!TerminalSizeContext?.Provider) {
    throw new Error('legacy_terminal_size_context_missing')
  }
  if (typeof KeybindingProvider !== 'function') {
    throw new Error('legacy_keybinding_provider_missing')
  }
  if (typeof loadKeybindingsSyncWithWarnings !== 'function') {
    throw new Error('legacy_keybinding_loader_missing')
  }
  if (typeof getEmptyToolPermissionContext !== 'function') {
    throw new Error('legacy_empty_tool_permission_context_missing')
  }

  const initialState = {
    ...getDefaultAppState(),
    toolPermissionContext: getEmptyToolPermissionContext(),
    mainLoopModel: 'sonnet',
    mainLoopModelForSession: 'sonnet',
    verbose: true,
    thinkingEnabled: true,
    promptSuggestionEnabled: true,
    mcp: {
      clients: [],
      tools: [],
      commands: [],
      resources: {},
      pluginReconnectKey: 0,
    },
  }
  const commandContext = {
    abortController: new AbortController(),
    readFileTimestamps: {},
    options: {
      mcpClients: [],
      dynamicMcpConfig: {},
      ideInstallationStatus: null,
      theme: 'dark',
    },
    messages: [
      {
        type: 'assistant',
        message: {
          id: 'msg_settings_catalog',
          type: 'message',
          role: 'assistant',
          model: 'sonnet',
          content: [{ type: 'text', text: 'Settings catalog audit context.' }],
          stop_reason: 'end_turn',
          stop_sequence: null,
          usage: {
            input_tokens: 12,
            output_tokens: 6,
            cache_creation_input_tokens: 0,
            cache_read_input_tokens: 0,
          },
        },
        uuid: 'settings-catalog-message',
        timestamp: new Date('2026-04-01T12:00:00.000Z').toISOString(),
      },
    ],
    setMessages: () => {},
    onChangeAPIKey: () => {},
    getToolPermissionContext: () => initialState.toolPermissionContext,
    setToolPermissionContext: () => {},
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
      <TerminalSizeContext.Provider value={{ columns, rows: 36 }}>
        <KeybindingProvider {...keybindingProviderProps}>
          <Settings
            context={commandContext}
            defaultTab="Config"
            onClose={() => {}}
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
