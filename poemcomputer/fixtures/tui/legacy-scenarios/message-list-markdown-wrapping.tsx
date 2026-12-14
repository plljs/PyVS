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

const MARKDOWN_FIXTURE = [
  '### Markdown wrapping baseline',
  '',
  'This paragraph intentionally contains a narrow terminal wrapping probe with `inline_code_identifier` and a long path-like token: `fixtures/tui/legacy-scenarios/message-list-markdown-wrapping.tsx`.',
  '',
  '- First bullet keeps enough prose to wrap across multiple terminal rows while preserving the bullet indentation.',
  '- Second bullet includes **bold text**, _emphasis_, and `code spans` so legacy Markdown formatting survives wrapping.',
  '',
  '> A quoted assistant note should wrap with the quote marker intact and keep the continuation text aligned.',
  '',
  '```ts',
  'const wrapped = "code fences should retain indentation and avoid prose wrapping";',
  'console.log(wrapped)',
  '```',
].join('\n')

export async function renderLegacyTuiScenario(context: LegacyScenarioContext) {
  if (context.scenario !== 'message_list.markdown_wrapping') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'MessageList') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.markdown_wrapping_snapshot') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  const legacyModule = await import(pathToFileURL(context.legacySource).href)
  const legacyActionsModule = await import(pathToFileURL(path.join(legacySrcRoot, 'components', 'messageActions.tsx')).href)
  const legacyInkModule = await import(pathToFileURL(path.join(legacySrcRoot, 'ink.ts')).href)
  const legacyAppStateModule = await import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href)

  const AssistantTextMessage = legacyModule.AssistantTextMessage
  const MessageActionsSelectedContext = legacyActionsModule.MessageActionsSelectedContext
  const Box = legacyInkModule.Box
  const Text = legacyInkModule.Text
  const AppStateProvider = legacyAppStateModule.AppStateProvider

  if (typeof AssistantTextMessage !== 'function') {
    throw new Error('legacy_assistant_text_message_missing')
  }
  if (!MessageActionsSelectedContext?.Provider) {
    throw new Error('legacy_message_actions_selected_context_missing')
  }
  if (typeof Box !== 'function' || typeof Text !== 'function') {
    throw new Error('legacy_ink_primitives_missing')
  }
  if (typeof AppStateProvider !== 'function') {
    throw new Error('legacy_app_state_provider_missing')
  }

  const node = (
    <AppStateProvider>
      <Box flexDirection="column" width="100%">
        <Text dimColor>markdown_wrapping:unselected</Text>
        <MessageActionsSelectedContext.Provider value={false}>
          <AssistantTextMessage
            param={{ type: 'text', text: MARKDOWN_FIXTURE }}
            addMargin={false}
            shouldShowDot={true}
            verbose={true}
          />
        </MessageActionsSelectedContext.Provider>
        <Text dimColor>markdown_wrapping:selected</Text>
        <MessageActionsSelectedContext.Provider value={true}>
          <AssistantTextMessage
            param={{ type: 'text', text: MARKDOWN_FIXTURE }}
            addMargin={true}
            shouldShowDot={true}
            verbose={true}
          />
        </MessageActionsSelectedContext.Provider>
      </Box>
    </AppStateProvider>
  )

  return {
    node,
    columns: Math.min(context.columns, 56),
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
