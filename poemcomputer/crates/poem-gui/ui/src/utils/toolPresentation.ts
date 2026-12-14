import { translateCurrent } from "../i18n";
import { parseToolValue, toolValueRecords } from './toolValues';
import { normalizeDisplayPath } from './pathDisplay';
const toolActionKeys: Record<string, string> = {
  read: 'tool.action.Read',
  write: 'tool.action.Write',
  edit: 'tool.action.Edit',
  multiedit: 'tool.action.MultiEdit',
  applypatch: 'tool.action.ApplyPatch',
  notebookedit: 'tool.action.NotebookEdit',
  glob: 'tool.action.Glob',
  grep: 'tool.action.Grep',
  toolsearch: 'tool.action.ToolSearch',
  websearch: 'tool.action.WebSearch',
  webfetch: 'tool.action.WebFetch',
  shell: 'tool.action.Shell',
  bash: 'tool.action.Bash',
  powershell: 'tool.action.PowerShell',
  cmd: 'tool.action.cmd',
  repl: 'tool.action.REPL',
  executecode: 'tool.action.ExecuteCode',
  currenttime: 'tool.action.CurrentTime',
  sleep: 'tool.action.Sleep',
  todowrite: 'tool.action.TodoWrite',
  structuredoutput: 'tool.action.StructuredOutput',
  syntheticoutput: 'tool.action.SyntheticOutput',
  agent: 'tool.action.Agent',
  listagents: 'tool.action.ListAgents',
  waitagent: 'tool.action.WaitAgent',
  readagentevents: 'tool.action.ReadAgentEvents',
  readagentconversation: 'tool.action.ReadAgentConversation',
  listagentchannels: 'tool.action.ListAgentChannels',
  sendmessage: 'tool.action.SendMessage',
  sendusermessage: 'tool.action.SendUserMessage',
  taskcreate: 'tool.action.TaskCreate',
  taskget: 'tool.action.TaskGet',
  taskupdate: 'tool.action.TaskUpdate',
  tasklist: 'tool.action.TaskList',
  taskoutput: 'tool.action.TaskOutput',
  taskstop: 'tool.action.TaskStop',
  teamcreate: 'tool.action.TeamCreate',
  teamdelete: 'tool.action.TeamDelete',
  searchskills: 'tool.action.SearchSkills',
  searchplugins: 'tool.action.SearchPlugins',
  listconnectors: 'tool.action.ListConnectors',
  skill: 'tool.action.Skill',
  lsp: 'tool.action.LSP',
  config: 'tool.action.Config',
  echo: 'tool.action.Echo',
  mcpcall: 'tool.action.McpCall',
  mcpreadresource: 'tool.action.McpReadResource',
  readmcpresourcetool: 'tool.action.ReadMcpResourceTool',
  listmcpresourcestool: 'tool.action.ListMcpResourcesTool',
  mcpgetprompt: 'tool.action.McpGetPrompt',
  mcpauth: 'tool.action.McpAuth',
  croncreate: 'tool.action.CronCreate',
  crondelete: 'tool.action.CronDelete',
  cronlist: 'tool.action.CronList',
  schedulecron: 'tool.action.ScheduleCron',
  askuserquestion: 'tool.action.AskUserQuestion',
  enterplanmode: 'tool.action.EnterPlanMode',
  exitplanmode: 'tool.action.ExitPlanMode',
  enterworktree: 'tool.action.EnterWorktree',
  exitworktree: 'tool.action.ExitWorktree',
  imagegenerate: 'tool.action.ImageGenerate',
  goalupdate: 'tool.action.GoalUpdate',
  promptreference: 'tool.action.PromptReference',
  promptprotocol: 'tool.action.PromptProtocol',
  verifyplanexecution: 'tool.action.VerifyPlanExecution',
  suggestbackgroundpr: 'tool.action.SuggestBackgroundPR',
  remotetrigger: 'tool.action.RemoteTrigger',
};

/** Localize presentation only; canonical names still drive dispatch, result parsing and search. */
export function toolDisplayLabel(name: string): string {
  const normalized = name.trim().toLowerCase();
  const key = Object.prototype.hasOwnProperty.call(toolActionKeys, normalized) ? toolActionKeys[normalized] : undefined;
  return key ? translateCurrent(key) : name;
}

export interface ToolDetail { label: string; value: string; kind?: 'path' | 'command' }
const text = (value: unknown) => typeof value === 'string' && value.trim() ? value.trim() : undefined;
/** `plugin:computer-use:computer-use-host` 之类的 server 标识缩成可读的插件名。 */
function mcpServerLabel(server: string): string {
  const parts = server.split(':').filter(Boolean);
  return parts[0] === 'plugin' && parts.length >= 2 ? parts[1] : server;
}

/** McpCall 的显示名：`服务 / 工具`，输入缺失时返回 undefined 交给后续推断。 */
function mcpCallName(record: Record<string, unknown>): string | undefined {
  const tool = text(record.name);
  if (!tool) return undefined;
  const server = text(record.server);
  return server ? `${mcpServerLabel(server)} / ${tool}` : tool;
}

export function hasRecordedToolName(name?: string): boolean {
  const normalized = (name || '').trim().toLowerCase().replace(/[\s_-]+/g, '');
  return !['', 'unknown', 'unknowntool', 'permission', 'toolresult', 'toolresults', 'toolcall', 'toolnamenotrecorded', '工具结果', '工具调用', '未记录工具名称'].includes(normalized);
}

export function explicitToolName(name: string, input: unknown, result: unknown): string | undefined {
  const root = parseToolValue(input);
  const record = root && typeof root === 'object' && !Array.isArray(root) ? root as Record<string,unknown> : {};
  if (/^McpCall$/i.test(name)) {
    const mcp = mcpCallName(record);
    if (mcp) return mcp;
  }
  if (hasRecordedToolName(name)) return name;
  for (const value of [input,result].flatMap(item => toolValueRecords(item))) {
    for (const key of ['tool_name','toolName','tool']) {
      const candidate=text(value[key]); if (candidate && hasRecordedToolName(candidate)) return candidate;
    }
    const toolCall=value.toolCall ?? value.tool_call;
    if (toolCall && typeof toolCall==='object' && text((toolCall as Record<string,unknown>).name)) return String((toolCall as Record<string,unknown>).name);
  }
  for (const value of [result, input].flatMap(item => toolValueRecords(item))) {
    if (value.scope === 'native_durable_agent_channels' && Array.isArray(value.channels)) return 'ListAgentChannels';
    if (typeof value.filePath === 'string' && (value.originalFile === null || typeof value.originalFile === 'string')) {
      if (Array.isArray(value.edits)) return 'MultiEdit';
      if (typeof value.oldString === 'string' && typeof value.newString === 'string') return 'Edit';
      if (typeof value.content === 'string') return 'Write';
    }
  }
  for (const value of [input, result].flatMap(item => toolValueRecords(item, 6))) {
    if ((text(value.agentId) || text(value.agent_id)) &&
        (text(value.agentType) || text(value.agent_type) || text(value.status) || Array.isArray(value.content))) return 'Agent';
    if ((text(value.subagent_type) || text(value.subagentType)) && text(value.prompt)) return 'Agent';
  }
  return undefined;
}
/** Whitelist metadata: credentials and large script/file bodies never become heading badges. */
export function toolDetails(input: unknown, result?: unknown): ToolDetail[] {
  const records=toolValueRecords(input);
  const root=parseToolValue(input);
  if (root && typeof root==='object' && !Array.isArray(root)) {
    const args=(root as Record<string,unknown>).arguments;
    if (args && typeof args==='object' && !Array.isArray(args)) records.unshift(args as Record<string,unknown>);
  }
  const details:ToolDetail[]=[];
  const add=(label:string,keys:string[],kind?:ToolDetail['kind'],unit?:string)=>{
    for(const record of records) for(const key of keys) {
      const value=record[key];
      if(value===undefined || value===null || value==='') continue;
      if(typeof value!=='string' && typeof value!=='number' && typeof value!=='boolean') continue;
      const display=kind==='path' ? normalizeDisplayPath(String(value)) : String(value).replace(/\s+/g,' ').trim();
      details.push({label,value:display+(unit ? ` ${unit}`:''),kind}); return;
    }
  };
  add(translateCurrent("ui.text.928f87d4507b"),['command','cmd','shell_command'],'command');
  add(translateCurrent("ui.text.39932f24fe11"),['file_path','filePath','absolute_path','output_file','outputFile','file_name','filename'],'path');
  add(translateCurrent("ui.text.77e1ea5c5688"),['path','directory','project_path','board_path'],'path');
  add(translateCurrent("ui.text.3db7b06b5f6d"),['cwd','working_directory','workdir'],'path');
  add(translateCurrent("ui.text.a8ecb4b6dabe"),['url','uri']);
  add(translateCurrent("ui.text.e512cf016f96"),['timeout_ms','timeoutMs'],undefined, 'ms');
  if(!details.some(item=>item.label===translateCurrent("ui.text.e512cf016f96"))) add(translateCurrent("ui.text.e512cf016f96"),['timeout_seconds','timeoutSeconds','timeout_s'],undefined,translateCurrent("ui.text.9dcdc2b289b9"));
  if(!details.some(item=>item.label===translateCurrent("ui.text.e512cf016f96"))) add(translateCurrent("ui.text.e512cf016f96"),['timeout']);
  add(translateCurrent("ui.text.a8e5f1716600"),['expires_at','expiresAt','expiry','expiration','expiration_time','expirationTime']);
  add(translateCurrent("ui.text.9c2a28e8f98f"),['ttl','ttl_seconds','expires_in','expiresIn'],undefined,translateCurrent("ui.text.9dcdc2b289b9"));
  add(translateCurrent("ui.text.f905e85ff3b2"),['offset','start_line']);
  add(translateCurrent("ui.text.5e29d121dda0"),['limit','max_results','count']);
  add(translateCurrent("ui.text.66b3a20d3894"),['run_in_background','background']);
  if(!details.length) add(translateCurrent("ui.text.4262c45dc797"),['description','reason','query','pattern','glob']);
  if(!details.some(item=>item.kind==='path')) {
    for(const record of toolValueRecords(result)) {
      const value=text(record.file_path) ?? text(record.filePath) ?? text(record.output_file) ?? text(record.outputFile);
      if(value) {details.push({label:translateCurrent("ui.text.39932f24fe11"),value:normalizeDisplayPath(value),kind:'path'});break;}
    }
  }
  return details.filter((item,index)=>details.findIndex(other=>other.value===item.value && other.kind===item.kind)===index);
}
