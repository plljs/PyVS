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

type StreamState = {
  messages: unknown[]
  streamingText: string | null
  streamingToolUses: unknown[]
  streamingThinking: unknown | null
  streamMode: string
  responseLength: number
}

const TIMESTAMP = '2026-04-02T09:30:00.000Z'
const STREAMING_DELTAS = [
  'I am reading the REPL streaming-state gate and ',
  'keeping the assistant preview mounted while tokens arrive.',
  '\n\n- active delta text remains in StreamingMarkdown',
  '\n- the finalized assistant message replaces it without a duplicate row',
]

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

function StaticKeybindingProvider({
  children,
  KeybindingProvider,
  bindings,
}: {
  children: React.ReactNode
  KeybindingProvider: React.ComponentType<any>
  bindings: unknown[]
}) {
  return (
    <KeybindingProvider
      bindings={bindings}
      pendingChordRef={{ current: null }}
      pendingChord={null}
      setPendingChord={() => {}}
      activeContexts={new Set()}
      registerActiveContext={() => {}}
      unregisterActiveContext={() => {}}
      handlerRegistryRef={{ current: new Map() }}
    >
      {children}
    </KeybindingProvider>
  )
}

function applyStreamEventSequence({
  createAssistantMessage,
  handleMessageFromStream,
  userMessage,
}: {
  createAssistantMessage: (args: { content: string | unknown[] }) => unknown
  handleMessageFromStream: (
    message: any,
    onMessage: (message: unknown) => void,
    onUpdateLength: (newContent: string) => void,
    onSetStreamMode: (mode: string) => void,
    onStreamingToolUses: (f: (streamingToolUse: unknown[]) => unknown[]) => void,
    onTombstone?: (message: unknown) => void,
    onStreamingThinking?: (f: (current: unknown | null) => unknown | null) => void,
    onApiMetrics?: (metrics: { ttftMs: number }) => void,
    onStreamingText?: (f: (current: string | null) => string | null) => void,
  ) => void
  userMessage: unknown
}) {
  const state: StreamState = {
    messages: [userMessage],
    streamingText: null,
    streamingToolUses: [],
    streamingThinking: null,
    streamMode: 'idle',
    responseLength: 0,
  }
  const onMessage = (message: unknown) => {
    state.messages = [...state.messages, message]
  }
  const onUpdateLength = (delta: string) => {
    state.responseLength += delta.length
  }
  const onSetStreamMode = (mode: string) => {
    state.streamMode = mode
  }
  const onStreamingToolUses = (f: (streamingToolUses: unknown[]) => unknown[]) => {
    state.streamingToolUses = f(state.streamingToolUses)
  }
  const onStreamingThinking = (f: (current: unknown | null) => unknown | null) => {
    state.streamingThinking = f(state.streamingThinking)
  }
  const onStreamingText = (f: (current: string | null) => string | null) => {
    state.streamingText = f(state.streamingText)
  }
  const dispatch = (message: any) => {
    handleMessageFromStream(
      message,
      onMessage,
      onUpdateLength,
      onSetStreamMode,
      onStreamingToolUses,
      undefined,
      onStreamingThinking,
      undefined,
      onStreamingText,
    )
  }

  dispatch({ type: 'stream_request_start' })
  dispatch({
    type: 'stream_event',
    event: {
      type: 'message_start',
      message: {
        id: 'msg_repl_streaming_state',
        type: 'message',
        role: 'assistant',
        model: 'synthetic-legacy-stream',
        stop_reason: null,
        stop_sequence: null,
        usage: null,
        content: [],
      },
    },
    ttftMs: 42,
  })
  dispatch({
    type: 'stream_event',
    event: {
      type: 'content_block_start',
      index: 0,
      content_block: { type: 'text', text: '' },
    },
  })
  for (const delta of STREAMING_DELTAS) {
    dispatch({
      type: 'stream_event',
      event: {
        type: 'content_block_delta',
        index: 0,
        delta: { type: 'text_delta', text: delta },
      },
    })
  }

  const activeTextState = { ...state, messages: [...state.messages], streamingToolUses: [...state.streamingToolUses] }
  const finalAssistantMessage = createAssistantMessage({ content: STREAMING_DELTAS.join('') })
  dispatch(finalAssistantMessage)
  const finalizedState = { ...state, messages: [...state.messages], streamingToolUses: [...state.streamingToolUses] }

  return {
    activeTextState,
    finalizedState,
  }
}

export async function renderLegacyTuiScenario(context: LegacyScenarioContext) {
  if (context.scenario !== 'repl.streaming_state') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'REPL') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.streaming_state_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }
  await import(pathToFileURL(path.join(legacySrcRoot, 'global-setup.js')).href)
  setMacroRuntime()

  process.env.USER_TYPE = 'external'
  process.env.POEM_CODE_NO_FLICKER = '1'
  process.env.POEM_CODE_DISABLE_TERMINAL_TITLE = '1'
  process.env.POEM_CODE_DISABLE_AUTOUPDATER = '1'
  process.env.POEM_CODE_DISABLE_MCP_STARTUP = '1'
  process.env.POEM_CODE_DISABLE_NONESSENTIAL_TRAFFIC = '1'
  process.env.POEM_CODE_DISABLE_VIRTUAL_SCROLL = '1'

  const [
    replModule,
    messagesComponentModule,
    messagesUtilModule,
    appStateModule,
    terminalSizeModule,
    keybindingModule,
    loadKeybindingsModule,
    legacyInkModule,
  ] = await Promise.all([
    import(pathToFileURL(context.legacySource).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'components', 'Messages.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'messages.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'components', 'TerminalSizeContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'keybindings', 'KeybindingContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'keybindings', 'loadUserBindings.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink.ts')).href),
  ])

  const REPL = replModule.REPL
  const Messages = messagesComponentModule.Messages
  const { createUserMessage, createAssistantMessage, handleMessageFromStream } = messagesUtilModule
  const { AppStateProvider, getDefaultAppState } = appStateModule
  const { TerminalSizeContext } = terminalSizeModule
  const { KeybindingProvider } = keybindingModule
  const { loadKeybindingsSyncWithWarnings } = loadKeybindingsModule
  const { Box, Text } = legacyInkModule

  if (typeof REPL !== 'function') {
    throw new Error('legacy_repl_missing_named_export')
  }
  if (typeof Messages !== 'function' && typeof Messages !== 'object') {
    throw new Error('legacy_messages_component_missing')
  }
  if (
    typeof createUserMessage !== 'function' ||
    typeof createAssistantMessage !== 'function' ||
    typeof handleMessageFromStream !== 'function'
  ) {
    throw new Error('legacy_message_streaming_helpers_missing')
  }
  if (typeof AppStateProvider !== 'function' || typeof getDefaultAppState !== 'function') {
    throw new Error('legacy_app_state_provider_missing')
  }
  if (!TerminalSizeContext?.Provider) {
    throw new Error('legacy_terminal_size_context_missing')
  }
  if (typeof KeybindingProvider !== 'function' || typeof loadKeybindingsSyncWithWarnings !== 'function') {
    throw new Error('legacy_keybinding_provider_missing')
  }
  if (typeof Box !== 'function' || typeof Text !== 'function') {
    throw new Error('legacy_ink_primitives_missing')
  }

  const userMessage = createUserMessage({
    content: 'Show the REPL assistant streaming state while the response is still arriving.',
    timestamp: TIMESTAMP,
  })
  const { activeTextState, finalizedState } = applyStreamEventSequence({
    createAssistantMessage,
    handleMessageFromStream,
    userMessage,
  })
  const { bindings } = loadKeybindingsSyncWithWarnings()
  const columns = Math.min(context.columns, 74)
  const initialState = {
    ...getDefaultAppState(),
    initialMessage: null,
    verbose: true,
    tasks: {},
    teamContext: undefined,
    footerSelection: null,
    expandedView: 'none',
    coordinatorTaskIndex: -1,
    viewSelectionMode: 'none',
    viewingAgentTaskId: undefined,
    remoteSessionUrl: undefined,
    notifications: { current: null, queue: [] },
  }

  const renderMessages = (state: StreamState, conversationId: string, isLoading: boolean) => (
    <Messages
      messages={state.messages}
      tools={[]}
      commands={[]}
      verbose={true}
      toolJSX={null}
      toolUseConfirmQueue={[]}
      inProgressToolUseIDs={new Set()}
      isMessageSelectorVisible={false}
      conversationId={conversationId}
      screen="main"
      streamingToolUses={state.streamingToolUses}
      streamingText={state.streamingText}
      streamingThinking={state.streamingThinking}
      showAllInTranscript={false}
      hideLogo={true}
      isLoading={isLoading}
      disableRenderCap={true}
    />
  )

  const node = (
    <AppStateProvider initialState={initialState}>
      <TerminalSizeContext.Provider value={{ columns, rows: 34 }}>
        <StaticKeybindingProvider KeybindingProvider={KeybindingProvider} bindings={bindings}>
          <Box flexDirection="column" width="100%">
            <Text dimColor>repl_streaming_state:REPL.tsx imported for source path</Text>
            <Text dimColor>
              repl_streaming_state:active_stream mode={activeTextState.streamMode} response_chars={activeTextState.responseLength}
            </Text>
            {renderMessages(activeTextState, 'legacy-repl-streaming-active', true)}
            <Text dimColor>repl_streaming_state:finalized_transition streamingText_cleared={String(finalizedState.streamingText === null)}</Text>
            {renderMessages(finalizedState, 'legacy-repl-streaming-finalized', false)}
          </Box>
        </StaticKeybindingProvider>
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
