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
  if (context.scenario !== 'permission_dialog.debug_info') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'PermissionDialog') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.debug_info_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  const legacyModule = await import(pathToFileURL(context.legacySource).href)
  const appStateModule = await import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href)
  const inkModule = await import(pathToFileURL(path.join(legacySrcRoot, 'ink.ts')).href)

  const PermissionDecisionDebugInfo = legacyModule.PermissionDecisionDebugInfo
  const AppStateProvider = appStateModule.AppStateProvider
  const getDefaultAppState = appStateModule.getDefaultAppState
  const Box = inkModule.Box
  for (const [name, value] of Object.entries({
    PermissionDecisionDebugInfo,
    AppStateProvider,
    getDefaultAppState,
    Box,
  })) {
    if (typeof value !== 'function') {
      throw new Error(`legacy_permission_dialog_debug_info_missing_export:${name}`)
    }
  }

  const initialState = getDefaultAppState()
  const permissionContext = {
    ...initialState.toolPermissionContext,
    mode: 'default',
    alwaysAllowRules: {
      projectSettings: ['Bash(npm test -- --watch=false)', 'Read(src/**)'],
      userSettings: ['Bash(git status --short)'],
    },
    alwaysDenyRules: {
      projectSettings: ['Bash'],
    },
    alwaysAskRules: {
      localSettings: ['Read'],
    },
    additionalWorkingDirectories: new Map([
      [
        'D:/Desktop/PoemAI/PoemAI/packages/fixture',
        {
          path: 'D:/Desktop/PoemAI/PoemAI/packages/fixture',
          source: 'localSettings',
        },
      ],
    ]),
  }

  const permissionResult = {
    behavior: 'ask',
    message: 'Poem needs permission before running npm test -- --watch=false.',
    decisionReason: {
      type: 'subcommandResults',
      reasons: new Map([
        [
          'npm test -- --watch=false',
          {
            behavior: 'ask',
            message: 'Project policy asks before running Bash commands.',
            decisionReason: {
              type: 'rule',
              rule: {
                ruleValue: { toolName: 'Bash' },
                source: 'projectSettings',
                behavior: 'ask',
              },
            },
            suggestions: [
              {
                type: 'addRules',
                rules: [{ toolName: 'Bash', ruleContent: 'npm test -- --watch=false' }],
                behavior: 'allow',
                destination: 'projectSettings',
              },
            ],
          },
        ],
        [
          'cat package.json',
          {
            behavior: 'allow',
            decisionReason: {
              type: 'mode',
              mode: 'acceptEdits',
            },
          },
        ],
      ]),
    },
    suggestions: [
      {
        type: 'addRules',
        rules: [{ toolName: 'Bash', ruleContent: 'npm test -- --watch=false' }],
        behavior: 'allow',
        destination: 'projectSettings',
      },
      {
        type: 'addDirectories',
        directories: ['D:/Desktop/PoemAI/PoemAI/packages/fixture'],
        destination: 'localSettings',
      },
      {
        type: 'setMode',
        mode: 'plan',
        destination: 'session',
      },
    ],
  }

  const node = React.createElement(
    AppStateProvider,
    {
      initialState: {
        ...initialState,
        toolPermissionContext: permissionContext,
      },
    },
    React.createElement(
      Box,
      { flexDirection: 'column' },
      React.createElement(PermissionDecisionDebugInfo, {
        permissionResult,
        toolName: 'Bash',
      }),
    ),
  )

  return {
    node,
    columns: Math.max(context.columns, 112),
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
