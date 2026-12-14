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

const TIMESTAMP = '2026-02-20T12:00:00.000Z'

function assistantToolUse(id: string, input: Record<string, unknown>) {
  return {
    type: 'assistant',
    uuid: `${id}-assistant`,
    timestamp: TIMESTAMP,
    message: {
      id: `${id}-message`,
      type: 'message',
      role: 'assistant',
      model: 'synthetic-legacy-fixture',
      stop_reason: 'tool_use',
      stop_sequence: null,
      usage: {
        input_tokens: 12,
        output_tokens: 24,
        cache_creation_input_tokens: 0,
        cache_read_input_tokens: 0,
        service_tier: null,
      },
      content: [
        {
          type: 'tool_use',
          id,
          name: 'Agent',
          input,
        },
      ],
    },
  }
}

function userToolResult(id: string, output: Record<string, unknown>, isError = false) {
  return {
    type: 'user',
    uuid: `${id}-result`,
    timestamp: TIMESTAMP,
    toolUseResult: output,
    message: {
      role: 'user',
      content: [
        {
          type: 'tool_result',
          tool_use_id: id,
          content: JSON.stringify(output),
          is_error: isError,
        },
      ],
    },
  }
}

function progressMessage(parentToolUseID: string, index: number, message: unknown) {
  return {
    type: 'progress',
    uuid: `${parentToolUseID}-progress-${index}`,
    timestamp: TIMESTAMP,
    parentToolUseID,
    data: {
      type: 'agent_progress',
      agentId: `agent-${parentToolUseID}`,
      message,
    },
  }
}

export async function renderLegacyTuiScenario(context: LegacyScenarioContext) {
  if (context.scenario !== 'message_list.grouped_tool_rendering') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'MessageList') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.grouped_tool_rendering_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  const legacyGroupedModule = await import(pathToFileURL(context.legacySource).href)
  const legacyAgentToolModule = await import(pathToFileURL(path.join(legacySrcRoot, 'tools', 'AgentTool', 'AgentTool.tsx')).href)
  const legacyMessagesModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'messages.ts')).href)
  const legacyInkModule = await import(pathToFileURL(path.join(legacySrcRoot, 'ink.ts')).href)
  const legacyAppStateModule = await import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href)

  const GroupedToolUseContent = legacyGroupedModule.GroupedToolUseContent
  const AgentTool = legacyAgentToolModule.AgentTool
  const buildMessageLookups = legacyMessagesModule.buildMessageLookups
  const Box = legacyInkModule.Box
  const Text = legacyInkModule.Text
  const AppStateProvider = legacyAppStateModule.AppStateProvider

  if (typeof GroupedToolUseContent !== 'function') {
    throw new Error('legacy_grouped_tool_use_content_missing')
  }
  if (!AgentTool?.renderGroupedToolUse) {
    throw new Error('legacy_agent_tool_grouped_renderer_missing')
  }
  if (typeof buildMessageLookups !== 'function') {
    throw new Error('legacy_build_message_lookups_missing')
  }
  if (typeof Box !== 'function' || typeof Text !== 'function') {
    throw new Error('legacy_ink_primitives_missing')
  }
  if (typeof AppStateProvider !== 'function') {
    throw new Error('legacy_app_state_provider_missing')
  }

  const resolvedUse = assistantToolUse('toolu_grouped_resolved', {
    description: 'Audit legacy grouped renderer parity',
    prompt: 'Inspect the grouped tool use snapshot gate and report the exact rendering behavior.',
    subagent_type: 'Explore',
  })
  const asyncUse = assistantToolUse('toolu_grouped_async', {
    description: 'Launch background verification worker',
    prompt: 'Run verification without blocking the primary session.',
    subagent_type: 'verification',
    run_in_background: true,
  })
  const errorUse = assistantToolUse('toolu_grouped_error', {
    description: 'Check a failure branch',
    prompt: 'Exercise the grouped tool error line.',
    subagent_type: 'worker',
  })
  const runningUse = assistantToolUse('toolu_grouped_running', {
    description: 'Continue scanning grouped output',
    prompt: 'Keep reading files and emit progress.',
    subagent_type: 'Explore',
  })

  const resolvedResult = userToolResult('toolu_grouped_resolved', {
    status: 'success',
    result: 'Grouped renderer parity notes collected.',
    totalDurationMs: 3200,
    totalTokens: 1840,
    totalToolUseCount: 3,
    agentId: 'agent-toolu_grouped_resolved',
  })
  const asyncResult = userToolResult('toolu_grouped_async', {
    status: 'async_launched',
    agentId: 'agent-toolu_grouped_async',
    outputFile: 'target/tui-legacy-snapshots/grouped-async-output.md',
  })
  const errorResult = userToolResult(
    'toolu_grouped_error',
    { status: 'failed', error: 'Synthetic grouped renderer failure branch.' },
    true,
  )

  const progressAssistant = assistantToolUse('toolu_child_read', {
    file_path: 'fixtures/tui/legacy-scenarios/message-list-grouped-tool-rendering.tsx',
  })
  const progressResult = userToolResult('toolu_child_read', {
    type: 'text',
    file: 'message-list-grouped-tool-rendering.tsx',
  })

  const progressMessages = [
    progressMessage('toolu_grouped_resolved', 1, progressAssistant),
    progressMessage('toolu_grouped_resolved', 2, progressResult),
    progressMessage('toolu_grouped_running', 1, progressAssistant),
  ]

  const normalizedMessages = [
    resolvedUse,
    asyncUse,
    errorUse,
    runningUse,
    resolvedResult,
    asyncResult,
    errorResult,
    ...progressMessages,
  ]
  const lookups = buildMessageLookups(normalizedMessages, normalizedMessages)
  const groupedMessage = {
    type: 'grouped_tool_use',
    uuid: 'grouped-message-list-agent-tool-use',
    timestamp: TIMESTAMP,
    toolName: 'Agent',
    messages: [resolvedUse, asyncUse, errorUse, runningUse],
    results: [resolvedResult, asyncResult, errorResult],
  }

  const node = (
    <AppStateProvider>
      <Box flexDirection="column" width="100%">
        <Text dimColor>grouped_tool_rendering:agent_mixed_states</Text>
        <GroupedToolUseContent
          message={groupedMessage}
          tools={[AgentTool]}
          lookups={lookups}
          inProgressToolUseIDs={new Set(['toolu_grouped_running'])}
          shouldAnimate={false}
        />
      </Box>
    </AppStateProvider>
  )

  return {
    node,
    columns: Math.min(context.columns, 72),
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
