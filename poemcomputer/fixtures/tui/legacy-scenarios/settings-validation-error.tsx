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
  if (context.scenario !== 'settings.validation_error') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'Settings') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.validation_error_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  const legacyModule = await import(pathToFileURL(context.legacySource).href)
  const ValidationErrorsList = legacyModule.ValidationErrorsList
  if (typeof ValidationErrorsList !== 'function') {
    throw new Error('legacy_validation_errors_list_missing_export')
  }

  const errors = [
    {
      file: '.poem/settings.local.json',
      path: '',
      message: 'Invalid or malformed JSON',
      invalidValue: null,
      suggestion: 'Fix the JSON syntax before Poem Code can load local settings.',
      docLink: 'https://docs.anthropic.com/en/docs/claude-code/settings',
    },
    {
      file: '.poem/settings.local.json',
      path: 'permissions.defaultMode',
      message: 'Invalid value. Expected one of: "ask", "plan", "acceptEdits", "bypassPermissions"',
      expected: '"ask", "plan", "acceptEdits", "bypassPermissions"',
      invalidValue: 'alwaysAllow',
      suggestion: 'Use "ask" for normal confirmation prompts or "plan" for read-only planning.',
    },
    {
      file: '.poem/settings.local.json',
      path: 'permissions.allow.2',
      message: 'Invalid permission rule "Bash(rm -rf /)": command is too broad',
      invalidValue: 'Bash(rm -rf /)',
    },
    {
      file: '.poem/settings.json',
      path: 'cleanupPeriodDays',
      message: 'Expected number, but received string',
      expected: 'number',
      invalidValue: 'thirty',
      suggestion: 'Set cleanupPeriodDays to a numeric day count.',
    },
    {
      file: '.poem/settings.json',
      path: 'env.POEM_API_KEY',
      message: 'Unrecognized field: POEM_API_KEY',
      invalidValue: 'sk-redacted',
      docLink: 'https://docs.anthropic.com/en/docs/claude-code/settings#environment-variables',
    },
  ]

  const node = React.createElement(ValidationErrorsList, { errors })

  return {
    node,
    columns: Math.max(context.columns, 96),
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
