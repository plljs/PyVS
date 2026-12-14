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
  if (context.scenario !== 'message_list.redacted_thinking') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'MessageList') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.redacted_thinking_snapshot') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  const legacyModule = await import(pathToFileURL(context.legacySource).href)
  const legacyInkModule = await import(pathToFileURL(path.join(legacySrcRoot, 'ink.ts')).href)
  const legacyAppStateModule = await import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href)

  const AssistantRedactedThinkingMessage = legacyModule.AssistantRedactedThinkingMessage
  const Box = legacyInkModule.Box
  const Text = legacyInkModule.Text
  const AppStateProvider = legacyAppStateModule.AppStateProvider

  if (typeof AssistantRedactedThinkingMessage !== 'function') {
    throw new Error('legacy_assistant_redacted_thinking_message_missing')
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
        <Text dimColor>redacted_thinking:no_margin</Text>
        <AssistantRedactedThinkingMessage addMargin={false} />
        <Text dimColor>redacted_thinking:with_margin</Text>
        <AssistantRedactedThinkingMessage addMargin={true} />
      </Box>
    </AppStateProvider>
  )

  return {
    node,
    columns: Math.min(context.columns, 48),
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
