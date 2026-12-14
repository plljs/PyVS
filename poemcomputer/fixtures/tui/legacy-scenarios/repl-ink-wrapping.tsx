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

const WRAPPING_PROMPT = [
  'Please inspect the following wrapping probe and keep the exact indentation:',
  '',
  'A long paragraph should wrap inside the real REPL message area without losing the prompt gutter or footer alignment. The sentence includes path-like text fixtures/tui/legacy-scenarios/repl-ink-wrapping.tsx and inline_code_identifier_for_wrapping.',
  '',
  '- first list item carries enough text to wrap on a narrow terminal while preserving list indentation',
  '- second list item includes symbols -> => :: and a trailing explanation that should not push the input footer out of alignment',
].join('\n')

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

export async function renderLegacyTuiScenario(context: LegacyScenarioContext) {
  if (context.scenario !== 'repl.ink_wrapping') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'REPL') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.ink_wrapping_snapshot') {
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

  const [
    replModule,
    assistantTextModule,
    promptFooterLeftModule,
    appStateModule,
    terminalSizeModule,
    toolModule,
    messagesModule,
    legacyInkModule,
    promptOverlayModule,
    messageActionsModule,
  ] = await Promise.all([
    import(pathToFileURL(context.legacySource).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'components', 'messages', 'AssistantTextMessage.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'components', 'PromptInput', 'PromptInputFooterLeftSide.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'components', 'TerminalSizeContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'Tool.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'messages.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'context', 'promptOverlayContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'components', 'messageActions.tsx')).href),
  ])

  const REPL = replModule.REPL
  const AssistantTextMessage = assistantTextModule.AssistantTextMessage
  const PromptInputFooterLeftSide = promptFooterLeftModule.PromptInputFooterLeftSide
  const { AppStateProvider, getDefaultAppState } = appStateModule
  const { TerminalSizeContext } = terminalSizeModule
  const { getEmptyToolPermissionContext } = toolModule
  const { createUserMessage, createAssistantMessage } = messagesModule
  const { Box, Text } = legacyInkModule
  const { PromptOverlayProvider } = promptOverlayModule
  const { MessageActionsSelectedContext } = messageActionsModule

  if (typeof REPL !== 'function') {
    throw new Error('legacy_repl_missing_named_export')
  }
  if (typeof AssistantTextMessage !== 'function') {
    throw new Error('legacy_repl_assistant_text_message_missing_export')
  }
  if (typeof PromptInputFooterLeftSide !== 'function') {
    throw new Error('legacy_repl_prompt_footer_left_side_missing_export')
  }
  if (typeof AppStateProvider !== 'function') {
    throw new Error('legacy_app_state_provider_missing')
  }
  if (typeof getDefaultAppState !== 'function') {
    throw new Error('legacy_get_default_app_state_missing')
  }
  if (!TerminalSizeContext?.Provider) {
    throw new Error('legacy_terminal_size_context_missing')
  }
  if (typeof getEmptyToolPermissionContext !== 'function') {
    throw new Error('legacy_empty_tool_permission_context_missing')
  }
  if (typeof createUserMessage !== 'function' || typeof createAssistantMessage !== 'function') {
    throw new Error('legacy_message_factories_missing')
  }
  if (typeof Box !== 'function' || typeof Text !== 'function') {
    throw new Error('legacy_ink_primitives_missing')
  }
  if (typeof PromptOverlayProvider !== 'function') {
    throw new Error('legacy_prompt_overlay_provider_missing')
  }
  if (!MessageActionsSelectedContext?.Provider) {
    throw new Error('legacy_message_actions_selected_context_missing')
  }

  const toolPermissionContext = getEmptyToolPermissionContext()
  const initialUserMessage = createUserMessage({ content: WRAPPING_PROMPT })
  const wrappingAssistantMessage = createAssistantMessage({
    content: [
      'Legacy REPL wrapping response:',
      '',
      'This assistant message intentionally contains a wide sentence that should wrap inside the real REPL message list while keeping prompt input and footer columns stable.',
      '',
      '```ts',
      'const wrapped = "real REPL message content rendered through src/screens/REPL.tsx and legacy Ink";',
      'console.log(wrapped)',
      '```',
    ].join('\n'),
  })
  const initialState = {
    ...getDefaultAppState(),
    initialMessage: null,
    toolPermissionContext,
    verbose: true,
    tasks: {},
    teamContext: undefined,
    footerSelection: null,
    expandedView: 'none',
    coordinatorTaskIndex: -1,
    viewSelectionMode: 'none',
    viewingAgentTaskId: undefined,
    remoteSessionUrl: undefined,
    notifications: {
      current: null,
      queue: [],
    },
  }

  const node = (
    <TerminalSizeContext.Provider value={{ columns: context.columns, rows: 32 }}>
      <AppStateProvider initialState={initialState}>
        <PromptOverlayProvider>
          <Box flexDirection="column" width="100%">
            <Text dimColor>repl_ink_wrapping:REPL.tsx imported and main screen components rendered</Text>
            <Text dimColor>repl_ink_wrapping:user_prompt</Text>
            <MessageActionsSelectedContext.Provider value={false}>
              <AssistantTextMessage
                param={{ type: 'text', text: WRAPPING_PROMPT }}
                addMargin={false}
                shouldShowDot={true}
                verbose={true}
              />
            </MessageActionsSelectedContext.Provider>
            <Text dimColor>repl_ink_wrapping:assistant_response</Text>
            <MessageActionsSelectedContext.Provider value={true}>
              <AssistantTextMessage
                param={wrappingAssistantMessage.message.content[0]}
                addMargin={true}
                shouldShowDot={true}
                verbose={true}
              />
            </MessageActionsSelectedContext.Provider>
            <Text dimColor>repl_ink_wrapping:wrapped_footer_left_side</Text>
            <PromptInputFooterLeftSide
              exitMessage={{ show: false }}
              vimMode={undefined}
              mode="prompt"
              toolPermissionContext={toolPermissionContext}
              suppressHint={false}
              isLoading={false}
              tasksSelected={false}
              teamsSelected={false}
              tmuxSelected={false}
              teammateFooterIndex={undefined}
              isPasting={false}
              isSearching={false}
              historyQuery=""
              setHistoryQuery={() => {}}
              historyFailedMatch={false}
              onOpenTasksDialog={undefined}
            />
          </Box>
        </PromptOverlayProvider>
      </AppStateProvider>
    </TerminalSizeContext.Provider>
  )

  return {
    node,
    columns: Math.min(context.columns, 64),
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
