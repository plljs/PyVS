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
  if (context.scenario !== 'prompt_input.vim_mode') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'PromptInput') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.vim_mode_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }
  if (typeof legacyConfigModule._setGlobalConfigCacheForTesting === 'function') {
    legacyConfigModule._setGlobalConfigCacheForTesting({
      ...legacyConfigModule.DEFAULT_GLOBAL_CONFIG,
      editorMode: 'vim',
    })
  }
  await import(pathToFileURL(path.join(legacySrcRoot, 'global-setup.js')).href)
  process.env.USER_TYPE = 'ant'
  process.env.POEM_CODE_NO_FLICKER = '1'

  Object.assign(process.stdin, {
    isTTY: true,
    ref: () => process.stdin,
    setEncoding: () => process.stdin,
    setRawMode: () => process.stdin,
    unref: () => process.stdin,
  })

  const terminalQuerierModule = await import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'terminal-querier.ts')).href)
  const TerminalQuerier = terminalQuerierModule.TerminalQuerier
  if (typeof TerminalQuerier === 'function') {
    TerminalQuerier.prototype.send = () => Promise.resolve(undefined)
    TerminalQuerier.prototype.flush = () => Promise.resolve()
  }

  const [
    inputModesModule,
    footerLeftModule,
    appStateModule,
    terminalSizeModule,
    toolModule,
    inkModule,
  ] = await Promise.all([
    import(pathToFileURL(context.legacySource).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'components', 'PromptInput', 'PromptInputFooterLeftSide.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'components', 'TerminalSizeContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'Tool.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink.ts')).href),
  ])

  const {
    getModeFromInput,
    getValueFromInput,
    isInputModeCharacter,
    prependModeCharacterToInput,
  } = inputModesModule
  const { PromptInputFooterLeftSide } = footerLeftModule
  const { AppStateProvider, getDefaultAppState } = appStateModule
  const { TerminalSizeContext } = terminalSizeModule
  const { getEmptyToolPermissionContext } = toolModule
  const { Box, Text } = inkModule

  if (
    typeof getModeFromInput !== 'function' ||
    typeof getValueFromInput !== 'function' ||
    typeof isInputModeCharacter !== 'function' ||
    typeof prependModeCharacterToInput !== 'function'
  ) {
    throw new Error('legacy_prompt_input_modes_missing_exports')
  }
  if (typeof PromptInputFooterLeftSide !== 'function') {
    throw new Error('legacy_prompt_input_footer_left_side_missing_export')
  }
  if (typeof AppStateProvider !== 'function' || typeof getDefaultAppState !== 'function') {
    throw new Error('legacy_app_state_provider_missing')
  }
  if (!TerminalSizeContext?.Provider) {
    throw new Error('legacy_terminal_size_context_missing')
  }
  if (typeof getEmptyToolPermissionContext !== 'function') {
    throw new Error('legacy_empty_tool_permission_context_missing')
  }

  const bashPrefixed = prependModeCharacterToInput('cargo test --offline -p poem-cli', 'bash')
  const modeFromBang = getModeFromInput(bashPrefixed)
  const valueFromBang = getValueFromInput(bashPrefixed)
  const bangIsModeCharacter = isInputModeCharacter('!')
  if (bashPrefixed !== '!cargo test --offline -p poem-cli' || modeFromBang !== 'bash' || valueFromBang !== 'cargo test --offline -p poem-cli' || bangIsModeCharacter !== true) {
    throw new Error('legacy_prompt_input_modes_unexpected_behavior')
  }

  const toolPermissionContext = getEmptyToolPermissionContext()
  const initialState = {
    ...getDefaultAppState(),
    toolPermissionContext,
    tasks: {},
    teamContext: undefined,
    footerSelection: null,
    expandedView: 'none',
    coordinatorTaskIndex: -1,
    viewSelectionMode: 'none',
    viewingAgentTaskId: undefined,
    remoteSessionUrl: undefined,
    notifications: {
      current: null,
      queue: [],
    },
  }

  const noop = () => {}
  const node = (
    <AppStateProvider initialState={initialState}>
      <TerminalSizeContext.Provider value={{ columns: Math.max(context.columns, 100), rows: 30 }}>
        <Box flexDirection="column">
          <Box>
            <Text bold={true}>PromptInput vim key-flow</Text>
          </Box>
          <Box>
            <Text dimColor={true}>inputModes: {bashPrefixed} -> {modeFromBang} / {valueFromBang}</Text>
          </Box>
          <Box>
            <Text dimColor={true}>normal: Esc returns NORMAL; i/a/o returns INSERT</Text>
          </Box>
          <Box>
            <Text dimColor={true}>insert footer:</Text>
            <PromptInputFooterLeftSide
              exitMessage={{ show: false }}
              vimMode="INSERT"
              mode="prompt"
              toolPermissionContext={toolPermissionContext}
              suppressHint={false}
              isLoading={false}
              tasksSelected={false}
              teamsSelected={false}
              tmuxSelected={false}
              teammateFooterIndex={undefined}
              isPasting={false}
              isSearching={false}
              historyQuery=""
              setHistoryQuery={noop}
              historyFailedMatch={false}
              onOpenTasksDialog={undefined}
            />
          </Box>
          <Box>
            <Text dimColor={true}>normal footer:</Text>
            <PromptInputFooterLeftSide
              exitMessage={{ show: false }}
              vimMode="NORMAL"
              mode="prompt"
              toolPermissionContext={toolPermissionContext}
              suppressHint={false}
              isLoading={false}
              tasksSelected={false}
              teamsSelected={false}
              tmuxSelected={false}
              teammateFooterIndex={undefined}
              isPasting={false}
              isSearching={false}
              historyQuery=""
              setHistoryQuery={noop}
              historyFailedMatch={false}
              onOpenTasksDialog={undefined}
            />
          </Box>
        </Box>
      </TerminalSizeContext.Provider>
    </AppStateProvider>
  )

  return {
    node,
    columns: Math.max(context.columns, 100),
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
