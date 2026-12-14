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

const TIMESTAMP = '2026-03-18T10:00:00.000Z'
const MESSAGE_COUNT = 260

function makeLongHistoryMessages() {
  const messages = []
  for (let i = 1; i <= MESSAGE_COUNT; i++) {
    const padded = String(i).padStart(3, '0')
    messages.push({
      type: 'user',
      uuid: `virtual-user-${padded}`,
      timestamp: TIMESTAMP,
      message: {
        role: 'user',
        content: [
          {
            type: 'text',
            text: `Virtual list probe user turn ${padded}: inspect long-history boundary behavior around row ${padded}.`,
          },
        ],
      },
    })
    messages.push({
      type: 'assistant',
      uuid: `virtual-assistant-${padded}`,
      timestamp: TIMESTAMP,
      message: {
        id: `msg_virtual_${padded}`,
        type: 'message',
        role: 'assistant',
        model: 'synthetic-legacy-fixture',
        stop_reason: 'end_turn',
        stop_sequence: null,
        usage: {
          input_tokens: 9,
          output_tokens: 15,
          cache_creation_input_tokens: 0,
          cache_read_input_tokens: 0,
          service_tier: null,
        },
        content: [
          {
            type: 'text',
            text: `Virtual list probe assistant turn ${padded}: this row must come through the real legacy Messages and MessageRow rendering path.`,
          },
        ],
      },
    })
  }
  return messages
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
  const pendingChordRef = { current: null }
  const handlerRegistryRef = { current: new Map() }
  const activeContexts = new Set()
  return (
    <KeybindingProvider
      bindings={bindings}
      pendingChordRef={pendingChordRef}
      pendingChord={null}
      setPendingChord={() => {}}
      activeContexts={activeContexts}
      registerActiveContext={() => {}}
      unregisterActiveContext={() => {}}
      handlerRegistryRef={handlerRegistryRef}
    >
      {children}
    </KeybindingProvider>
  )
}

function VirtualScrollSection({
  Messages,
  Box,
  Text,
  messages,
}: {
  Messages: React.ComponentType<any>
  Box: React.ComponentType<any>
  Text: React.ComponentType<any>
  messages: unknown[]
}) {
  delete process.env.POEM_CODE_DISABLE_VIRTUAL_SCROLL
  const listeners = new Set<() => void>()
  const scrollRef = { current: {
    scrollTo: () => {},
    scrollBy: () => {},
    scrollToElement: () => {},
    scrollToBottom: () => {},
    getScrollTop: () => 420,
    getPendingDelta: () => 0,
    getScrollHeight: () => 1800,
    getFreshScrollHeight: () => 1800,
    getViewportHeight: () => 18,
    getViewportTop: () => 0,
    isSticky: () => false,
    subscribe: (listener: () => void) => {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
    setClampBounds: () => {},
  } }

  return (
    <Box flexDirection="column" width="100%">
      <Text dimColor>virtual_list:scroll_ref_middle_window</Text>
      <Messages
        messages={messages}
        tools={[]}
        commands={[]}
        verbose={false}
        toolJSX={null}
        toolUseConfirmQueue={[]}
        inProgressToolUseIDs={new Set()}
        isMessageSelectorVisible={false}
        conversationId="legacy-virtual-list"
        screen="transcript"
        streamingToolUses={[]}
        showAllInTranscript={false}
        hideLogo={true}
        isLoading={false}
        scrollRef={scrollRef}
      />
    </Box>
  )
}

function NonVirtualCapSection({
  Messages,
  Box,
  Text,
  messages,
}: {
  Messages: React.ComponentType<any>
  Box: React.ComponentType<any>
  Text: React.ComponentType<any>
  messages: unknown[]
}) {
  process.env.POEM_CODE_DISABLE_VIRTUAL_SCROLL = '1'
  return (
    <Box flexDirection="column" width="100%" marginTop={1}>
      <Text dimColor>virtual_list:disabled_cap_boundary</Text>
      <Messages
        messages={messages}
        tools={[]}
        commands={[]}
        verbose={false}
        toolJSX={null}
        toolUseConfirmQueue={[]}
        inProgressToolUseIDs={new Set()}
        isMessageSelectorVisible={false}
        conversationId="legacy-virtual-list-cap"
        screen="transcript"
        streamingToolUses={[]}
        showAllInTranscript={false}
        hideLogo={true}
        isLoading={false}
      />
    </Box>
  )
}

export async function renderLegacyTuiScenario(context: LegacyScenarioContext) {
  if (context.scenario !== 'message_list.virtual_list') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'MessageList') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.virtual_list_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  process.env.USER_TYPE = 'ant'
  process.env.POEM_CODE_NO_FLICKER = '1'
  process.env.POEM_CODE_DISABLE_FILE_CHECKPOINTING = '1'

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  const [
    legacyMessagesModule,
    legacyInkModule,
    appStateModule,
    terminalSizeModule,
    keybindingModule,
    loadKeybindingsModule,
  ] = await Promise.all([
    import(pathToFileURL(context.legacySource).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'components', 'TerminalSizeContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'keybindings', 'KeybindingContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'keybindings', 'loadUserBindings.ts')).href),
  ])

  const Messages = legacyMessagesModule.Messages
  const Box = legacyInkModule.Box
  const Text = legacyInkModule.Text
  const { AppStateProvider } = appStateModule
  const { TerminalSizeContext } = terminalSizeModule
  const { KeybindingProvider } = keybindingModule
  const { loadKeybindingsSyncWithWarnings } = loadKeybindingsModule

  if (!Messages) {
    throw new Error('legacy_messages_component_missing')
  }
  if (typeof Box !== 'function' || typeof Text !== 'function') {
    throw new Error('legacy_ink_primitives_missing')
  }
  if (typeof AppStateProvider !== 'function') {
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

  const { bindings } = loadKeybindingsSyncWithWarnings()
  const messages = makeLongHistoryMessages()
  const columns = Math.min(context.columns, 76)

  const node = (
    <AppStateProvider>
      <TerminalSizeContext.Provider value={{ columns, rows: 34 }}>
        <StaticKeybindingProvider KeybindingProvider={KeybindingProvider} bindings={bindings}>
          <Box flexDirection="column" width="100%">
            <Text dimColor>virtual_list:message_count={messages.length}</Text>
            <VirtualScrollSection Messages={Messages} Box={Box} Text={Text} messages={messages} />
            <NonVirtualCapSection Messages={Messages} Box={Box} Text={Text} messages={messages} />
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
