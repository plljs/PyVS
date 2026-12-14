import { useState, type ReactNode } from 'react';
import { Clock, FileCode2, Search, Globe, CheckCircle2, AlertCircle } from 'lucide-react';
import { useI18n, translateCurrent as t } from '../../i18n';
import { parseToolValue, toolValueRecords, globFileList, shellExecutionResult } from '../../utils/toolValues';
import { toolCardKind, type ToolCardKind } from '../../utils/toolCards';
import { toolDisplayLabel } from '../../utils/toolPresentation';
import { normalizeDisplayPath } from '../../utils/pathDisplay';
import { ToolCodeBlock, formatToolCode } from '../common/ToolCodeBlock';
import { inferCodeLanguage } from '../common/CodeBlock';
import { ToolResultView } from '../common/ToolResultView';
import { StructuredToolValue } from '../common/StructuredToolValue';
import { ResourceLink } from '../common/ResourceLink';
import { MarkdownContent, ANSWER_MD_COMPONENTS } from './MarkdownBlocks';
import '../layout/fileReview.css';
import './toolActivityCard.css';

type Data = Record<string, unknown>;
const object = (value: unknown): Data => value && typeof value === 'object' && !Array.isArray(value) ? value as Data : {};
const scalar = (value: unknown): string => ['string','number','boolean'].includes(typeof value) ? String(value) : '';
function first(value: Data, ...keys: string[]): unknown { return keys.map(key => value[key]).find(item => item !== undefined && item !== null && item !== ''); }
function label(value: Data, ...keys: string[]): string { return scalar(first(value, ...keys)); }
function rows(value: unknown, keys: string[]): unknown[] | undefined {
  if (Array.isArray(value)) return value;
  const found = keys.map(key => object(value)[key]).find(Array.isArray);
  return Array.isArray(found) ? found : undefined;
}
function resultData(value: unknown, depth = 0): unknown {
  if (depth > 8) return value;
  const parsed = parseToolValue(value);
  if (parsed !== value) return resultData(parsed, depth + 1);
  if (Array.isArray(parsed)) {
    if (parsed.length === 1 && object(parsed[0]).type === 'text') return resultData(object(parsed[0]).text, depth + 1);
    return parsed;
  }
  const data = object(parsed);
  // Only unwrap transport objects. Agent IDs, status and content must stay together.
  if (data.structuredContent !== undefined) return resultData(data.structuredContent, depth + 1);
  for (const key of ['tool_result', 'toolResult', 'result', 'data', 'output', 'content', 'text']) {
    const envelopeKeys = [key, 'type', 'isError', 'is_error', 'tool_use_id', 'success'];
    if (data[key] !== undefined && Object.keys(data).every(name => envelopeKeys.includes(name))) {
      return resultData(data[key], depth + 1);
    }
  }
  return parsed;
}
function Content({value, depth = 0}: {value: unknown; depth?:number}) {
  if (value === undefined || value === null || value === '') return null;
  if (depth > 8) return <Code value={value}/>;
  if (Array.isArray(value)) return <List items={value} render={item => <Content value={item} depth={depth + 1}/>}/>;
  if (object(value).type === 'text') return <Content value={object(value).text} depth={depth + 1}/>;
  if (['image','image_url'].includes(String(object(value).type)) || 'b64_json' in object(value)) return <StructuredToolValue value={value} compact/>;
  if (typeof value !== 'string') return <OutputCard value={value} depth={depth + 1}/>;
  return <div className="tool-card-prose"><MarkdownContent text={value} components={ANSWER_MD_COMPONENTS}/></div>;
}
function Code({value, title, path, language}: {value: unknown; title?: string; path?: string; language?:string}) {
  const formatted = formatToolCode(value);
  return <ToolCodeBlock code={formatted.code} language={language || (path ? inferCodeLanguage(formatted.code,path) : formatted.language)} title={title} compact />;
}
function Path({value}: {value: unknown}) { const path=scalar(value); return path ? <ResourceLink href={path}>{normalizeDisplayPath(path)}</ResourceLink> : null; }
function Badge({value}: {value: unknown}) {
  const raw=scalar(value); if (!raw) return null;
  const key=raw.toLowerCase(); const known=['running','pending','completed','complete','failed','error','stopped','waiting','active','archived','in_progress','permission_requested','permission_resolved','async_launched','reported','queued','delivered'];
  return <span className="tool-card-badge" data-state={key}>{known.includes(key) ? t(`tool.card.status.${key}`) : raw}</span>;
}
const factKeys: Record<string,string[]> = {
  owner:['owner'], model:['model','model_name','api_model'], provider:['provider','api_provider','provider_name'],
  id:['id','taskId','task_id','agentId','agent_id','channel_id','job_id','message_id'], operation:['operation','edit_mode','action'],
  nextRun:['nextRunAt','next_run_at'], timezone:['timezone','time_zone'], schedule:['humanSchedule','schedule','cron'],
  line:['line','line_number','lineNumber'], count:['count','total','total_entries','resultCount','numMatches'],
  language:['language','cell_type','cellType'], server:['server','serverName','server_name'],
  setting:['setting','key'], value:['newValue','new_value','value'], recipient:['to','recipient','target'],
  role:['role','agentType','agent_type'], tokens:['tokens_used','totalTokens'], cost:['cost_usd'],
};
function Facts({value, fields=Object.keys(factKeys)}: {value: Data; fields?: string[]}) {
  const entries=fields.map(key=>[key,first(value,...(factKeys[key]??[key]))] as const).filter(([,value])=>value!==undefined && ['string','number','boolean'].includes(typeof value));
  return entries.length ? <dl className="tool-card-facts">{entries.map(([key,value])=><div key={key}><dt>{t(`tool.card.${key}`)}</dt><dd>{scalar(value)}</dd></div>)}</dl> : null;
}
function List({items, render}: {items: unknown[]; render: (value:unknown,index:number)=>ReactNode}) {
  const [limit,setLimit]=useState(30);
  return <div className="tool-card-list">{items.slice(0,limit).map((item,index)=><div key={index} className="tool-card-list-item">{render(item,index)}</div>)}
    {items.length>limit&&<button type="button" className="tool-card-more" onClick={()=>setLimit(value=>value+30)}>{t('tool.card.more',{count:items.length-limit})}</button>}</div>;
}
function Empty() { return <p className="tool-card-empty">{t('tool.card.empty')}</p>; }
function Outcome({value}: {value:Data}) {
  const state=first(value,'success','deleted','updated','allowed','connected','authenticated');
  return typeof state==='boolean'?<span className="tool-card-badge" data-state={state?'completed':'failed'}>{t(state?'tool.card.succeeded':'tool.card.unsuccessful')}</span>:null;
}
function Title({value, fallback}: {value:Data; fallback?:string}) {
  return <div className="tool-card-item-title"><strong>{label(value,'title','subject','name','description')||fallback}</strong><Badge value={first(value,'status','state')}/></div>;
}
function SearchCard({name,input,value}: {name:string;input:Data;value:unknown}) {
  const data=object(value); const files=name.toLowerCase()==='glob'?globFileList(value):rows(data,['filenames','files']);
  const matches=rows(value,['matches','results']); const query=label(input,'query','pattern','glob','regex')||label(data,'query','pattern');
  return <>{query&&<div className="tool-card-query"><Search size={14}/><code>{query}</code></div>}
    {files&&<><div className="tool-card-stat">{t('tool.card.files',{count:files.length})}</div><List items={files} render={item=><div className="tool-card-file"><FileCode2 size={14}/><Path value={typeof item==='string'?item:first(object(item),'path','file_path','filePath')}/></div>}/>{!files.length&&<Empty/>}</>}
    {matches&&<><div className="tool-card-stat">{t('tool.card.matches',{count:scalar(first(data,'numMatches','total'))||matches.length})}</div><List items={matches} render={item=>{
      const row=object(item); const path=label(row,'path','file','file_path','filePath','filename'); const line=first(row,'line','line_number','lineNumber');
      const snippet=first(row,'text','content','line_text','snippet','preview');
      return <div className="tool-card-match">{path&&<div className="tool-card-file"><Path value={path}/>{line!==undefined&&<span className="tool-card-line">:{scalar(line)}</span>}</div>}
        {snippet!==undefined?<Code value={snippet} path={path}/>:typeof item==='string'?<Code value={item}/>:<Facts value={row}/>}</div>;
    }}/>{!matches.length&&<Empty/>}</>}
    {typeof data.content==='string'&&<Code value={data.content}/>}
    {data.truncated===true&&<p className="tool-card-empty">{t('tool.card.truncated')}</p>}
    {!files&&!matches&&<Content value={typeof value==='string'?value:first(data,'message','summary','error')}/>}</>;
}
function WebCard({input,value}: {input:Data;value:unknown}) {
  const data=object(value); const entries=rows(value,['results','matches','sources','links']);
  const render=(item:unknown)=>{const row=object(item);const url=label(row,'url','uri','link');return <article className="tool-card-web-result">
    {url&&<small>{url}</small>}{url?<ResourceLink href={url}>{label(row,'title','name')||url}</ResourceLink>:<strong>{label(row,'title','name')}</strong>}
    <Content value={first(row,'snippet','description','content','text')??(typeof item==='string'?item:undefined)}/></article>;};
  return <>{label(input,'query')&&<div className="tool-card-query"><Globe size={14}/>{label(input,'query')}</div>}
    {entries?<List items={entries} render={render}/>:render({...data,url:label(data,'url','uri')||label(input,'url'),content:first(data,'content','text','markdown')??(typeof value==='string'?value:undefined)})}
    {entries&&!entries.length&&<Empty/>}</>;
}
function DiscoveryCard({value}: {value:unknown}) {
  const entries=rows(value,['matches','tools','skills','plugins','connectors','results','toolReferences']);
  return entries ? <><div className="tool-card-stat">{t('tool.card.results',{count:entries.length})}</div><List items={entries} render={item=>{
    const row=object(item); const name=typeof item==='string'?item:label(row,'name','tool_name','title','id');
    return <><div className="tool-card-item-title"><strong title={name}>{toolDisplayLabel(name)}</strong><Badge value={first(row,'status','state')}/></div><Content value={first(row,'description','summary','search_hint')}/><Facts value={row} fields={['server','provider']}/></>;
  }}/>{!entries.length&&<Empty/>}</>:<Content value={typeof value==='string'?value:first(object(value),'message','summary')}/>;
}
function TasksCard({value,input,todos}: {value:unknown;input:Data;todos?:ReactNode}) {
  if(todos)return <div className="tool-card-checklist">{todos}</div>;
  const root=object(value);const entries=rows(value,['tasks','goals','steps','checks']); const task=object(root.task??root.goal??value);
  const render=(item:unknown)=>{const row=object(item);return <><Title value={row} fallback={label(row,'id','taskId','task_id')}/><Facts value={row} fields={['id','owner']}/>
    <Content value={first(row,'description','prompt','objective')}/><Content value={first(row,'output','content','message','text','summary','error')??(typeof item==='string'?item:undefined)}/><Outcome value={row}/></>;};
  return entries?<><List items={entries} render={render}/>{!entries.length&&<Empty/>}</>:render({...input,...task,...(typeof value==='string'?{output:value}:{})});
}
function AgentsCard({value,input,kind}: {value:unknown;input:Data;kind:ToolCardKind}) {
  const entries=rows(value,kind==='channels'?['channels']:kind==='events'?['events','entries','messages']:['agents','members','results']);
  const render=(item:unknown)=>{const row=object(item);return <><Title value={row} fallback={label(row,'agent_id','agentId','id','channel_id','type')}/>
    <Facts value={row} fields={['id','role','model','provider','recipient','tokens','cost']}/>
    {Array.isArray(row.members)&&<div className="tool-card-members">{row.members.map((member,index)=><span key={index}>{typeof member==='string'?member:label(object(member),'name','agent_id','id')}</span>)}</div>}
    {row.archived===true&&<Badge value="archived"/>}<Content value={first(row,'current_task','prompt','message','text','output','content','error','observation')??(typeof item==='string'?item:undefined)}/><Outcome value={row}/></>;};
  return entries?<><List items={entries} render={render}/>{!entries.length&&<Empty/>}</>:render({...input,...object(value),...(typeof value==='string'?{output:value}:{})});
}
function ScheduleCard({value,input}: {value:unknown;input:Data}) {
  const entries=rows(value,['jobs','schedules']); const render=(item:unknown)=>{const row=object(item);return <><Title value={row}/><Facts value={row} fields={['id','schedule','timezone','nextRun']}/><Content value={first(row,'prompt','message','description')}/></>;};
  return entries?<><List items={entries} render={render}/>{!entries.length&&<Empty/>}</>:render({...input,...object(value),...(typeof value==='string'?{message:value}:{})});
}
function NotebookCard({value,input}: {value:unknown;input:Data}) {
  const data={...input,...object(value)};const cells=rows(data,['cells']);const source=(row:Data)=>Array.isArray(row.source)?row.source.join(''):first(row,'new_source','source','content','text');
  const render=(item:unknown,index:number)=>{const row=object(item);const code=source(row);const cellType=label(row,'cell_type','cellType');return <><div className="tool-card-item-title"><strong>{label(row,'cell_id','id')||t('tool.card.cell',{index:index+1})}</strong><Badge value={cellType}/></div>
    {code!==undefined&&(cellType==='markdown'?<Content value={code}/>:<Code value={code} language={label(row,'language')||label(data,'language')||undefined}/>)}<Content value={first(row,'outputs','output')}/></>;};
  return <><Path value={first(data,'notebook_path','filePath','file_path')}/><Facts value={data} fields={['operation','language']}/>
    {cells?<List items={cells} render={render}/>:source(data)!==undefined?render(data,0):<Content value={first(data,'message','summary')??(typeof value==='string'?value:undefined)}/>}</>;
}
function CodeNavigationCard({value,input}: {value:unknown;input:Data}) {
  const data=object(value);const result=data.result??value;
  const entries=rows(result,['locations','diagnostics','symbols','items'])??[result];
  return <><Facts value={{...input,...data}} fields={['operation','line','count']}/><Path value={first(input,'filePath','file_path','path')}/>
    <List items={entries} render={item=>{const row=object(item);const location=object(row.location??row);const range=object(location.range??row.targetSelectionRange??row.targetRange);const start=object(range.start);
      const path=first(location,'uri','path','filePath')??row.targetUri;const line=first(location,'line','line_number')??(typeof start.line==='number'?start.line+1:undefined);
      const content=first(row,'contents','documentation','message','detail','label','name')??(typeof item==='string'?item:undefined);
      return <><div className="tool-card-file"><Path value={path}/>{line!==undefined&&<span className="tool-card-line">:{scalar(line)}</span>}</div><Content value={content??(path?undefined:item)}/></>;
    }}/>{Array.isArray(result)&&!result.length&&<Empty/>}</>;
}
function ResourcesCard({value,input}: {value:unknown;input:Data}) {
  const data=object(value);const entries=rows(value,['resources','results','content']);
  const render=(item:unknown)=>{const row=object(object(item).resource??item);const address=label(row,'uri','url','path');if (!address&&!first(row,'name','title','description','text','message')) return <Content value={item}/>;return <><Title value={row}/>{address&&<ResourceLink href={address}>{address}</ResourceLink>}
    <Facts value={row} fields={['server']}/><Content value={first(row,'description','text','message')??(typeof item==='string'?item:undefined)}/></>;};
  return <><Facts value={{...input,...data}} fields={['server','operation']}/>{entries?<><List items={entries} render={render}/>{!entries.length&&<Empty/>}</>:render(data.structuredContent??(typeof value==='string'?value:data))}<Outcome value={data}/></>;
}
function DocumentCard({value,input}: {value:unknown;input:Data}) {
  const data={...input,...object(value)};
  const entries=rows(value,['fragments','references','protocols','entries','items','matches']);
  const render=(item:unknown)=>{const row=object(item);return <><Title value={{...row,title:label(row,'title','commandName','skill','name','id')}}/>
    <Facts value={row} fields={['model','id']}/><Content value={first(row,'content','text','prompt','message','result','description')??(typeof item==='string'?item:undefined)}/></>;};
  return <>{entries?<><List items={entries} render={render}/>{!entries.length&&<Empty/>}</>:render(typeof value==='string'?{...data,content:value}:data)}<Outcome value={data}/></>;
}
function QuestionCard({value,input}: {value:unknown;input:Data}) {
  const data=object(value);const answers=object(data.answers);
  const questions=rows(input,['questions'])??(Object.keys(answers).length?Object.keys(answers).map(question=>({question})):[input]);
  return <><List items={questions} render={item=>{const row=object(item);const question=label(row,'question','title','header');
    const answer=answers[question]??first(data,'answer','message');
    return <><strong>{question}</strong><div className="tool-card-options">{(rows(row,['options'])??[]).map((entry,index)=>{
      const option=typeof entry==='string'?entry:label(object(entry),'label','description');
      const selected=Array.isArray(answer)?answer.includes(option):typeof answer==='string'&&answer.split(/,\s*/).includes(option);
      return <div key={index} data-selected={selected}><CheckCircle2 size={13}/>{option}</div>;
    })}</div>{answer!==undefined&&<div className="tool-card-answer"><Content value={answer}/></div>}</>;
  }}/>{!Object.keys(answers).length&&typeof value==='string'&&<Content value={value}/>}</>;
}
function OutputCard({value,depth=0}: {value:unknown;depth?:number}) {
  if(depth>8)return <Code value={value}/>;
  const data=object(value);
  if(value===null)return <span className="tool-card-empty">null</span>;
  if(typeof value==='string')return <Content value={value}/>;
  if(Array.isArray(value))return value.length?<List items={value} render={item=><OutputCard value={item} depth={depth+1}/>}/>:<Empty/>;
  const entries=Object.entries(data);
  return entries.length?<div className="tool-card-output"><List items={entries} render={entry=>{const [key,item]=entry as [string,unknown];return <section><h5>{t(`tool.card.field.${key}`)===`tool.card.field.${key}`?key:t(`tool.card.field.${key}`)}</h5>
    {item===null?<span className="tool-card-empty">null</span>:typeof item==='object'?<OutputCard value={item} depth={depth+1}/>:typeof item==='string'?<Content value={item}/>:<span>{String(item)}</span>}</section>;}}/></div>:typeof value==='object'?<Empty/>:<span>{scalar(value)}</span>;
}

export function ToolActivityCard({toolName,input,result,status,error,isError,progress,todos,onOpenAgent}: {
  toolName:string; input:unknown; result:unknown; status:string; error?:string; isError:boolean; progress?:string[]; todos?:ReactNode; onOpenAgent?:()=>void;
}) {
  useI18n();const [raw,setRaw]=useState(false);
  const kind=toolCardKind(toolName);const argumentWrapper=toolValueRecords(input,8).find(item=>'arguments' in item);
  const args=object(parseToolValue(argumentWrapper?.arguments??input));
  const data=resultData(result);const value=object(data);const waiting=result===undefined||result===null||result==='';
  const shell=shellExecutionResult(result);const command=label(args,'command','cmd','shell_command','script');const path=label(args,'file_path','filePath','path');
  const commandLanguage=toolName.toLowerCase()==='powershell'?'powershell':toolName.toLowerCase()==='bash'?'bash':label(args,'language')||'text';
  const errorValue=error||label(value,'error','message')||(typeof data==='string'?data:'');
  let body:ReactNode;
  if(isError) body=<><div className="tool-card-error" role="alert"><AlertCircle size={16}/><Content value={errorValue||t('tool.card.failed')}/></div>
    {kind==='terminal'&&<>{command&&<Code value={command} language={commandLanguage}/>}<ToolResultView toolName={toolName} value={result}/></>}</>;
  else if(status==='cancelled'&&waiting) body=<p className="tool-card-empty">{t('stream.queryCancelled')}</p>;
  else if(kind==='file') body=toolName.toLowerCase()==='write'&&typeof args.content==='string'?<><Path value={path}/><ToolCodeBlock code={args.content} language={inferCodeLanguage(args.content,path)} title={path.split(/[/\\]/).pop()} compact/></>:<ToolResultView toolName={toolName} value={result}/>;
  else if(kind==='terminal') body=<>{command&&<ToolCodeBlock code={command} language={commandLanguage} title={t('tool.card.command')} compact/>}
    {shell&&<div className="tool-card-terminal-status">{(shell.exit_code??shell.exitCode)!==undefined&&<span>{t('tool.card.exitCode')}: {scalar(shell.exit_code??shell.exitCode)}</span>}{shell.timed_out===true&&<Badge value="failed"/>}</div>}
    {!waiting&&<ToolResultView toolName={toolName} value={result}/>}</>;
  else if(waiting&&kind!=='task'&&kind!=='message'&&kind!=='question') body=<p className="tool-card-empty">{t('tool.card.waiting')}</p>;
  else if(kind==='search') body=<SearchCard name={toolName} input={args} value={data}/>;
  else if(kind==='web') body=<WebCard input={args} value={data}/>;
  else if(kind==='discovery') body=<DiscoveryCard value={data}/>;
  else if(kind==='task') body=<TasksCard input={args} value={data} todos={todos}/>;
  else if(['agent','channels','events'].includes(kind)) body=<AgentsCard input={args} value={data} kind={kind}/>;
  else if(kind==='conversation') body=<ToolResultView toolName={toolName} value={result}/>;
  else if(kind==='clock') { const time=label(value,'current_time','currentTime','time')||(typeof data==='string'?data:'');body=<div className="tool-card-clock"><Clock size={24}/><time>{time||t('tool.card.unavailable')}</time></div>; }
  else if(kind==='wait') {const duration=first(value,'duration_ms','slept_ms')??first(args,'duration_ms','milliseconds','ms');body=<div className="tool-card-clock"><Clock size={22}/><strong>{duration===undefined?t('tool.card.unavailable'):`${scalar(duration)} ms`}</strong><Content value={first(value,'message')??(typeof data==='string'?data:undefined)}/></div>;}
  else if(kind==='schedule') body=<ScheduleCard value={data} input={args}/>;
  else if(kind==='notebook') body=<NotebookCard value={data} input={args}/>;
  else if(kind==='code') body=<CodeNavigationCard value={data} input={args}/>;
  else if(kind==='resource') body=<ResourcesCard value={data} input={args}/>;
  else if(kind==='message') body=<><Facts value={{...args,...value}} fields={['recipient','id']}/><div className="tool-card-message"><Content value={first(args,'content','message','text')??first(value,'content','message','text')??(typeof data==='string'?data:undefined)}/></div><Badge value={value.status}/></>;
  else if(kind==='question') body=<QuestionCard value={data} input={args}/>;
  else if(kind==='document') body=<DocumentCard value={data} input={args}/>;
  else if(kind==='settings') body=<><Facts value={{...args,...value}} fields={['setting','value','model','provider','operation']}/><Path value={first(value,'path','worktree_path')}/><Content value={first(value,'message','summary','description','error')??(typeof data==='string'?data:undefined)}/><Badge value={value.status}/><Outcome value={value}/></>;
  else if(kind==='output') body=<OutputCard value={data}/>;
  else body=<ToolResultView toolName={toolName} value={result}/>;
  return <section className="tool-activity-card" data-card-kind={kind} data-card-tool={toolName} data-state={isError?'error':status}>
    <div className="tool-card-body">{body}{onOpenAgent&&<button type="button" className="tool-card-open" onClick={onOpenAgent}>{t('tool.card.openAgent')}</button>}</div>
    {!!progress?.length&&<ol className="tool-card-progress">{progress.slice(-5).map((item,index)=><li key={index}>{item}</li>)}</ol>}
    <details className="tool-card-raw" onToggle={event=>setRaw(event.currentTarget.open)}><summary>{t('tool.card.raw')}</summary>
      {raw&&<Code value={{input,result,error,progress}}/>}</details>
  </section>;
}
