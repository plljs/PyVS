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

function setMacroRuntime() {
  ;(globalThis as typeof globalThis & { MACRO?: Record<string, string> }).MACRO = {
    VERSION: '1.0.0-legacy-snapshot',
    BUILD_TIME: '2026-04-01T12:00:00.000Z',
    PACKAGE_URL: '@poemai-ai/poem-code',
    NATIVE_PACKAGE_URL: '@poemai-ai/poem-code-native',
    FEEDBACK_CHANNEL: 'https://github.com/poemai/poem-code/issues',
    ISSUES_EXPLAINER: 'open a Poem Code issue',
    VERSION_CHANGELOG: '',
  }
}

function shimStdin() {
  Object.assign(process.stdin, {
    isTTY: true,
    ref: () => process.stdin,
    setEncoding: () => process.stdin,
    setRawMode: () => process.stdin,
    unref: () => process.stdin,
  })
}

export async function renderLegacyTuiScenario(context: LegacyScenarioContext) {
  if (context.scenario !== 'permission_dialog.rule_editing') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'PermissionDialog') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.rule_editing_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..', '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  await import(pathToFileURL(path.join(legacySrcRoot, 'global-setup.js')).href)
  setMacroRuntime()
  process.env.POEM_CODE_NO_FLICKER = '1'
  process.env.POEM_CODE_DISABLE_FILE_CHECKPOINTING = '1'
  process.env.USER_TYPE = 'ant'
  shimStdin()

  const terminalQuerierModule = await import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'terminal-querier.ts')).href)
  const TerminalQuerier = terminalQuerierModule.TerminalQuerier
  if (typeof TerminalQuerier === 'function') {
    TerminalQuerier.prototype.send = () => Promise.resolve(undefined)
    TerminalQuerier.prototype.flush = () => Promise.resolve()
  }

  const [
    addRulesModule,
    removeDirectoryModule,
    appStateModule,
    terminalSizeModule,
    keybindingModule,
    loadKeybindingsModule,
    inkModule,
    toolModule,
  ] = await Promise.all([
    import(pathToFileURL(context.legacySource).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'components', 'permissions', 'rules', 'RemoveWorkspaceDirectory.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'components', 'TerminalSizeContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'keybindings', 'KeybindingContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'keybindings', 'loadUserBindings.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'Tool.ts')).href),
  ])

  const AddPermissionRules = addRulesModule.AddPermissionRules
  const RemoveWorkspaceDirectory = removeDirectoryModule.RemoveWorkspaceDirectory
  const { AppStateProvider, getDefaultAppState } = appStateModule
  const { TerminalSizeContext } = terminalSizeModule
  const { KeybindingProvider } = keybindingModule
  const { loadKeybindingsSyncWithWarnings } = loadKeybindingsModule
  const { Box, Text } = inkModule
  const { getEmptyToolPermissionContext } = toolModule

  for (const [name, value] of Object.entries({
    AddPermissionRules,
    RemoveWorkspaceDirectory,
    AppStateProvider,
    getDefaultAppState,
    KeybindingProvider,
    loadKeybindingsSyncWithWarnings,
    Box,
    Text,
    getEmptyToolPermissionContext,
  })) {
    if (typeof value !== 'function') {
      throw new Error(`legacy_permission_dialog_rule_editing_missing_export:${name}`)
    }
  }
  if (!TerminalSizeContext?.Provider) {
    throw new Error('legacy_terminal_size_context_missing')
  }

  const basePermissionContext = {
    ...getEmptyToolPermissionContext(),
    mode: 'default',
    alwaysAllowRules: {
      projectSettings: ['Bash(npm test:*)', 'Read(D:/Desktop/PoemAI/PoemAI/src/**)'],
      userSettings: ['WebFetch(domain:docs.poemai.local)'],
    },
    alwaysDenyRules: {
      localSettings: ['Bash(curl http://*)'],
      projectSettings: ['PowerShell(Invoke-WebRequest:*)'],
    },
    alwaysAskRules: {
      projectSettings: ['Bash(git push:*)'],
    },
    additionalWorkingDirectories: new Map([
      [
        'D:/Desktop/PoemAI/PoemAI/packages/fixture',
        {
          path: 'D:/Desktop/PoemAI/PoemAI/packages/fixture',
          source: 'localSettings',
        },
      ],
      [
        'D:/Desktop/PoemAI/poemcli/rust',
        {
          path: 'D:/Desktop/PoemAI/poemcli/rust',
          source: 'session',
        },
      ],
    ]),
    isBypassPermissionsModeAvailable: true,
    isAutoModeAvailable: true,
  }

  const initialState = {
    ...getDefaultAppState(),
    toolPermissionContext: basePermissionContext,
    verbose: true,
    mainLoopModel: 'sonnet',
    mainLoopModelForSession: 'sonnet',
  }

  const setPermissionContext = () => {}
  const addHandlers = {
    onAddRules: () => {},
    onCancel: () => {},
    initialContext: basePermissionContext,
    setToolPermissionContext: setPermissionContext,
  }
  const columns = Math.max(context.columns, 122)
  const { bindings } = loadKeybindingsSyncWithWarnings()
  const keybindingProviderProps = {
    bindings,
    pendingChordRef: { current: null },
    pendingChord: null,
    setPendingChord: () => {},
    activeContexts: new Set(['Settings', 'Confirmation']),
    registerActiveContext: () => {},
    unregisterActiveContext: () => {},
    handlerRegistryRef: { current: new Map() },
  }

  const allowRuleValues = [
    { toolName: 'Bash', ruleContent: 'npm test:*' },
    { toolName: 'Read', ruleContent: 'D:/Desktop/PoemAI/PoemAI/src/**' },
  ]
  const denyRuleValues = [
    { toolName: 'PowerShell', ruleContent: 'Invoke-WebRequest:*' },
    { toolName: 'WebFetch', ruleContent: 'domain:untrusted.example' },
  ]

  const node = React.createElement(
    AppStateProvider,
    { initialState },
    React.createElement(
      TerminalSizeContext.Provider,
      { value: { columns, rows: 46 } },
      React.createElement(
        KeybindingProvider,
        keybindingProviderProps,
        React.createElement(
          Box,
          { flexDirection: 'column', gap: 1 },
          React.createElement(Text, { bold: true }, 'Add allow rules: tool and project path'),
          React.createElement(AddPermissionRules, {
            ...addHandlers,
            ruleValues: allowRuleValues,
            ruleBehavior: 'allow',
          }),
          React.createElement(Text, { bold: true }, 'Add deny rules: tool command and remote domain'),
          React.createElement(AddPermissionRules, {
            ...addHandlers,
            ruleValues: denyRuleValues,
            ruleBehavior: 'deny',
          }),
          React.createElement(Text, { bold: true }, 'Remove directory rule confirmation'),
          React.createElement(RemoveWorkspaceDirectory, {
            directoryPath: 'D:/Desktop/PoemAI/PoemAI/packages/fixture',
            onRemove: () => {},
            onCancel: () => {},
            permissionContext: basePermissionContext,
            setPermissionContext,
          }),
        ),
      ),
    ),
  )

  return {
    node,
    columns,
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
