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
  if (context.scenario !== 'prompt_input.completion_menu') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'PromptInput') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.completion_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  const [legacyModule, terminalSizeModule] = await Promise.all([
    import(pathToFileURL(context.legacySource).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'components', 'TerminalSizeContext.tsx')).href),
  ])

  const PromptInputFooterSuggestions =
    legacyModule.PromptInputFooterSuggestions ?? legacyModule.default
  const { TerminalSizeContext } = terminalSizeModule

  if (typeof PromptInputFooterSuggestions !== 'function') {
    throw new Error('legacy_prompt_input_footer_suggestions_missing_export')
  }
  if (!TerminalSizeContext?.Provider) {
    throw new Error('legacy_terminal_size_context_missing')
  }

  const suggestions = [
    {
      id: 'command-help',
      displayText: '/help',
      tag: 'command',
      description: 'Show commands and keyboard shortcuts',
    },
    {
      id: 'file-src-components-prompt-input-prompt-input-footer-suggestions-tsx',
      displayText: 'src/components/PromptInput/PromptInputFooterSuggestions.tsx',
      description: 'legacy suggestion renderer with middle path truncation',
    },
    {
      id: 'mcp-resource-design-system-token-reference',
      displayText: 'mcp://design-system/token-reference',
      description: 'Shared style resource exposed by MCP',
    },
    {
      id: 'agent-reviewer',
      displayText: 'Reviewer Agent',
      description: 'Checks diffs, regressions, and missing tests',
    },
    {
      id: 'shell-npm-test',
      displayText: '!npm test -- --runInBand',
      tag: 'shell',
      description: 'Run the focused test command for this fixture',
    },
    {
      id: 'custom-title-long',
      displayText: 'Custom workflow title that is intentionally long',
      tag: 'custom',
      description: 'Exercises command column truncation when the name is wider than forty percent',
    },
    {
      id: 'slack-channel-release',
      displayText: '#release-readiness',
      tag: 'slack',
      description: 'Post a compact status update to the release channel',
    },
  ]

  const selectedSuggestion = 4
  const selectedColumns = Math.max(context.columns, 88)
  const node = (
    <TerminalSizeContext.Provider value={{ columns: selectedColumns, rows: 12 }}>
      <PromptInputFooterSuggestions
        suggestions={suggestions}
        selectedSuggestion={selectedSuggestion}
        maxColumnWidth={34}
        overlay={true}
      />
    </TerminalSizeContext.Provider>
  )

  return {
    node,
    columns: selectedColumns,
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
