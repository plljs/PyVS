import { pathToFileURL } from 'node:url'
import * as path from 'node:path'

type LegacyScenarioContext = {
  scenario: string
  legacySource: string
  ui: string
  gate: string
  columns: number
}

export async function renderLegacyTuiScenario(context: LegacyScenarioContext) {
  if (context.scenario !== 'ask_user_question.result_message') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'AskUserQuestion') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.result_message_snapshot') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  const legacyModule = await import(pathToFileURL(context.legacySource).href)
  const AskUserQuestionTool = legacyModule.AskUserQuestionTool
  if (!AskUserQuestionTool || typeof AskUserQuestionTool.renderToolResultMessage !== 'function') {
    throw new Error('legacy_ask_user_question_tool_missing_render_result')
  }

  const node = AskUserQuestionTool.renderToolResultMessage(
    {
      questions: [
        {
          question: 'Which migration gap should be fixed first?',
          header: 'Priority',
          options: [
            {
              label: 'TUI',
              description: 'Capture legacy UI snapshots before adjusting Rust layout.',
            },
            {
              label: 'Runtime',
              description: 'Wire the runtime provider before UI parity work.',
            },
          ],
          multiSelect: false,
        },
      ],
      answers: {
        'Which migration gap should be fixed first?': 'TUI',
      },
    },
    'toolu_legacy_ask_user_question_result',
  )

  return {
    node,
    columns: context.columns,
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
