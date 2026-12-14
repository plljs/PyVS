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
  if (context.scenario !== 'task.shutdown_state') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'Task') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.shutdown_state_fixture') {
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
  if (typeof legacyModule.tryRenderShutdownMessage !== 'function') {
    throw new Error('legacy_shutdown_message_missing_try_render')
  }

  const shutdownRequest = {
    type: 'shutdown_request',
    requestId: 'shutdown-task-legacy-snapshot',
    from: 'Migration Auditor',
    reason: 'Stop background task after collecting TUI parity evidence.',
    timestamp: '2026-06-05T00:00:00.000Z',
  }
  const node = legacyModule.tryRenderShutdownMessage(JSON.stringify(shutdownRequest))
  if (!node) {
    throw new Error('legacy_shutdown_message_returned_null')
  }

  return {
    node,
    columns: context.columns,
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
