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
  if (context.scenario !== 'task.background_footer') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'Task') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.background_footer_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }
  await import(pathToFileURL(path.join(legacySrcRoot, 'global-setup.js')).href)
  process.env.USER_TYPE = 'ant'
  process.env.POEM_CODE_NO_FLICKER = '1'

  const [
    legacyModule,
    appStateModule,
    terminalSizeModule,
    promptOverlayModule,
    toolModule,
  ] = await Promise.all([
    import(pathToFileURL(context.legacySource).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'components', 'TerminalSizeContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'context', 'promptOverlayContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'Tool.ts')).href),
  ])

  const PromptInputFooter = legacyModule.default
  const { AppStateProvider, getDefaultAppState } = appStateModule
  const { TerminalSizeContext } = terminalSizeModule
  const { PromptOverlayProvider } = promptOverlayModule
  const { getEmptyToolPermissionContext } = toolModule

  if (!PromptInputFooter) {
    throw new Error('legacy_prompt_input_footer_missing_default_export')
  }
  if (typeof AppStateProvider !== 'function' || typeof getDefaultAppState !== 'function') {
    throw new Error('legacy_app_state_provider_missing')
  }
  if (!TerminalSizeContext?.Provider) {
    throw new Error('legacy_terminal_size_context_missing')
  }
  if (typeof PromptOverlayProvider !== 'function') {
    throw new Error('legacy_prompt_overlay_provider_missing')
  }
  if (typeof getEmptyToolPermissionContext !== 'function') {
    throw new Error('legacy_empty_tool_permission_context_missing')
  }

  const now = Date.now()
  const toolPermissionContext = getEmptyToolPermissionContext()
  const initialState = {
    ...getDefaultAppState(),
    toolPermissionContext,
    tasks: {
      'legacy-bg-shell-1': {
        id: 'legacy-bg-shell-1',
        type: 'local_bash',
        status: 'running',
        description: 'Run background migration audit',
        command: 'npm run legacy:audit',
        startTime: now - 124000,
        outputFile: 'legacy-bg-shell-1.out',
        outputOffset: 0,
        notified: false,
        completionStatusSentInAttachment: false,
        shellCommand: null,
        lastReportedTotalLines: 12,
        isBackgrounded: true,
      },
      'legacy-bg-monitor-1': {
        id: 'legacy-bg-monitor-1',
        type: 'local_bash',
        status: 'running',
        description: 'Watch snapshot collector output',
        command: 'tail -f target/tui-legacy-snapshots/collector.log',
        startTime: now - 86000,
        outputFile: 'legacy-bg-monitor-1.out',
        outputOffset: 0,
        notified: false,
        completionStatusSentInAttachment: false,
        shellCommand: null,
        lastReportedTotalLines: 4,
        isBackgrounded: true,
        kind: 'monitor',
      },
    },
    teamContext: undefined,
    footerSelection: 'tasks',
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
      <TerminalSizeContext.Provider value={{ columns: context.columns, rows: 30 }}>
        <PromptOverlayProvider>
          <PromptInputFooter
            apiKeyStatus="valid"
            debug={false}
            exitMessage={{ show: false }}
            vimMode={undefined}
            mode="prompt"
            autoUpdaterResult={null}
            isAutoUpdating={false}
            verbose={false}
            onAutoUpdaterResult={noop}
            onChangeIsUpdating={noop}
            suggestions={[]}
            selectedSuggestion={0}
            maxColumnWidth={context.columns}
            toolPermissionContext={toolPermissionContext}
            helpOpen={false}
            suppressHint={false}
            isLoading={false}
            tasksSelected={true}
            teamsSelected={false}
            bridgeSelected={false}
            tmuxSelected={false}
            teammateFooterIndex={undefined}
            ideSelection={undefined}
            mcpClients={[]}
            isPasting={false}
            isInputWrapped={false}
            messages={[]}
            isSearching={false}
            historyQuery=""
            setHistoryQuery={noop}
            historyFailedMatch={false}
            onOpenTasksDialog={noop}
          />
        </PromptOverlayProvider>
      </TerminalSizeContext.Provider>
    </AppStateProvider>
  )

  return {
    node,
    columns: context.columns,
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
