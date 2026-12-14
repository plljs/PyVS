export type ToolCardKind = 'file' | 'search' | 'terminal' | 'web' | 'discovery' | 'task' | 'agent'
  | 'channels' | 'events' | 'conversation' | 'message' | 'clock' | 'wait' | 'schedule' | 'notebook'
  | 'code' | 'resource' | 'document' | 'settings' | 'question' | 'media' | 'output' | 'extension';

const families: Partial<Record<ToolCardKind, string[]>> = {
  file: ['Read', 'Write', 'Edit', 'MultiEdit', 'ApplyPatch'], search: ['Glob', 'Grep'],
  terminal: ['Shell', 'Bash', 'PowerShell', 'cmd', 'REPL', 'ExecuteCode'],
  web: ['WebSearch', 'WebFetch'], discovery: ['ToolSearch', 'SearchSkills', 'SearchPlugins', 'ListConnectors'],
  task: ['TaskCreate', 'TaskGet', 'TaskUpdate', 'TaskList', 'TaskOutput', 'TaskStop', 'TodoWrite', 'GoalUpdate', 'VerifyPlanExecution'],
  agent: ['Agent', 'ListAgents', 'WaitAgent', 'TeamCreate', 'TeamDelete'], channels: ['ListAgentChannels'],
  events: ['ReadAgentEvents', 'WaitAgentMessage'], conversation: ['ReadAgentConversation'],
  message: ['SendMessage', 'SendUserMessage', 'Brief'], clock: ['CurrentTime'], wait: ['Sleep'],
  schedule: ['CronCreate', 'CronDelete', 'CronList', 'ScheduleCron'], notebook: ['NotebookEdit'], code: ['LSP'],
  resource: ['McpCall', 'McpReadResource', 'ReadMcpResourceTool', 'ListMcpResourcesTool', 'McpGetPrompt', 'McpAuth'],
  document: ['Skill', 'PromptReference', 'PromptProtocol'],
  settings: ['Config', 'EnterPlanMode', 'ExitPlanMode', 'EnterWorktree', 'ExitWorktree', 'RemoteTrigger', 'SuggestBackgroundPR'],
  question: ['AskUserQuestion'], media: ['ImageGenerate'], output: ['StructuredOutput', 'SyntheticOutput', 'Echo'],
};
const kinds = new Map(Object.entries(families).flatMap(([kind, names]) => names!.map(name => [name.toLowerCase(), kind as ToolCardKind] as const)));
export const customizedToolNames = [...kinds.keys()];
export function toolCardKind(name: string): ToolCardKind { return kinds.get(name.trim().toLowerCase()) ?? 'extension'; }
