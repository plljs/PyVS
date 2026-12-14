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

function installStaticRenderShims() {
  Object.assign(process.stdin, {
    isTTY: true,
    ref: () => process.stdin,
    setEncoding: () => process.stdin,
    setRawMode: () => process.stdin,
    unref: () => process.stdin,
  })
}

function setMacroRuntime() {
  ;(globalThis as typeof globalThis & { MACRO?: Record<string, string> }).MACRO = {
    VERSION: '1.0.0-legacy-snapshot',
    BUILD_TIME: '2026-04-01T12:00:00.000Z',
    PACKAGE_URL: '@poemai-ai/poem-code',
    NATIVE_PACKAGE_URL: '@poemai-ai/poem-code-native',
    FEEDBACK_CHANNEL: 'https://github.com/poemai/poem-code/issues',
    ISSUES_EXPLAINER: 'open a Poem Code issue',
    VERSION_CHANGELOG: '',
  }
}

async function patchTerminalQuerier(legacySrcRoot: string) {
  const terminalQuerierModule = await import(
    pathToFileURL(path.join(legacySrcRoot, 'ink', 'terminal-querier.ts')).href
  )
  const TerminalQuerier = terminalQuerierModule.TerminalQuerier
  if (typeof TerminalQuerier === 'function') {
    TerminalQuerier.prototype.send = () => Promise.resolve(undefined)
    TerminalQuerier.prototype.flush = () => Promise.resolve()
  }
}

export async function renderLegacyTuiScenario(context: LegacyScenarioContext) {
  if (context.scenario !== 'repl.keyboard_flow') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'REPL') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.keyboard_flow_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  installStaticRenderShims()

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }
  if (typeof legacyConfigModule._setGlobalConfigCacheForTesting === 'function') {
    legacyConfigModule._setGlobalConfigCacheForTesting({
      ...legacyConfigModule.DEFAULT_GLOBAL_CONFIG,
      editorMode: 'vim',
    })
  }
  await import(pathToFileURL(path.join(legacySrcRoot, 'global-setup.js')).href)
  await patchTerminalQuerier(legacySrcRoot)
  setMacroRuntime()

  process.env.USER_TYPE = 'external'
  process.env.POEM_CODE_NO_FLICKER = '1'
  process.env.POEM_CODE_DISABLE_TERMINAL_TITLE = '1'
  process.env.POEM_CODE_DISABLE_AUTOUPDATER = '1'
  process.env.POEM_CODE_DISABLE_MCP_STARTUP = '1'
  process.env.POEM_CODE_DISABLE_NONESSENTIAL_TRAFFIC = '1'

  const [
    reactModule,
    replModule,
    promptInputModule,
    promptFooterModule,
    historySearchModule,
    inputModesModule,
    appStateModule,
    terminalSizeModule,
    promptOverlayModule,
    keybindingModule,
    keybindingLoaderModule,
    toolModule,
    messagesModule,
    inkModule,
  ] = await Promise.all([
    import(pathToFileURL(path.join(legacySrcRoot, '..', 'node_modules', 'react', 'index.js')).href),
    import(pathToFileURL(context.legacySource).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'components', 'PromptInput', 'PromptInput.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'components', 'PromptInput', 'PromptInputFooter.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'components', 'PromptInput', 'HistorySearchInput.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'components', 'PromptInput', 'inputModes.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'components', 'TerminalSizeContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'context', 'promptOverlayContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'keybindings', 'KeybindingContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'keybindings', 'loadUserBindings.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'Tool.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'messages.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink.ts')).href),
  ])

  const LegacyReact = reactModule.default ?? reactModule
  const REPL = replModule.REPL
  const PromptInput = promptInputModule.default
  const PromptInputFooter = promptFooterModule.default
  const HistorySearchInput = historySearchModule.default
  const { getModeFromInput, getValueFromInput, prependModeCharacterToInput } = inputModesModule
  const { AppStateProvider, getDefaultAppState } = appStateModule
  const { TerminalSizeContext } = terminalSizeModule
  const { PromptOverlayProvider } = promptOverlayModule
  const { KeybindingProvider } = keybindingModule
  const { loadKeybindingsSyncWithWarnings } = keybindingLoaderModule
  const { getEmptyToolPermissionContext } = toolModule
  const { createUserMessage, createAssistantMessage } = messagesModule
  const { Box, Text } = inkModule

  if (typeof REPL !== 'function') {
    throw new Error('legacy_repl_missing_named_export')
  }
  if (!PromptInput || !PromptInputFooter || !HistorySearchInput) {
    throw new Error('legacy_prompt_input_keyboard_exports_missing')
  }
  if (
    typeof getModeFromInput !== 'function' ||
    typeof getValueFromInput !== 'function' ||
    typeof prependModeCharacterToInput !== 'function'
  ) {
    throw new Error('legacy_prompt_input_modes_missing_exports')
  }
  if (typeof AppStateProvider !== 'function' || typeof getDefaultAppState !== 'function') {
    throw new Error('legacy_app_state_provider_missing')
  }
  if (!TerminalSizeContext?.Provider || typeof PromptOverlayProvider !== 'function') {
    throw new Error('legacy_prompt_input_provider_missing')
  }
  if (typeof KeybindingProvider !== 'function' || typeof loadKeybindingsSyncWithWarnings !== 'function') {
    throw new Error('legacy_keybinding_provider_missing')
  }
  if (typeof getEmptyToolPermissionContext !== 'function') {
    throw new Error('legacy_empty_tool_permission_context_missing')
  }
  if (typeof createUserMessage !== 'function' || typeof createAssistantMessage !== 'function') {
    throw new Error('legacy_message_factories_missing')
  }

  const bashInput = prependModeCharacterToInput('git status --short', 'bash')
  const modeFromBang = getModeFromInput(bashInput)
  const valueFromBang = getValueFromInput(bashInput)
  if (bashInput !== '!git status --short' || modeFromBang !== 'bash' || valueFromBang !== 'git status --short') {
    throw new Error('legacy_repl_keyboard_input_mode_unexpected_behavior')
  }

  const toolPermissionContext = getEmptyToolPermissionContext()
  const messages = [
    createUserMessage({
      content: 'Previous prompt from legacy REPL history: inspect keyboard interrupt ordering.',
    }),
    createAssistantMessage({
      content: 'Assistant response captured before ctrl-r history search and Escape exit handling.',
    }),
  ]
  const initialState = {
    ...getDefaultAppState(),
    toolPermissionContext,
    tasks: {},
    teamContext: undefined,
    footerSelection: null,
    expandedView: 'none',
    coordinatorTaskIndex: -1,
    viewSelectionMode: 'none',
    viewingAgentTaskId: undefined,
    remoteSessionUrl: undefined,
    mainLoopModel: 'sonnet',
    mainLoopModelForSession: 'sonnet',
    notifications: {
      current: null,
      queue: [],
    },
  }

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

  const noop = () => {}
  const noopAsync = async () => {}
  const columns = Math.max(context.columns, 112)
  const stashedPrompt = {
    text: 'resume draft restored after interrupt',
    cursorOffset: 18,
    pastedContents: {},
  }

  function KeyboardFlowFixture() {
    return LegacyReact.createElement(
      Box,
      { flexDirection: 'column', width: '100%' },
      LegacyReact.createElement(Text, { bold: true }, 'REPL keyboard flow legacy fixture'),
      LegacyReact.createElement(
        Text,
        { dimColor: true },
        `REPL.tsx export verified; inputModes ${bashInput} -> ${modeFromBang} / ${valueFromBang}`,
      ),
      LegacyReact.createElement(Text, { dimColor: true }, 'key paths: Enter submit, Ctrl-C interrupt, Ctrl-R history, Escape exit, resume stash'),
      LegacyReact.createElement(HistorySearchInput, {
        value: 'keyboard interrupt',
        onChange: noop,
        historyFailedMatch: false,
      }),
      LegacyReact.createElement(HistorySearchInput, {
        value: 'missing resume token',
        onChange: noop,
        historyFailedMatch: true,
      }),
      LegacyReact.createElement(PromptInput, {
        debug: false,
        ideSelection: undefined,
        toolPermissionContext,
        setToolPermissionContext: noop,
        apiKeyStatus: 'valid',
        commands: [],
        agents: [],
        isLoading: true,
        verbose: true,
        messages,
        onAutoUpdaterResult: noop,
        autoUpdaterResult: null,
        input: 'review keyboard flow while assistant is running',
        onInputChange: noop,
        mode: 'prompt',
        onModeChange: noop,
        stashedPrompt,
        setStashedPrompt: noop,
        submitCount: 2,
        onShowMessageSelector: noop,
        onMessageActionsEnter: noop,
        mcpClients: [],
        pastedContents: {},
        setPastedContents: noop,
        vimMode: 'INSERT',
        setVimMode: noop,
        showBashesDialog: false,
        setShowBashesDialog: noop,
        onExit: noop,
        getToolUseContext: () => ({}),
        onSubmit: noopAsync,
        isSearchingHistory: false,
        setIsSearchingHistory: noop,
        onDismissSideQuestion: noop,
        isSideQuestionVisible: false,
        helpOpen: false,
        setHelpOpen: noop,
        hasSuppressedDialogs: false,
        isLocalJSXCommandActive: false,
      }),
      LegacyReact.createElement(PromptInputFooter, {
        apiKeyStatus: 'valid',
        debug: false,
        exitMessage: { show: true, key: 'Escape' },
        vimMode: 'NORMAL',
        mode: 'prompt',
        autoUpdaterResult: null,
        isAutoUpdating: false,
        verbose: true,
        onAutoUpdaterResult: noop,
        onChangeIsUpdating: noop,
        suggestions: [],
        selectedSuggestion: -1,
        maxColumnWidth: 72,
        toolPermissionContext,
        helpOpen: false,
        suppressHint: false,
        isLoading: false,
        tasksSelected: false,
        teamsSelected: false,
        bridgeSelected: false,
        tmuxSelected: false,
        teammateFooterIndex: undefined,
        ideSelection: undefined,
        mcpClients: [],
        isPasting: false,
        isInputWrapped: false,
        messages,
        isSearching: false,
        historyQuery: '',
        setHistoryQuery: noop,
        historyFailedMatch: false,
        onOpenTasksDialog: undefined,
      }),
    )
  }

  const node = LegacyReact.createElement(
    AppStateProvider,
    { initialState },
    LegacyReact.createElement(
      TerminalSizeContext.Provider,
      { value: { columns, rows: 36 } },
      LegacyReact.createElement(
        KeybindingProvider,
        keybindingProviderProps,
        LegacyReact.createElement(
          PromptOverlayProvider,
          null,
          LegacyReact.createElement(KeyboardFlowFixture),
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
