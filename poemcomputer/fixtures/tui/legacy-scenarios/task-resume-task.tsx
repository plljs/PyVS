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
  if (context.scenario !== 'task.resume_task') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'Task') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.resume_task_fixture') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacyProjectRoot = path.resolve(context.legacySource, '..', '..', '..')
  const legacySrcRoot = path.join(legacyProjectRoot, 'src')
  const legacyConfigModule = await import(
    pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href
  )
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }
  await import(pathToFileURL(path.join(legacySrcRoot, 'global-setup.js')).href)
  process.env.USER_TYPE = 'ant'
  process.env.POEM_CODE_ENABLE_TASKS = '1'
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
    taskListModule,
    backgroundTasksModule,
    appStateModule,
    terminalSizeModule,
    toolModule,
  ] = await Promise.all([
    import(pathToFileURL(context.legacySource).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'components', 'tasks', 'BackgroundTasksDialog.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'components', 'TerminalSizeContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'Tool.ts')).href),
  ])

  const { TaskListV2 } = taskListModule
  const { BackgroundTasksDialog } = backgroundTasksModule
  const { AppStateProvider, getDefaultAppState } = appStateModule
  const { TerminalSizeContext } = terminalSizeModule
  const { getEmptyToolPermissionContext } = toolModule

  if (typeof TaskListV2 !== 'function') {
    throw new Error('legacy_task_list_v2_missing_export')
  }
  if (typeof BackgroundTasksDialog !== 'function') {
    throw new Error('legacy_background_tasks_dialog_missing_export')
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

  const now = Date.now()
  const toolPermissionContext = getEmptyToolPermissionContext()
  const resumeTaskId = 'legacy-resume-shell-1'
  const taskList = [
    {
      id: '1',
      subject: 'Collect legacy resume task evidence',
      description: 'Render the task list before reopening a background shell from /tasks.',
      status: 'in_progress',
      owner: 'snapshot-auditor',
      blocks: [],
      blockedBy: [],
    },
    {
      id: '2',
      subject: 'Compare Rust task resume parity',
      description: 'Diff the Rust task view against the captured legacy renderer frame.',
      status: 'pending',
      blocks: [],
      blockedBy: ['1'],
    },
    {
      id: '3',
      subject: 'Archive approved snapshot',
      description: 'Commit the generated evidence after the real bridge succeeds.',
      status: 'completed',
      blocks: [],
      blockedBy: [],
    },
  ]
  const shellTask = {
    id: resumeTaskId,
    type: 'local_bash',
    status: 'running',
    description: 'Resume snapshot collector task',
    command: 'powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/tui/collect-legacy-tui-snapshots.ps1 -RunLegacyHarness',
    startTime: now - 187000,
    outputFile: `${resumeTaskId}.out`,
    outputOffset: 0,
    notified: false,
    completionStatusSentInAttachment: false,
    shellCommand: null,
    lastReportedTotalLines: 8,
    isBackgrounded: true,
  }
  const initialState = {
    ...getDefaultAppState(),
    toolPermissionContext,
    tasks: {
      [resumeTaskId]: shellTask,
    },
    activeOverlays: new Set(),
    foregroundedTaskId: undefined,
    expandedView: 'none',
    teamContext: undefined,
  }
  const noop = () => {}
  const toolUseContext = {
    options: {
      commands: [],
      debug: false,
      mainLoopModel: 'legacy-snapshot-model',
      tools: {},
      verbose: false,
      thinkingConfig: {},
      mcpClients: [],
      mcpResources: {},
      isNonInteractiveSession: false,
      agentDefinitions: { agents: {}, source: 'none' },
    },
    abortController: new AbortController(),
    readFileState: { has: () => false, get: () => undefined, set: noop },
    getAppState: () => initialState,
    setAppState: noop,
  }

  const columns = Math.max(context.columns, 100)
  const node = (
    <AppStateProvider initialState={initialState}>
      <TerminalSizeContext.Provider value={{ columns, rows: 32 }}>
        <TaskListV2 tasks={taskList} isStandalone={true} />
        <BackgroundTasksDialog
          toolUseContext={toolUseContext}
          initialDetailTaskId={resumeTaskId}
          onDone={noop}
        />
      </TerminalSizeContext.Provider>
    </AppStateProvider>
  )

  return {
    node,
    columns,
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
