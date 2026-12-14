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

const PROMPT_TEXT =
  'Summarize the timestamp behavior for a user prompt in the message list.'
const TIMESTAMP = '2026-01-15T13:30:00.000Z'

export async function renderLegacyTuiScenario(context: LegacyScenarioContext) {
  if (context.scenario !== 'message_list.timestamp') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'MessageList') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.timestamp_snapshot') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  process.env.LC_ALL = 'en_US.UTF-8'
  process.env.TZ = 'UTC'

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  const legacyMessagesModule = await import(pathToFileURL(context.legacySource).href)
  const legacyTimestampModule = await import(
    pathToFileURL(path.join(legacySrcRoot, 'components', 'messages', 'HighlightedThinkingText.tsx')).href
  )
  const legacyActionsModule = await import(pathToFileURL(path.join(legacySrcRoot, 'components', 'messageActions.tsx')).href)
  const legacyInkModule = await import(pathToFileURL(path.join(legacySrcRoot, 'ink.ts')).href)

  if (!legacyMessagesModule.Messages) {
    throw new Error('legacy_messages_component_missing')
  }

  const HighlightedThinkingText = legacyTimestampModule.HighlightedThinkingText
  const MessageActionsSelectedContext = legacyActionsModule.MessageActionsSelectedContext
  const Box = legacyInkModule.Box
  const Text = legacyInkModule.Text

  if (typeof HighlightedThinkingText !== 'function') {
    throw new Error('legacy_highlighted_thinking_text_missing')
  }
  if (!MessageActionsSelectedContext?.Provider) {
    throw new Error('legacy_message_actions_selected_context_missing')
  }
  if (typeof Box !== 'function' || typeof Text !== 'function') {
    throw new Error('legacy_ink_primitives_missing')
  }

  const node = (
    <Box flexDirection="column" width="100%">
      <Text dimColor>timestamp:brief_visible</Text>
      <MessageActionsSelectedContext.Provider value={false}>
        <HighlightedThinkingText
          text={PROMPT_TEXT}
          useBriefLayout={true}
          timestamp={TIMESTAMP}
        />
      </MessageActionsSelectedContext.Provider>

      <Text dimColor>timestamp:brief_hidden_when_missing</Text>
      <MessageActionsSelectedContext.Provider value={false}>
        <HighlightedThinkingText text={PROMPT_TEXT} useBriefLayout={true} />
      </MessageActionsSelectedContext.Provider>

      <Text dimColor>timestamp:standard_prompt_hidden</Text>
      <MessageActionsSelectedContext.Provider value={false}>
        <HighlightedThinkingText
          text={PROMPT_TEXT}
          useBriefLayout={false}
          timestamp={TIMESTAMP}
        />
      </MessageActionsSelectedContext.Provider>
    </Box>
  )

  return {
    node,
    columns: Math.min(context.columns, 60),
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
