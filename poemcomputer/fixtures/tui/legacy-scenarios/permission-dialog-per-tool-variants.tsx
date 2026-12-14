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

type LegacyTool = {
  name: string
  inputSchema?: { parse?: (input: unknown) => unknown }
  userFacingName: (input: unknown) => string
  isReadOnly: (input: unknown) => boolean
  renderToolUseMessage: (input: unknown, options: unknown) => React.ReactNode
  isMcp?: boolean
}

function makeAssistantMessage(toolUseID: string, toolName: string, input: unknown) {
  return {
    type: 'assistant',
    message: {
      id: `msg_${toolUseID}`,
      role: 'assistant',
      content: [
        {
          type: 'tool_use',
          id: toolUseID,
          name: toolName,
          input,
        },
      ],
      model: 'legacy-fixture',
      stop_reason: null,
      stop_sequence: null,
      usage: { input_tokens: 1, output_tokens: 1 },
    },
  }
}

function askPermission(toolName: string, ruleContent?: string, metadata?: Record<string, unknown>) {
  return {
    behavior: 'ask',
    message: `Poem needs permission to use ${toolName}.`,
    metadata,
    decisionReason: {
      type: 'rule',
      rule: {
        ruleValue: ruleContent ? { toolName, ruleContent } : { toolName },
        behavior: 'ask',
        source: 'projectSettings',
      },
    },
    suggestions: ruleContent
      ? [
          {
            type: 'addRules',
            rules: [{ toolName, ruleContent }],
            behavior: 'allow',
            destination: 'projectSettings',
          },
        ]
      : [],
  }
}

function makeToolUseConfirm(
  tool: LegacyTool,
  input: Record<string, unknown>,
  label: string,
  metadata?: Record<string, unknown>,
) {
  const parsedInput = typeof tool.inputSchema?.parse === 'function' ? tool.inputSchema.parse(input) : input
  const toolUseID = `toolu_${label}`
  return {
    assistantMessage: makeAssistantMessage(toolUseID, tool.name, parsedInput),
    tool,
    description: `${label} permission fixture`,
    input: parsedInput,
    toolUseContext: undefined,
    toolUseID,
    permissionResult: askPermission(tool.name, label, metadata),
    permissionPromptStartTimeMs: 1_775_000_000_000,
    classifierCheckInProgress: false,
    classifierAutoApproved: false,
    classifierMatchedRule: undefined,
    workerBadge: { label: 'migration' },
    onUserInteraction: () => {},
    onAbort: () => {},
    onDismissCheckmark: () => {},
    onAllow: () => {},
    onReject: () => {},
    recheckPermission: () => Promise.resolve(),
  }
}

function makeMcpTool(): LegacyTool {
  return {
    name: 'mcp__jira__create_issue',
    isMcp: true,
    userFacingName: () => 'Create issue (MCP)',
    isReadOnly: () => false,
    renderToolUseMessage: input =>
      React.createElement(
        React.Fragment,
        null,
        `project=${String((input as { project?: unknown }).project)}, summary=${String(
          (input as { summary?: unknown }).summary,
        )}`,
      ),
  }
}

export async function renderLegacyTuiScenario(context: LegacyScenarioContext) {
  if (context.scenario !== 'permission_dialog.per_tool_variants') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'PermissionDialog') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.per_tool_variant_fixtures') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  process.env.POEM_CODE_NO_FLICKER = '1'
  process.env.POEM_CODE_DISABLE_FILE_CHECKPOINTING = '1'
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
    permissionRequestModule,
    appStateModule,
    terminalSizeModule,
    keybindingModule,
    inkModule,
    bashToolModule,
    powerShellToolModule,
    fileEditToolModule,
    fileReadToolModule,
    webFetchToolModule,
    skillToolModule,
  ] = await Promise.all([
    import(pathToFileURL(context.legacySource).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'state', 'AppState.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink', 'components', 'TerminalSizeContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'keybindings', 'KeybindingContext.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'ink.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'tools', 'BashTool', 'BashTool.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'tools', 'PowerShellTool', 'PowerShellTool.tsx')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'tools', 'FileEditTool', 'FileEditTool.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'tools', 'FileReadTool', 'FileReadTool.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'tools', 'WebFetchTool', 'WebFetchTool.ts')).href),
    import(pathToFileURL(path.join(legacySrcRoot, 'tools', 'SkillTool', 'SkillTool.ts')).href),
  ])

  const PermissionRequest = permissionRequestModule.PermissionRequest
  const { AppStateProvider, getDefaultAppState } = appStateModule
  const { TerminalSizeContext } = terminalSizeModule
  const { KeybindingProvider } = keybindingModule
  const { Box, Text } = inkModule
  const { BashTool } = bashToolModule
  const { PowerShellTool } = powerShellToolModule
  const { FileEditTool } = fileEditToolModule
  const { FileReadTool } = fileReadToolModule
  const { WebFetchTool } = webFetchToolModule
  const { SkillTool } = skillToolModule

  for (const [name, value] of Object.entries({
    PermissionRequest,
    AppStateProvider,
    getDefaultAppState,
    KeybindingProvider,
    Box,
    Text,
    BashTool,
    PowerShellTool,
    FileEditTool,
    FileReadTool,
    WebFetchTool,
    SkillTool,
  })) {
    if (typeof value !== 'function' && typeof value !== 'object') {
      throw new Error(`legacy_permission_dialog_per_tool_variants_missing_export:${name}`)
    }
  }
  if (!TerminalSizeContext?.Provider) {
    throw new Error('legacy_terminal_size_context_missing')
  }

  const initialState = {
    ...getDefaultAppState(),
    verbose: true,
    mcp: {
      clients: [{ name: 'jira', type: 'connected', tools: [{ name: 'create_issue' }] }],
      tools: [makeMcpTool()],
      commands: [
        {
          type: 'prompt',
          name: 'release-checklist',
          description: 'Prepare the release checklist',
          loadedFrom: 'mcp',
        },
      ],
      resources: {},
      pluginReconnectKey: 0,
    },
  }

  const toolUseContext = {
    abortController: new AbortController(),
    readFileTimestamps: {},
    options: {
      debug: true,
      theme: 'dark',
      mcpClients: initialState.mcp.clients,
      dynamicMcpConfig: {},
      commands: initialState.mcp.commands,
      tools: initialState.mcp.tools,
      ideInstallationStatus: null,
      mainLoopModel: 'sonnet',
    },
    messages: [
      {
        type: 'user',
        message: { role: 'user', content: [{ type: 'text', text: 'Exercise permission dialog variants.' }] },
      },
    ],
    getAppState: () => initialState,
    setResponseLength: () => {},
    setForkConductor: () => {},
  }

  const variants = [
    {
      label: 'Bash',
      confirm: makeToolUseConfirm(
        BashTool,
        { command: 'npm test -- --watch=false', description: 'Run the focused test suite' },
        'bash',
      ),
    },
    {
      label: 'PowerShell',
      confirm: makeToolUseConfirm(
        PowerShellTool,
        { command: 'Get-ChildItem -Force .\\src', description: 'Inspect source directory' },
        'powershell',
      ),
    },
    {
      label: 'Edit',
      confirm: makeToolUseConfirm(
        FileEditTool,
        {
          file_path: 'D:/Desktop/PoemAI/poemcli/rust/src/main.rs',
          old_string: 'println!("old");',
          new_string: 'println!("new");',
          replace_all: false,
        },
        'edit',
      ),
    },
    {
      label: 'Read',
      confirm: makeToolUseConfirm(
        FileReadTool,
        { file_path: 'D:/Desktop/PoemAI/PoemAI/package.json', offset: 1, limit: 20 },
        'read',
      ),
    },
    {
      label: 'WebFetch',
      confirm: makeToolUseConfirm(
        WebFetchTool,
        { url: 'https://docs.poemai.example/cli/permissions', prompt: 'Summarize permission rules.' },
        'webfetch',
      ),
    },
    {
      label: 'Skill',
      confirm: makeToolUseConfirm(
        SkillTool,
        { skill: 'release-checklist', args: 'run-preflight' },
        'skill',
        {
          command: {
            type: 'prompt',
            name: 'release-checklist',
            description: 'Prepare the release checklist',
            loadedFrom: 'mcp',
          },
        },
      ),
    },
    {
      label: 'MCP',
      confirm: makeToolUseConfirm(
        makeMcpTool(),
        { project: 'POEM', summary: 'Audit migration parity', priority: 'high' },
        'mcp',
      ),
    },
  ]

  const node = React.createElement(
    AppStateProvider,
    { initialState },
    React.createElement(
      TerminalSizeContext.Provider,
      { value: { columns: Math.max(context.columns, 124), rows: 70 } },
      React.createElement(
        KeybindingProvider,
        {
          bindings: [],
          pendingChordRef: { current: null },
          pendingChord: null,
          setPendingChord: () => {},
          activeContexts: new Set(['Confirmation']),
          registerActiveContext: () => {},
          unregisterActiveContext: () => {},
          handlerRegistryRef: { current: new Map() },
        },
        React.createElement(
          Box,
          { flexDirection: 'column', gap: 1 },
          ...variants.map(variant =>
            React.createElement(
              Box,
              { key: variant.label, flexDirection: 'column' },
              React.createElement(Text, { bold: true }, variant.label),
              React.createElement(PermissionRequest, {
                toolUseConfirm: {
                  ...variant.confirm,
                  toolUseContext,
                },
                toolUseContext,
                onDone: () => {},
                onReject: () => {},
                verbose: true,
                workerBadge: { label: 'migration' },
              }),
            ),
          ),
        ),
      ),
    ),
  )

  return {
    node,
    columns: Math.max(context.columns, 124),
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario
