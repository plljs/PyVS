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
  if (context.scenario !== 'task.error_state') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'Task') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.error_state_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacyProjectRoot = path.resolve(context.legacySource, '..', '..', '..', '..')
  const legacyConfigModule = await import(
    pathToFileURL(path.join(legacyProjectRoot, 'src', 'utils', 'config.ts')).href
  )
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  const legacyModule = await import(pathToFileURL(context.legacySource).href)
  if (typeof legacyModule.SystemAPIErrorMessage !== 'function') {
    throw new Error('legacy_system_api_error_message_missing_component')
  }

  const error = Object.assign(new Error('Connection error.'), {
    status: 503,
    cause: Object.assign(new Error('connect ETIMEDOUT 203.0.113.10:443'), {
      code: 'ETIMEDOUT',
    }),
  })
  const message = {
    type: 'system',
    subtype: 'api_error',
    level: 'error',
    cause: error.cause,
    error,
    retryInMs: 5000,
    retryAttempt: 4,
    maxRetries: 5,
    timestamp: '2026-06-05T00:00:00.000Z',
    uuid: 'legacy-task-error-state-snapshot',
  }

  return {
    node: React.createElement(legacyModule.SystemAPIErrorMessage, {
      message,
      verbose: false,
    }),
    columns: context.columns,
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
