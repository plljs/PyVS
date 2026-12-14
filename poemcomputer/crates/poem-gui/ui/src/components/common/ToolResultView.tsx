import { translateCurrent, localizedLabels, useI18n as useLocaleRefresh } from "../../i18n";
import { useState } from 'react';
import { globFileList, parseToolValue, readFileResult, shellExecutionResult, structuredToolResult } from '../../utils/toolValues';
import { normalizeDisplayPath } from '../../utils/pathDisplay';
import { StructuredToolValue } from './StructuredToolValue';
import { inferCodeLanguage } from './CodeBlock';
import { ToolCodeBlock as CodeBlock, formatToolCode } from './ToolCodeBlock';
import { ResourceLink } from './ResourceLink';
import { EditDiffCard } from '../conversation/EditDiffCard';
import { editPreview } from '../../utils/editPreview';
import { toolDisplayLabel } from '../../utils/toolPresentation';

type RecordValue = Record<string, unknown>;
const record = (value: unknown): value is RecordValue => !!value && typeof value === 'object' && !Array.isArray(value);
const text = (value: unknown) => typeof value === 'string' ? value : '';
const groups: Record<string, string[]> = {
  read: ['Read'], edit: ['Write','Edit','MultiEdit'], search: ['Grep','Glob'], lsp: ['LSP'], discovery: ['ToolSearch'],
  shell: ['Bash','PowerShell','Shell','REPL','ExecuteCode'], web: ['WebSearch','WebFetch'],
  task: ['Agent','TaskCreate','TaskGet','TaskUpdate','TaskList','TaskOutput','TaskStop','TodoWrite'],
  mcp: ['McpCall','ReadMcpResourceTool','ListMcpResourcesTool','McpAuth'],
  media: ['ImageGenerate'], notebook: ['NotebookEdit'], schedule: ['CronCreate','CronDelete','CronList','ScheduleCron'],
  state: ['Echo','Skill','Config','GoalUpdate','EnterPlanMode','ExitPlanMode','EnterWorktree','ExitWorktree','SendMessage','TeamCreate','TeamDelete','CronCreate','CronDelete','CronList','ScheduleCron','AskUserQuestion','SendUserMessage','StructuredOutput','SyntheticOutput','Sleep','SuggestBackgroundPR','VerifyPlanExecution','Tungsten','RemoteTrigger'],
};
export function toolResultKind(name: string, value: unknown): string {
  const normalized = name.toLowerCase().replace(/[ _-]/g,'');
  for (const [kind,names] of Object.entries(groups)) if (names.some(item=>item.toLowerCase()===normalized)) return kind;
  if(record(value)) {
    if('results' in value && Array.isArray(value.results) && value.results.some(item=>record(item)&&Array.isArray(item.content)))return 'mcp';
    if(value.type==='image'||value.type==='image_url'||'b64_json' in value)return 'media';
    if('stdout' in value || 'stderr' in value) return 'shell';
    if('structuredContent' in value || (Array.isArray(value.content) && value.content.some(item=>record(item)&&'type' in item))) return 'mcp';
    if('structuredPatch' in value) return 'edit';
    if('filenames' in value || 'matches' in value) return 'search';
    if(record(value.file) && 'content' in value.file) return 'read';
  }
  return 'json';
}
export function ToolResultView({toolName,value}:{toolName:string;value:unknown}) {
  useLocaleRefresh();
  const [allFields,setAllFields]=useState(false);
  const conversation = toolName.trim().toLowerCase() === 'readagentconversation'
    ? structuredToolResult(value, ['scope']) : null;
  if (conversation?.scope === 'native_scoped_agent_conversation' && Array.isArray(conversation.entries)) {
    return <div className="tool-result-view" data-result-kind="agent-conversation"><AgentConversationResult value={conversation}/></div>;
  }
  if (toolName.trim().toLowerCase() === 'glob') {
    const files = globFileList(value);
    if (files !== null) return <div className="tool-result-view" data-result-kind="glob">
      {files.length ? <JsonList values={files} render={item => <PathLink path={String(item)}/>} /> : <span className="tool-result-muted">{translateCurrent("ui.text.88df465fd1bc")}</span>}
    </div>;
  }
  const specialized = toolName.trim().toLowerCase() === 'grep' ? structuredToolResult(value, ['mode', 'filenames', 'matches', 'numMatches', 'numLines'])
    : toolName.trim().toLowerCase() === 'lsp' ? structuredToolResult(value, ['operation', 'resultCount', 'fileCount']) : null;
  const parsed = specialized ?? (toolName.trim().toLowerCase() === 'read' ? readFileResult(value) ?? parseToolValue(value)
    : toolResultKind(toolName, null) === 'shell' ? shellExecutionResult(value) ?? parseToolValue(value) : parseToolValue(value));
  if(parsed===null||parsed===undefined||parsed==='')return <div className="tool-result-view" data-result-kind="json"><JsonValue value={parsed}/></div>;
  const kind = toolResultKind(toolName,parsed);
  const object = record(parsed) ? parsed : {};
  return <div className="tool-result-view" data-result-kind={kind}>
    {kind==='read' ? <ReadResult value={object} original={parsed}/> :
     kind==='edit' ? <EditResult value={object} original={parsed}/> :
     kind==='web' ? <WebResult value={parsed}/> : kind==='search' ? <SearchResult value={object} original={parsed}/> :
     kind==='lsp' ? <LspResult value={parsed}/> : kind==='discovery' ? <SemanticValue value={parsed}/> :
     kind==='notebook' ? <NotebookResult value={object}/> : kind==='schedule' ? <SemanticValue value={parsed}/>  :
     kind==='shell' ? <ShellResult value={object} original={parsed}/> :
     kind==='mcp' ? <McpResult value={object} original={parsed}/> :
     kind==='task' ? <TaskResult value={object} original={parsed}/> : kind==='media' ? <StructuredToolValue value={parsed} compact/> : kind==='state' ? <SemanticValue value={parsed}/> : <ResultCode value={parsed}/>}
    {kind!=='json' && kind!=='state' && kind!=='read' && kind!=='shell' && kind!=='search' && kind!=='lsp' && typeof parsed==='object' && parsed!==null && <details className="tool-result-fields" onToggle={event=>setAllFields(event.currentTarget.open)}><summary>{translateCurrent("ui.text.1c8038202a6f")}</summary>{allFields&&<JsonValue value={parsed}/>}</details>}
  </div>;
}
function PathLink({path}:{path:string}) {
  useLocaleRefresh();return <ResourceLink href={path}>{normalizeDisplayPath(path)}</ResourceLink>;}
function ReadResult({value,original}:{value:RecordValue;original:unknown}) {
  useLocaleRefresh();
  const file=record(value.file)?value.file:value;
  if(Array.isArray(file.cells)) return <NotebookResult value={file}/>;
  if(value.type==='image'||value.type==='image_url')return <StructuredToolValue value={original} compact/>;
  if(typeof file.content!=='string') return <SemanticValue value={original}/>;
  const path=text(file.filePath)||text(file.file_path)||text(file.path);
  return <><div className="tool-result-summary">{path&&<PathLink path={path}/>} {file.startLine!==undefined&&<span>{translateCurrent("ui.text.42d42701cb04")} {String(file.startLine)}</span>} {file.numLines!==undefined&&<span>{translateCurrent("ui.text.534cb3fa8fbf")} {String(file.numLines)}  {translateCurrent("ui.text.4cc7b00050cb")}</span>} {file.totalLines!==undefined&&<span>{translateCurrent("ui.text.76e547a8fa54")} {String(file.totalLines)}  {translateCurrent("ui.text.4cc7b00050cb")}</span>}</div>
    <CodeBlock code={file.content} language={inferCodeLanguage(file.content,path)} title={path.replace(/\\/g,'/').split('/').pop()} startLine={typeof file.startLine === 'number' ? file.startLine : 1} compact/></>;
}
function AgentConversationResult({value}:{value:RecordValue}) {
  useLocaleRefresh();
  const entries = value.entries as unknown[];
  const names = new Map<string, string>();
  const inputs = new Map<string, unknown>();
  for (const item of entries) if (record(item) && typeof item.tool_use_id === 'string') {
    if (typeof item.tool_name === 'string') names.set(item.tool_use_id, item.tool_name);
    if (item.kind === 'tool_use' && item.truncated !== true && !item.offset_chars) inputs.set(item.tool_use_id, item.text);
  }
  const kindLabel = (kind: unknown) => kind === 'tool_use' ? translateCurrent('ui.text.0f78e5c48e51')
    : kind === 'tool_result' ? translateCurrent('ui.text.e04bd1b72f4b') : String(kind ?? 'text');
  return <div className="agent-conversation-result">
    <div className="tool-result-summary">{['agent_id','status','total_entries'].filter(key => key in value).map(key => <span key={key}>{key}: {String(value[key])}</span>)}</div>
    <JsonList values={entries} render={item => {
      if (!record(item)) return <ResultCode value={item}/>;
      const name = text(item.tool_name) || names.get(text(item.tool_use_id));
      const partial = item.truncated === true || (typeof item.offset_chars === 'number' && item.offset_chars > 0);
      const formatted = partial ? { code: text(item.text), language: 'text' } : formatToolCode(item.text);
      const preview = !partial && item.kind === 'tool_result' && item.is_error === false && name
        ? editPreview(name, inputs.get(text(item.tool_use_id)), item.text) : null;
      return <section className="agent-conversation-entry" data-entry-index={typeof item.entry_index === 'number' ? item.entry_index : undefined} data-error={item.is_error === true}>
        <div className="agent-conversation-entry-heading"><span>{typeof item.entry_index === 'number' ? `#${item.entry_index}` : ''}</span><span>{text(item.role)}</span>{name && <strong title={name}>{toolDisplayLabel(name)}</strong>}<span>{kindLabel(item.kind)}</span>{item.is_error === true && <span>{translateCurrent('ui.text.28384d7afd2e')}</span>}</div>
        {partial && <p className="tool-entry-partial">{translateCurrent('tool.partialEntry', { offset: typeof item.offset_chars === 'number' ? item.offset_chars : 0, total: typeof item.total_chars === 'number' ? item.total_chars : '?' })}</p>}
        {preview ? <EditDiffCard preview={preview} toolName={name!}/> : <CodeBlock code={formatted.code} language={formatted.language} title={name ? `${toolDisplayLabel(name)} · ${kindLabel(item.kind)}` : undefined}/>}
      </section>;
    }}/>
    {!entries.length && <p className="tool-result-muted">{translateCurrent('tool.noConversationEntries')}</p>}
    {value.has_more === true && <p className="tool-result-muted">{translateCurrent('tool.moreConversationEntries', { cursor: String(value.next_cursor ?? ''), offset: String(value.next_offset_chars ?? 0) })}</p>}
    <RawToolCode value={value}/>
  </div>;
}
function RawToolCode({value}:{value:unknown}) {
  const [open,setOpen] = useState(false);
  return <details className="tool-result-fields" onToggle={event => setOpen(event.currentTarget.open)}><summary>{translateCurrent('tool.showRawResult')}</summary>{open && <ResultCode value={value}/>}</details>;
}
function EditResult({value,original}:{value:RecordValue;original:unknown}) {
  useLocaleRefresh();
  const patch=Array.isArray(value.structuredPatch)?value.structuredPatch:[];
  if(Array.isArray(value.edits))return <JsonList values={value.edits} render={item=><EditResult value={record(item)?{filePath:value.filePath,...item}:{}} original={item}/>}/>;
  const lines=patch.flatMap(item=>record(item)&&Array.isArray(item.lines)?item.lines.map(String):[]);
  const path=text(value.filePath)||text(value.file_path)||text(value.path);
  const before=text(value.oldString)||text(value.old_string); const after=text(value.newString)||text(value.new_string);
  return <><div className="tool-result-summary">{path&&<PathLink path={path}/>} {value.type!==undefined&&<span>{String(value.type)}</span>}
    {lines.length>0&&<><span className="tool-result-added">+{lines.filter(line=>line.startsWith('+')).length}</span><span className="tool-result-removed">−{lines.filter(line=>line.startsWith('-')).length}</span></>}</div>
    {lines.length?<CodeBlock code={patch.filter(record).map(item=>`@@ -${item.oldStart ?? 0},${item.oldLines ?? 0} +${item.newStart ?? 0},${item.newLines ?? 0} @@\n${Array.isArray(item.lines)?item.lines.join('\n'):''}`).join('\n')} language="diff" compact/>:before||after?<><div className="tool-detail-label">{translateCurrent("ui.text.1dedf4a92ad5")}</div><CodeBlock code={before} compact/><div className="tool-detail-label">{translateCurrent("ui.text.8d6d51f14a6e")}</div><CodeBlock code={after} compact/></>:<StructuredToolValue value={original} compact/>}</>;
}
function SearchResult({value,original}:{value:RecordValue;original:unknown}) {
  useLocaleRefresh();
  const filenames=Array.isArray(value.filenames)?value.filenames:Array.isArray(value.files)?value.files:[];
  const rows=Array.isArray(value.matches)?value.matches:Array.isArray(value.results)?value.results:[];
  return <><div className="tool-result-summary">{['mode','numFiles','numLines','numMatches','appliedOffset','appliedLimit','truncated'].filter(key=>key in value).map(key=><span key={key}>{key}: {String(value[key])}</span>)}</div>
    {filenames.length>0&&<JsonList values={filenames} render={item=>typeof item==='string'?<PathLink path={item}/>:<JsonValue value={item}/>}/>}
    {rows.length>0&&<JsonList values={rows} render={item=>record(item)?<div>{typeof item.url==='string'&&<ResourceLink href={item.url}>{text(item.title)||item.url}</ResourceLink>}{typeof item.path==='string'&&<PathLink path={item.path}/>}<ResultCode value={item}/></div>:<ResultCode value={item}/>}/>}
    {typeof value.content==='string'&&<ResultCode value={value.content} hint={value.content.match(/^(.+?):\d+[:-]/m)?.[1]}/>}
    {!filenames.length&&!rows.length&&typeof value.content!=='string'&&<ResultCode value={original}/>}</>;
}
function ShellResult({value,original}:{value:RecordValue;original:unknown}) {
  useLocaleRefresh();
  if(!('stdout' in value)&&!('stderr' in value)) return <CodeBlock code={typeof original === 'string' ? original : JSON.stringify(original, null, 2) ?? ''} language={typeof original === 'string' ? inferCodeLanguage(original) : 'json'} compact/>;
  const exitCode = value.exitCode ?? value.exit_code;
  return <>
    {(exitCode !== undefined && exitCode !== 0) && <div className="tool-result-removed">{translateCurrent("ui.text.69a0b162dfb1")} {String(exitCode)}</div>}
    {value.interrupted === true && <div className="tool-result-removed">{translateCurrent("ui.text.3cd1e27e45c8")}</div>}
    {value.timed_out === true && <div className="tool-result-removed">{translateCurrent("ui.text.01e46bb97093")}</div>}
    {['stdout','stderr'].filter(key=>typeof value[key]==='string'&&value[key]!=='').map(key=>{
      const raw = text(value[key]);
      let code = raw;
      let language = inferCodeLanguage(raw);
      try { code = JSON.stringify(JSON.parse(raw.trim()), null, 2); language = 'json'; } catch { /* Preserve non-JSON command output exactly. */ }
      return <div key={key}><div className="tool-detail-label">{key === 'stdout' ? translateCurrent("ui.text.fb04addb4c26") : translateCurrent("ui.text.c7a2084a61c2")}</div><CodeBlock code={code} language={language} compact/></div>;
    })}
    {value.stdout===''&&value.stderr===''&&<span className="tool-result-muted">{translateCurrent("ui.text.ec473447ad97")}</span>}
    {['outputFilePath','persistedOutputPath'].filter(key=>typeof value[key]==='string').map(key=><div key={key}><PathLink path={text(value[key])}/></div>)}
  </>;
}
function McpResult({value,original}:{value:RecordValue;original:unknown}) {
  useLocaleRefresh();
  if(Array.isArray(value.results))return <JsonList values={value.results} render={item=><McpResult value={record(item)?item:{}} original={item}/>}/>;
  if(!Array.isArray(value.content)&&!('structuredContent' in value))return <SemanticValue value={original}/>;
  return <>{value.isError===true&&<div className="tool-result-removed">{translateCurrent("ui.text.7033f275b172")}</div>}
    {'structuredContent' in value&&<JsonValue value={value.structuredContent}/>}
    {Array.isArray(value.content)&&<JsonList values={value.content} render={item=>record(item)&&item.type==='text'?<SemanticValue value={parseToolValue(item.text)}/>:record(item)&&item.type==='resource'?<SemanticValue value={item.resource}/>:record(item)&&item.type==='resource_link'?<SemanticValue value={item}/>:<StructuredToolValue value={item} compact/>}/>}</>;
}
function TaskResult({value,original}:{value:RecordValue;original:unknown}) {
  useLocaleRefresh();
  const task=record(value.task)?value.task:value;
  const rows=Array.isArray(value.tasks)?value.tasks:Array.isArray(original)?original:undefined;
  if(rows)return <JsonList values={rows} render={item=><TaskResult value={record(item)?item:{}} original={item}/>}/>;
  if(Array.isArray(value.todos)||value.status==='async_launched')return <StructuredToolValue value={original} compact/>;
  return <><div className="tool-result-summary">{['id','taskId','task_id','agentId','status','retrieval_status','owner'].filter(key=>key in task).map(key=><span key={key}>{key}: {String(task[key])}</span>)}</div>
    {['subject','description','content','output','error'].filter(key=>typeof task[key]==='string').map(key=><div key={key}><div className="tool-detail-label">{key}</div><CodeBlock code={text(task[key])} compact/></div>)}
    <JsonValue value={original}/></>;
}

const RESULT_LABELS: Record<string,string> = localizedLabels({
 success:"ui.text.053461ce86d2", error:"ui.text.0bc1fb72ae1b", message:"ui.text.4262c45dc797", status:"ui.text.6320b4a8722a", operation:"ui.text.ed31fbb483ee", result:"ui.text.bb7ef73495dd",
 setting:"ui.text.44bc7ccc3677", value:"ui.text.cda1d55c5231", newValue:"ui.text.f1f1b44c5224", line:"ui.text.4cc7b00050cb", character:"ui.text.c06d21404eee", resultCount:"ui.text.fe884dfbf205", fileCount:"ui.text.deb55744ac91", commandName:"ui.text.99aea2f9131a", allowedTools:"ui.text.0c6c2b628b93", model:"ui.text.c98e118e0a43",
 query:"ui.text.bcd6771e08ec", title:"ui.text.c3405f8c7d9d", url:"ui.text.a8ecb4b6dabe", uri:"ui.text.5684b0d2cb6a", snippet:"ui.text.21c04b2eeeb4", description:"ui.text.dc2ba467fc7a",
 id:"ui.text.fc14772145c2", humanSchedule:"ui.text.45e03e436ed0", recurring:"ui.text.9b5a9efc309f", durable:"ui.text.57882f3d1ad1", prompt:"ui.text.2b7e32bffda6",
 expiresAt:"ui.text.9ca4b75d0326", nextRunAt:"ui.text.b8e094966dc0", jobs:"ui.text.3c39e9bde120", answers:"ui.text.60f035b81dd3",
 matches:"ui.text.58a85f3173fa", pending_mcp_servers:"ui.text.be9ce90ad5ce", resources:"ui.text.daa6d02a55bc", tools:"ui.text.5ca6730d4415",
 behavior:"ui.text.e1b10e4b4ac1", permission:"ui.text.3930c4e121a8", connected:"ui.text.5be0323e8adc", authenticated:"ui.text.9a64637bdc15",
 serverName:"ui.text.2388cbc6a486", filePath:"ui.text.39932f24fe11", file_path:"ui.text.39932f24fe11", path:"ui.text.77e1ea5c5688", notebook_path:"ui.text.155c2f5d0a3b",
 cell_id:"ui.text.ecbbb8b830c6", cell_type:"ui.text.f82e1bef6210", edit_mode:"ui.text.9bb2e2c45565", language:"ui.text.9f6fee1aba17",
 execution_count:"ui.text.601fca74a086", outputs:"ui.text.d144838a957a", content:"ui.text.7a688306423b", text:"ui.text.dd81861811e5",
});
/** Semantic fallback retains every field and turns resource addresses into actionable links. */
function SemanticValue({value,depth=0}:{value:unknown;depth?:number}) {
  useLocaleRefresh();
 if(depth>5)return <JsonValue value={value}/>;
 if(Array.isArray(value))return value.length?<JsonList values={value} render={item=><SemanticValue value={item} depth={depth+1}/>}/>:<code>[]</code>;
 if(!record(value))return <JsonValue value={value}/>;
 if(value.type==='image'||value.type==='image_url'||'b64_json' in value)return <StructuredToolValue value={value} compact/>;
 if(typeof value.image_data==='string')return <StructuredToolValue value={{type:'image',source:{data:value.image_data,media_type:value.media_type||'image/png'}}} compact/>;
 if(Object.keys(value).length===0)return <code>{'{}'}</code>;
 return <div className="tool-result-list">{Object.entries(value).map(([key,item])=><div className="tool-json-field" key={key}><span className="tool-json-key">{RESULT_LABELS[key]||key}</span><div>
 {typeof item==='string'&&item!==''&&/^(url|uri|filePath|file_path|path|notebook_path|outputFile|outputFilePath)$/.test(key)?<PathLink path={item}/>:<SemanticValue value={item} depth={depth+1}/>}
 </div></div>)}</div>;
}
function WebResult({value}:{value:unknown}) {
  useLocaleRefresh();
 if(!record(value))return <ResultCode value={value}/>;
 const rows=Array.isArray(value.results)?value.results:undefined;
 return <>{value.query!==undefined&&<div className="tool-result-summary">{translateCurrent("ui.text.7ded4bacb2a6")}<JsonValue value={value.query}/></div>}
 {rows?<JsonList values={rows} render={item=>record(item)&&Array.isArray(item.content)?<SemanticValue value={item.content}/>:<SemanticValue value={item}/>}/>:<SemanticValue value={value}/>}
 {rows&&rows.length===0&&<span className="tool-result-muted">{translateCurrent("ui.text.4e9015233753")}</span>}</>;
}
function ResultCode({value,hint}:{value:unknown;hint?:string}) {
  let {code,language} = formatToolCode(value);
  if (hint && language !== 'json') language = inferCodeLanguage(code, hint);
  if (record(value) && typeof value.value === 'string' && (typeof value.language === 'string' || value.kind === 'markdown' || value.kind === 'plaintext')) {
    code = value.value;
    language = value.kind === 'markdown' ? 'markdown' : value.kind === 'plaintext' ? 'text' : inferCodeLanguage(code, text(value.language));
  }
  return <CodeBlock code={code} language={language} compact/>;
}
function LspResult({value}:{value:unknown}) {
  useLocaleRefresh();
 if(!record(value))return <SemanticValue value={value}/>;
 return <>{value.operation!==undefined&&<div className="tool-result-summary">{translateCurrent("ui.text.120320c97e0d")} {String(value.operation)}</div>}
 <div className="tool-result-summary">{typeof value.filePath==='string'&&<PathLink path={value.filePath}/>} {['line','character','resultCount','fileCount'].filter(key=>key in value).map(key=><span key={key}>{RESULT_LABELS[key]}：{String(value[key])}</span>)}</div>
 <ResultCode value={value.result!==undefined?value.result:value}/></>;
}
function NotebookResult({value}:{value:RecordValue}) {
  useLocaleRefresh();
 return <><div className="tool-result-summary">{[value.filePath,value.notebook_path].filter(item=>typeof item==='string').map((item,index)=><PathLink key={index} path={String(item)}/>)}
 {['cell_id','cell_type','edit_mode','language'].filter(key=>key in value).map(key=><span key={key}>{RESULT_LABELS[key]}：{String(value[key])}</span>)}</div>
 {typeof value.new_source==='string'&&<CodeBlock code={value.new_source} language={text(value.language)||'text'} compact/>}
 {Array.isArray(value.cells)&&<JsonList values={value.cells} render={item=>record(item)?<div><div className="tool-detail-label">{text(item.cell_id)||text(item.id)} · {text(item.cellType)||text(item.cell_type)}</div><CodeBlock code={Array.isArray(item.source)?item.source.join(''):text(item.source)} language={text(item.language)||'text'} compact/>{item.outputs!==undefined&&<SemanticValue value={item.outputs}/>}</div>:<SemanticValue value={item}/>}/>}
 {value.error!==undefined&&value.error!==''&&<SemanticValue value={{error:value.error}}/>}
 </>;
}

function JsonList({values,render}:{values:unknown[];render:(value:unknown)=>React.ReactNode}) {
  useLocaleRefresh();
  const [limit,setLimit]=useState(50);
  return <div className="tool-result-list">{values.slice(0,limit).map((item,index)=><div key={index}>{render(item)}</div>)}{limit<values.length&&<button type="button" onClick={()=>setLimit(limit+50)}>{translateCurrent("ui.text.b72a9d7e13e3")} {limit}/{values.length}</button>}</div>;
}
/** Every JSON field is accessible, including null/empty/false; branches mount lazily. */
export function JsonValue({value,depth=0}:{value:unknown;depth?:number}) {
  useLocaleRefresh();
  const [open,setOpen]=useState(depth===0);
  if(value===null)return <code className="tool-json-null">null</code>;
  if(value===undefined)return <code>undefined</code>;
  if(typeof value!=='object')return typeof value==='string'&&value.includes('\n')?<ResultCode value={value}/>:<code className="tool-json-scalar">{typeof value==='string'?(value===''?'""':value):String(value)}</code>;
  const entries=Array.isArray(value)?value.map((item,index)=>[String(index),item] as const):Object.entries(value);
  return <div className="tool-json-branch"><button type="button" className="tool-json-toggle" aria-expanded={open} onClick={()=>setOpen(!open)}>{open?'▾':'▸'} {Array.isArray(value)?translateCurrent("ui.text.aedd6814ff8c"):translateCurrent("ui.text.53f92c063963")} · {entries.length}</button>
    {open&&<JsonList values={entries} render={entry=>{const [key,item]=entry as [string,unknown];return <div className="tool-json-field"><span className="tool-json-key">{key}</span><JsonValue value={item} depth={depth+1}/></div>;}}/>}</div>;
}
