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
  if (context.scenario !== 'diff.ide_prompt') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'Diff') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.ide_prompt_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..')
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
    showInIdeModule,
    permissionOptionsModule,
    appStateModule,
    terminalSizeModule,
    keybindingModule,
    loadKeybindingsModule,
    toolModule,
  ] = await Promise.all([
    import(pathToFileURL(path.join(legacySrcRoot, 'components', 'ShowInIDEPrompt.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'components', 'permissions', 'FilePermissionDialog', 'permissionOptions.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'components', 'TerminalSizeContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'keybindings', 'KeybindingContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'keybindings', 'loadUserBindings.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'Tool.ts')).href),
  ])

  const { ShowInIDEPrompt } = showInIdeModule
  const { getFilePermissionOptions } = permissionOptionsModule
  const { AppStateProvider, getDefaultAppState } = appStateModule
  const { TerminalSizeContext } = terminalSizeModule
  const { KeybindingProvider } = keybindingModule
  const { loadKeybindingsSyncWithWarnings } = loadKeybindingsModule
  const { getEmptyToolPermissionContext } = toolModule

  for (const [name, value] of Object.entries({
    ShowInIDEPrompt,
    getFilePermissionOptions,
    AppStateProvider,
    getDefaultAppState,
    KeybindingProvider,
    loadKeybindingsSyncWithWarnings,
    getEmptyToolPermissionContext,
  })) {
    if (typeof value !== 'function') {
      throw new Error(`legacy_diff_ide_prompt_missing_export:${name}`)
    }
  }
  if (!TerminalSizeContext?.Provider) {
    throw new Error('legacy_terminal_size_context_missing')
  }

  const filePath = 'src/components/StructuredDiff/IdePromptProbe.ts'
  const columns = Math.max(context.columns, 112)
  const toolPermissionContext = {
    ...getEmptyToolPermissionContext(),
    additionalWorkingDirectories: new Map([
      [
        'D:/Desktop/PoemAI/external',
        {
          path: 'D:/Desktop/PoemAI/external',
          source: 'session',
        },
      ],
    ]),
  }
  const options = getFilePermissionOptions({
    filePath,
    toolPermissionContext,
    operationType: 'write',
  })
  const initialState = {
    ...getDefaultAppState(),
    toolPermissionContext,
    verbose: true,
    mainLoopModel: 'sonnet',
    mainLoopModelForSession: 'sonnet',
  }
  const { bindings } = loadKeybindingsSyncWithWarnings()
  const keybindingProviderProps = {
    bindings,
    pendingChordRef: { current: null },
    pendingChord: null,
    setPendingChord: () => {},
    activeContexts: new Set(['Chat', 'Confirmation']),
    registerActiveContext: () => {},
    unregisterActiveContext: () => {},
    handlerRegistryRef: { current: new Map() },
  }
  const input = {
    file_path: filePath,
    edits: [
      {
        old_string: 'const mode = "terminal"',
        new_string: 'const mode = "ide"',
        replace_all: false,
      },
    ],
  }

  const node = React.createElement(
    AppStateProvider,
    { initialState },
    React.createElement(
      TerminalSizeContext.Provider,
      { value: { columns, rows: 28 } },
      React.createElement(
        KeybindingProvider,
        keybindingProviderProps,
        React.createElement(ShowInIDEPrompt, {
          filePath,
          input,
          options,
          ideName: 'VS Code',
          symlinkTarget: 'D:/Desktop/PoemAI/external/IdePromptProbe.ts',
          rejectFeedback: 'Keep this change in terminal diff only.',
          acceptFeedback: 'Apply the reviewed IDE diff.',
          setFocusedOption: () => {},
          onInputModeToggle: () => {},
          onChange: () => {},
          focusedOption: 'yes',
          yesInputMode: false,
          noInputMode: false,
        }),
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
