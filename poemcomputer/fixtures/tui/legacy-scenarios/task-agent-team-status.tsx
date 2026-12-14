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
  if (context.scenario !== 'task.agent_team_status') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'Task') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.agent_team_status_fixture') {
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
    teamStatusModule,
    appStateModule,
    terminalSizeModule,
    toolModule,
  ] = await Promise.all([
    import(pathToFileURL(context.legacySource).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'components', 'teams', 'TeamStatus.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'components', 'TerminalSizeContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'Tool.ts')).href),
  ])

  const { TaskListV2 } = taskListModule
  const { TeamStatus } = teamStatusModule
  const { AppStateProvider, getDefaultAppState } = appStateModule
  const { TerminalSizeContext } = terminalSizeModule
  const { getEmptyToolPermissionContext } = toolModule

  if (typeof TaskListV2 !== 'function') {
    throw new Error('legacy_task_list_v2_missing_export')
  }
  if (typeof TeamStatus !== 'function') {
    throw new Error('legacy_team_status_missing_export')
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
  const teamName = 'legacy-snapshot-team'
  const leadAgentId = `team-lead@${teamName}`
  const researcherAgentId = `researcher@${teamName}`
  const reviewerAgentId = `reviewer@${teamName}`
  const taskList = [
    {
      id: '1',
      subject: 'Research agent-team status parity',
      description: 'Teammate owns the active work item and reports live tool activity.',
      status: 'in_progress',
      owner: 'researcher',
      blocks: ['2'],
      blockedBy: [],
    },
    {
      id: '2',
      subject: 'Review owner and blocker rendering',
      description: 'Reviewer task stays blocked until the researcher completes the parity audit.',
      status: 'pending',
      owner: 'reviewer',
      blocks: [],
      blockedBy: ['1'],
    },
    {
      id: '3',
      subject: 'Document team status footer evidence',
      description: 'Completed task verifies done counts remain visible with team metadata.',
      status: 'completed',
      owner: 'team-lead',
      blocks: [],
      blockedBy: [],
    },
  ]
  const makeTeammateTask = (
    id: string,
    agentName: string,
    color: string,
    activityDescription: string,
  ) => ({
    id,
    type: 'in_process_teammate',
    status: 'running',
    description: `${agentName} teammate`,
    startTime: now - 92000,
    notified: false,
    completionStatusSentInAttachment: false,
    identity: {
      agentId: `${agentName}@${teamName}`,
      agentName,
      teamName,
      color,
      planModeRequired: false,
      parentSessionId: 'legacy-team-lead-session',
    },
    prompt: `Work on task list items owned by ${agentName}.`,
    awaitingPlanApproval: false,
    permissionMode: 'default',
    progress: {
      toolUseCount: 3,
      tokenCount: 4800,
      lastActivity: {
        toolName: 'Read',
        toolUseID: `${id}-read-1`,
        toolInput: { file_path: 'src/components/TaskListV2.tsx' },
        activityDescription,
      },
      recentActivities: [
        {
          toolName: 'Read',
          toolUseID: `${id}-read-1`,
          toolInput: { file_path: 'src/components/TaskListV2.tsx' },
          activityDescription,
        },
      ],
    },
    messages: [],
    inProgressToolUseIDs: new Set([`${id}-read-1`]),
    pendingUserMessages: [],
    spinnerVerb: 'auditing',
    pastTenseVerb: 'audited',
    isIdle: false,
    shutdownRequested: false,
    lastReportedToolCount: 2,
    lastReportedTokenCount: 4200,
  })
  const initialState = {
    ...getDefaultAppState(),
    toolPermissionContext,
    tasks: {
      'teammate-researcher': makeTeammateTask(
        'teammate-researcher',
        'researcher',
        'cyan',
        'reading TaskListV2 owner activity state',
      ),
      'teammate-reviewer': makeTeammateTask(
        'teammate-reviewer',
        'reviewer',
        'green',
        'checking blocker and teammate count display',
      ),
    },
    activeOverlays: new Set(),
    foregroundedTaskId: undefined,
    expandedView: 'tasks',
    teamContext: {
      teamName,
      teamFilePath: `D:/tmp/${teamName}/config.json`,
      leadAgentId,
      selfAgentId: leadAgentId,
      selfAgentName: 'team-lead',
      isLeader: true,
      selfAgentColor: 'purple',
      teammates: {
        [leadAgentId]: {
          name: 'team-lead',
          agentType: 'lead',
          color: 'purple',
          tmuxSessionName: 'legacy-team-lead',
          tmuxPaneId: '%0',
          cwd: context.legacySource,
          spawnedAt: now - 120000,
        },
        [researcherAgentId]: {
          name: 'researcher',
          agentType: 'researcher',
          color: 'cyan',
          tmuxSessionName: 'legacy-researcher',
          tmuxPaneId: '%1',
          cwd: context.legacySource,
          spawnedAt: now - 92000,
        },
        [reviewerAgentId]: {
          name: 'reviewer',
          agentType: 'reviewer',
          color: 'green',
          tmuxSessionName: 'legacy-reviewer',
          tmuxPaneId: '%2',
          cwd: context.legacySource,
          spawnedAt: now - 87000,
        },
      },
    },
  }

  const columns = Math.max(context.columns, 100)
  const node = (
    <AppStateProvider initialState={initialState}>
      <TerminalSizeContext.Provider value={{ columns, rows: 32 }}>
        <TaskListV2 tasks={taskList} isStandalone={true} />
        <TeamStatus teamsSelected={true} showHint={true} />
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
