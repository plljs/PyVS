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

type PastedContent = {
  id: number
  type: 'text' | 'image'
  content: string
  mediaType?: string
  filename?: string
  dimensions?: {
    width: number
    height: number
    originalWidth?: number
    originalHeight?: number
  }
  sourcePath?: string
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
  if (context.scenario !== 'prompt_input.paste_image') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'PromptInput') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.paste_image_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  installStaticRenderShims()

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }
  await import(pathToFileURL(path.join(legacySrcRoot, 'global-setup.js')).href)
  await patchTerminalQuerier(legacySrcRoot)

  process.env.USER_TYPE = 'external'
  process.env.POEM_CODE_NO_FLICKER = '1'
  process.env.POEM_DISABLE_AUTOUPDATER = '1'

  const [
    reactModule,
    inputPasteModule,
    promptInputModule,
    appStateModule,
    terminalSizeModule,
    promptOverlayModule,
    keybindingModule,
    keybindingLoaderModule,
    toolModule,
  ] = await Promise.all([
    import(pathToFileURL(path.join(legacySrcRoot, '..', 'node_modules', 'react', 'index.js')).href),
    import(pathToFileURL(context.legacySource).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'components', 'PromptInput', 'PromptInput.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'components', 'TerminalSizeContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'context', 'promptOverlayContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'keybindings', 'KeybindingContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'keybindings', 'loadUserBindings.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'Tool.ts')).href),
  ])

  const LegacyReact = reactModule.default ?? reactModule
  const { maybeTruncateInput } = inputPasteModule
  const PromptInput = promptInputModule.default
  const { AppStateProvider, getDefaultAppState } = appStateModule
  const { TerminalSizeContext } = terminalSizeModule
  const { PromptOverlayProvider } = promptOverlayModule
  const { KeybindingProvider } = keybindingModule
  const { loadKeybindingsSyncWithWarnings } = keybindingLoaderModule
  const { getEmptyToolPermissionContext } = toolModule

  if (typeof maybeTruncateInput !== 'function') {
    throw new Error('legacy_input_paste_maybe_truncate_missing')
  }
  if (!PromptInput) {
    throw new Error('legacy_prompt_input_missing_default_export')
  }
  if (typeof AppStateProvider !== 'function' || typeof getDefaultAppState !== 'function') {
    throw new Error('legacy_app_state_provider_missing')
  }
  if (!TerminalSizeContext?.Provider) {
    throw new Error('legacy_terminal_size_context_missing')
  }
  if (typeof PromptOverlayProvider !== 'function') {
    throw new Error('legacy_prompt_overlay_provider_missing')
  }
  if (typeof KeybindingProvider !== 'function' || typeof loadKeybindingsSyncWithWarnings !== 'function') {
    throw new Error('legacy_keybinding_provider_missing')
  }
  if (typeof getEmptyToolPermissionContext !== 'function') {
    throw new Error('legacy_empty_tool_permission_context_missing')
  }

  const longPastedLog = Array.from({ length: 180 }, (_, index) =>
    `migration-paste-line-${String(index + 1).padStart(3, '0')}: legacy image attachment parity audit`,
  ).join('\n')
  const truncated = maybeTruncateInput(longPastedLog, {}) as {
    newInput: string
    newPastedContents: Record<number, PastedContent>
  }

  const imageAttachment: PastedContent = {
    id: 2,
    type: 'image',
    content: 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+P+/HgAFeAJ5gNQzWQAAAABJRU5ErkJggg==',
    mediaType: 'image/png',
    filename: 'paste-image-fixture.png',
    dimensions: {
      width: 640,
      height: 360,
      originalWidth: 1280,
      originalHeight: 720,
    },
    sourcePath: 'D:/Desktop/PoemAI/PoemAI/testdata/paste-image-fixture.png',
  }
  const initialInput = `${truncated.newInput}\nPlease inspect the pasted screenshot [Image #2]`
  const pastedContents: Record<number, PastedContent> = {
    ...truncated.newPastedContents,
    2: imageAttachment,
  }

  const toolPermissionContext = getEmptyToolPermissionContext()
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
  const columns = Math.max(context.columns, 108)

  const setInput = noop
  const setMode = noop
  const setPastedContents = noop
  const setVimMode = noop
  const setShowBashesDialog = noop
  const setIsSearchingHistory = noop
  const setHelpOpen = noop
  const setStashedPrompt = noop

  function PromptInputPasteImageFixture() {
    return LegacyReact.createElement(PromptInput, {
      debug: false,
      ideSelection: undefined,
      toolPermissionContext,
      setToolPermissionContext: noop,
      apiKeyStatus: 'valid',
      commands: [],
      agents: [],
      isLoading: false,
      verbose: false,
      messages: [],
      onAutoUpdaterResult: noop,
      autoUpdaterResult: null,
      input: initialInput,
      onInputChange: setInput,
      mode: 'prompt',
      onModeChange: setMode,
      stashedPrompt: undefined,
      setStashedPrompt,
      submitCount: 0,
      onShowMessageSelector: noop,
      onMessageActionsEnter: noop,
      mcpClients: [],
      pastedContents,
      setPastedContents,
      vimMode: 'insert',
      setVimMode,
      showBashesDialog: false,
      setShowBashesDialog,
      onExit: noop,
      getToolUseContext: () => ({}),
      onSubmit: noopAsync,
      isSearchingHistory: false,
      setIsSearchingHistory,
      onDismissSideQuestion: noop,
      isSideQuestionVisible: false,
      helpOpen: false,
      setHelpOpen,
      hasSuppressedDialogs: false,
      isLocalJSXCommandActive: false,
    })
  }

  const node = LegacyReact.createElement(
    AppStateProvider,
    { initialState },
    LegacyReact.createElement(
      TerminalSizeContext.Provider,
      { value: { columns, rows: 34 } },
      LegacyReact.createElement(
        KeybindingProvider,
        keybindingProviderProps,
        LegacyReact.createElement(
          PromptOverlayProvider,
          null,
          LegacyReact.createElement(PromptInputPasteImageFixture),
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
