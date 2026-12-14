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
  if (context.scenario !== 'settings.save_cancel_flow') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'Settings') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.save_cancel_flow_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  const terminalQuerierModule = await import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'terminal-querier.ts')).href)
  const TerminalQuerier = terminalQuerierModule.TerminalQuerier
  if (typeof TerminalQuerier === 'function') {
    TerminalQuerier.prototype.send = () => Promise.resolve(undefined)
    TerminalQuerier.prototype.flush = () => Promise.resolve()
  }

  Object.assign(process.stdin, {
    isTTY: true,
    ref: () => process.stdin,
    setEncoding: () => process.stdin,
    setRawMode: () => process.stdin,
    unref: () => process.stdin,
  })

  const legacyModule = await import(pathToFileURL(context.legacySource).href)
  const ManagedSettingsSecurityDialog = legacyModule.ManagedSettingsSecurityDialog
  if (typeof ManagedSettingsSecurityDialog !== 'function') {
    throw new Error('legacy_managed_settings_security_dialog_missing_export')
  }

  const settings = {
    env: {
      POEM_CODE_BASH_DEFAULT_TIMEOUT_MS: '600000',
      POEM_CODE_ENABLE_TELEMETRY: 'true',
    },
    hooks: {
      PreToolUse: [
        {
          matcher: 'Bash|PowerShell',
          hooks: [
            {
              type: 'command',
              command: 'powershell.exe -NoProfile -File ./audit-managed-settings.ps1',
            },
          ],
        },
      ],
      Stop: [
        {
          hooks: [
            {
              type: 'command',
              command: 'node ./collect-session-summary.js',
            },
          ],
        },
      ],
    },
    permissions: {
      allow: ['Bash(npm test:*)', 'PowerShell(Get-ChildItem:*)'],
      deny: ['Bash(curl:*)'],
    },
    cleanupPeriodDays: 7,
  }

  const node = React.createElement(ManagedSettingsSecurityDialog, {
    settings,
    onAccept: () => {},
    onReject: () => {},
  })

  return {
    node,
    columns: Math.max(context.columns, 104),
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
