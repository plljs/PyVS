import {useEffect,useRef,useState} from 'react';
import {invoke} from '@tauri-apps/api/core';
import {listen} from '@tauri-apps/api/event';
import {pluginHost,type PluginHostDescription,type PluginPermissionRule} from '../../utils/pluginHost';
import {permissionNames} from './PluginPermissionPrompt';
import {PluginStorageMigrations} from './PluginStorageMigrations';
import {formatInvokeError} from '../../utils/errors';
import {useConfigStore} from '../../stores/useConfigStore';
import {PluginWorkspaceScope} from '../../utils/pluginWorkspaceScope';
interface AuditEntry {method:string;scope:string;allowed:boolean;reason:string;resourceCount:number;timestamp:number}
const riskScopes=new Set(['host.security.manage','host.settings.write','host.settings.secrets','host.extensions.manage','host.chat.delete','host.chat.read','host.chat.send','host.chat.export','host.tools.execute','host.mcp.resources.read','host.agents.read','host.storage.migrate','host.storage.backup.delete']);
const reasonNames:Record<string,string>={authorized:'已授权',manifest_missing:'清单未声明',blacklist:'黑名单拒绝',user_denied:'用户拒绝',context_changed:'权限或工作区已改变',timeout:'授权超时',cancelled:'授权取消',rejected:'请求被拒绝'};
export function PluginPermissionEditor({pluginId}:{pluginId:string}){
 const workspace=useConfigStore(state=>state.config?.working_directory);
 const scopeKey=JSON.stringify([pluginId,workspace||'']);
 const context=useRef(new PluginWorkspaceScope(scopeKey));context.current.sync(scopeKey);
 const current=(token:ReturnType<PluginWorkspaceScope['capture']>)=>context.current.isCurrent(token,JSON.stringify([pluginId,useConfigStore.getState().config?.working_directory||'']));
 const action=useRef<{token:ReturnType<PluginWorkspaceScope['capture']>}|null>(null);
 const refreshAfterAction=useRef(false),refreshCurrent=useRef<null|(()=>void)>(null);
 const begin=()=>{if(action.current&&current(action.current.token))return null;const owner={token:context.current.capture()};if(!current(owner.token))return null;action.current=owner;setBusy(true);setError('');return owner;};
 const owns=(owner:NonNullable<typeof action.current>)=>action.current===owner&&current(owner.token);
 const finish=(owner:NonNullable<typeof action.current>)=>{if(action.current===owner){action.current=null;if(current(context.current.capture())){setBusy(false);if(refreshAfterAction.current){refreshAfterAction.current=false;refreshCurrent.current?.();}}}};
 const [presentationOwner,setPresentationOwner]=useState<ReturnType<PluginWorkspaceScope['capture']>|null>(null);
 const [info,setInfo]=useState<PluginHostDescription|null>(null),[rules,setRules]=useState<PluginPermissionRule[]>([]),[busy,setBusy]=useState(false),[error,setError]=useState(''),[dirty,setDirty]=useState(false);
 const [conflict,setConflict]=useState(false),[confirmReset,setConfirmReset]=useState(false),[audit,setAudit]=useState<AuditEntry[]|null>(null);
 const dirtyRef=useRef(false),baseRules=useRef<PluginPermissionRule[]>([]),baseRevision=useRef(''),sequence=useRef(0);
 dirtyRef.current=dirty;
 const [scope,setScope]=useState('host.settings.read'),[method,setMethod]=useState('settings.read'),[resource,setResource]=useState(''),[resourceMatch,setResourceMatch]=useState<'exact'|'glob'>('exact'),[effect,setEffect]=useState<'allow'|'deny'>('allow'),[duration,setDuration]=useState('session'),[now,setNow]=useState(Date.now());
 useEffect(()=>{const timer=setInterval(()=>setNow(Date.now()),15000);return()=>clearInterval(timer);},[]);
 const apply=(value:PluginHostDescription)=>{setPresentationOwner(context.current.capture());setInfo(value);setRules(value.rules||[]);baseRules.current=value.rules||[];baseRevision.current=value.revision;dirtyRef.current=false;setDirty(false);setConflict(false);};
 useEffect(()=>{
  context.current.mount();const contextToken=context.current.capture();setPresentationOwner(contextToken);let active=true;let stop:undefined|(()=>void);refreshAfterAction.current=false;dirtyRef.current=false;setInfo(null);setRules([]);setBusy(false);setDirty(false);setConflict(false);setError('');setAudit(null);setConfirmReset(false);setResource('');setResourceMatch('exact');
  const refresh=()=>{if(!active||!current(contextToken))return;if(action.current&&current(action.current.token)){refreshAfterAction.current=true;return;}const token=++sequence.current;void pluginHost(pluginId).describe().then(value=>{
   if(!active||!current(contextToken)||token!==sequence.current)return;
   if(action.current&&current(action.current.token)){refreshAfterAction.current=true;return;}
   if(dirtyRef.current){if(value.revision!==baseRevision.current||JSON.stringify(value.rules||[])!==JSON.stringify(baseRules.current))setConflict(true);return;}
   apply(value);const first=value.requested[0]||'host.settings.read';setScope(first);setMethod(value.permissionCatalog.find(item=>item.scope===first)?.methods[0]||'*');
  }).catch(e=>{if(active&&current(contextToken)&&token===sequence.current)setError(formatInvokeError(e));});};
  refreshCurrent.current=refresh;refresh();void listen<{pluginId:string}>('plugin-host-grants-changed',e=>{if(e.payload.pluginId===pluginId||e.payload.pluginId==='*')refresh();}).then(fn=>{if(active)stop=fn;else fn();});
  return()=>{active=false;context.current.unmount();refreshCurrent.current=null;++sequence.current;stop?.();};
 },[pluginId,workspace]);
 const save=async()=>{
  if(!info||conflict||!presentationOwner||!current(presentationOwner))return;const owner=begin();if(!owner)return;
  try{await invoke('set_plugin_host_rules',{pluginId,rules,revision:baseRevision.current,expectedRules:baseRules.current});window.dispatchEvent(new Event('poem-plugin-host-grants-changed'));if(!owns(owner))return;baseRules.current=rules;dirtyRef.current=false;setDirty(false);setInfo({...info,rules});}
  catch(e){if(owns(owner))setError(formatInvokeError(e));}finally{finish(owner);}
 };
 const toggle=async(permission:string,enabled:boolean)=>{
  if(!info||!presentationOwner||!current(presentationOwner))return;const owner=begin();if(!owner)return;
  try{const scopes=enabled?[...info.granted,permission]:info.granted.filter(s=>s!==permission);await invoke('set_plugin_host_grants',{pluginId,scopes,revision:info.revision,expectedScopes:info.granted});window.dispatchEvent(new Event('poem-plugin-host-grants-changed'));if(!owns(owner))return;setInfo({...info,granted:scopes});}
  catch(e){if(owns(owner))setError(formatInvokeError(e));}finally{finish(owner);}
 };
 const reload=async()=>{const owner=begin();if(!owner)return;try{const value=await pluginHost(pluginId).describe();if(owns(owner)){apply(value);setError('');}}catch(e){if(owns(owner))setError(formatInvokeError(e));}finally{finish(owner);}};
 const reset=async()=>{if(!info||!presentationOwner||!current(presentationOwner))return;const owner=begin();if(!owner)return;try{await invoke('reset_plugin_host_permissions',{pluginId,revision:info.revision});window.dispatchEvent(new Event('poem-plugin-host-grants-changed'));if(!owns(owner))return;const value=await pluginHost(pluginId).describe();if(!owns(owner))return;apply(value);setConfirmReset(false);}catch(e){if(owns(owner))setError(formatInvokeError(e));}finally{finish(owner);}};
 const loadAudit=async()=>{const owner=begin();if(!owner)return;try{const value=await invoke<AuditEntry[]>('list_plugin_permission_audit',{pluginId});if(owns(owner))setAudit(value);}catch(e){if(owns(owner))setError(formatInvokeError(e));}finally{finish(owner);}};
 const methods=info?.permissionCatalog.find(item=>item.scope===scope)?.methods||[];
 const changed=()=>{dirtyRef.current=true;setDirty(true);};
 if(!presentationOwner||!current(presentationOwner))return <div role="status"><p>权限上下文正在切换，请重新加载当前插件权限。</p><button type="button" onClick={()=>void reload()}>重新加载权限</button></div>;
 return <div className="space-y-5">
  <h2 className="text-lg font-semibold">插件权限与规则</h2>
  <p className="rounded border border-amber-500/40 p-3 text-xs leading-6 text-amber-600">此处仅管理插件对 Poem Host API 的调用权限。Agent 工具审批、MCP 服务认证和 Computer Use 应用授权分别独立生效；进程型插件以 PoemAI 当前用户权限运行，宿主 API 授权不会为其提供操作系统级沙箱。</p>
  <p className="text-xs leading-6 opacity-70">默认按调用弹窗询问。黑名单优先于白名单和整类授权。精确匹配中的 * 为普通字符，通配模式中的 * 匹配任意字符；Windows 文件路径忽略大小写，其余资源区分大小写。撤销权限会取消该插件的在途任务和待处理授权；外部服务已完成的操作无法回滚。</p>
  <div className="rounded-xl border p-3 text-xs" style={{borderColor:'var(--color-border)'}}>
   <p className="break-all">当前工作区：{info?.workspace||'加载中…'}</p><p className="mt-2">已声明 {info?.requested.length||0} 类权限 · 整类授权 {info?.granted.length||0} 项 · 自定义规则 {rules.length} 条</p>
   <div className="mt-3 flex flex-wrap gap-2"><button disabled={busy} className="rounded border px-3 py-2" onClick={()=>void reload()}>重新加载权限</button><button disabled={busy||!info} className="rounded border px-3 py-2" onClick={()=>setConfirmReset(true)}>撤销全部并恢复询问</button></div>
   {confirmReset&&<div role="alert" className="mt-3 space-x-3"><span>将清空当前插件、当前工作区的整类授权和白名单/黑名单，并取消在途任务。</span><button disabled={busy} onClick={()=>void reset()}>确认清空权限</button><button disabled={busy} onClick={()=>setConfirmReset(false)}>取消</button></div>}
  </div>
  {info?.permissionMigration?.requiresFreshConsent&&<p role="status" className="rounded-xl border border-amber-500/40 p-3 text-xs leading-6 text-amber-500">权限模型已升级：{info.permissionMigration.legacyScopes.join("、")} 已拆分。旧版整类授权和白名单不自动继承，请按实际需求重新授权；旧版黑名单保留，仍会优先阻止对应操作。插件作者应更新清单中的权限声明。</p>}
  {!!info?.unsupportedPermissions?.length&&<p role="alert" className="text-sm text-amber-500">清单包含当前版本不支持的宿主权限：{info.unsupportedPermissions.join('、')}。这些权限不会被自动授予，请更新插件或软件。</p>}
  <details open><summary className="cursor-pointer font-medium">权限列表与整类授权</summary><p className="my-3 text-xs opacity-60">整类授权允许该类全部资源，优先使用细分规则。读取聊天、发送消息、导出、卡片管理及工具执行分别授权；授予工具目录读取不会允许执行，授予存储读取不会允许写入。工具执行仍受原生审批约束。</p>
   {info?.permissionCatalog?.map(item=><label key={item.scope} className="my-2 flex items-start gap-3 rounded-xl border p-3" style={{borderColor:'var(--color-border)'}}><input type="checkbox" aria-label={item.label} disabled={busy||dirty||!info.requested.includes(item.scope)} checked={info.granted.includes(item.scope)} onChange={e=>void toggle(item.scope,e.target.checked)}/><span>{item.label}{riskScopes.has(item.scope)&&<small className="ml-2 text-amber-500">敏感能力</small>}{!info.requested.includes(item.scope)&&<small className="ml-2 opacity-50">未声明</small>}<small className="mt-1 block opacity-60">{item.scope} · {item.resources}</small><small className="mt-1 block font-mono text-xs opacity-60">{item.methods?.join(' · ')}</small></span></label>)}
  </details>
  <label className="block text-xs">资源匹配<select aria-label="资源匹配模式" className="themed-input ml-3 rounded border p-2" value={resourceMatch} onChange={e=>setResourceMatch(e.target.value as 'exact'|'glob')}><option value="exact">精确匹配（默认）</option><option value="glob">通配匹配（* 表示任意字符）</option></select></label><h3 className="font-medium">自定义白名单 / 黑名单</h3><p className="text-xs opacity-60">设置：theme / workspace:theme；工具：Read；聊天和侧栏：会话 ID。只有通配模式中的资源 * 表示所有资源。旧版含星号的允许规则需选择匹配模式后重新授权；旧拒绝规则保留通配行为。存在整类授权时，删除白名单或临时授权到期不会撤销整类授权。临时规则到期后保留显示，调用时重新询问，可手动删除。</p>
  <div className="grid gap-3 sm:grid-cols-2">
   <label className="text-xs">权限<select aria-label="规则权限" className="themed-input mt-1 block w-full rounded border p-2" value={scope} onChange={e=>{setScope(e.target.value);setMethod(info?.permissionCatalog.find(item=>item.scope===e.target.value)?.methods[0]||'*');}}>{info?.requested.map(s=><option key={s} value={s}>{permissionNames[s]||s}</option>)}</select></label>
   <label className="text-xs">规则类型<select aria-label="规则类型" className="themed-input mt-1 block w-full rounded border p-2" value={effect} onChange={e=>setEffect(e.target.value as 'allow'|'deny')}><option value="allow">白名单（允许）</option><option value="deny">黑名单（拒绝）</option></select></label>
   <label className="text-xs">操作<input aria-label="规则操作" className="themed-input mt-1 block w-full rounded border p-2" value={method} onChange={e=>setMethod(e.target.value)} placeholder={methods[0]||'*'} list="plugin-host-methods"/></label>
   <label className="text-xs">资源<input aria-label="规则资源" className="themed-input mt-1 block w-full rounded border p-2" value={resource} onChange={e=>setResource(e.target.value)} placeholder="设置路径 / 会话 ID / 工具名"/></label>
  </div>
  {effect==='allow'&&<label className="block text-xs">授权有效期<select aria-label="规则有效期" className="themed-input ml-3 rounded border p-2" value={duration} onChange={e=>setDuration(e.target.value)}><option value="session">本次软件运行</option><option value="900">15 分钟</option><option value="3600">1 小时</option><option value="86400">24 小时</option><option value="permanent">永久</option></select></label>}
  <datalist id="plugin-host-methods">{[...methods,'*'].map(m=><option key={m} value={m}/>)}</datalist>
  <button type="button" disabled={busy||conflict||!info?.requested.includes(scope)||!method.trim()||!resource.trim()||rules.length>=256} className="rounded-lg border px-4 py-2" onClick={()=>{const issuedAt=Math.floor(Date.now()/1000);const lease=effect==='allow'&&duration!=='permanent'?{issuedAt,expiresAt:duration==='session'?null:issuedAt+Number(duration),sessionId:duration==='session'?info?.permissionSessionId:null}:undefined;const next:PluginPermissionRule={scope,method:method.trim(),resource:resource.trim(),resourceMatch,effect,...(lease?{lease}:{})};if(!rules.some(rule=>JSON.stringify(rule)===JSON.stringify(next))){setRules([...rules,next]);changed();}}}>添加规则</button>
  <div className="overflow-auto"><table className="w-full text-left text-xs"><thead><tr><th className="p-2">类型 / 权限</th><th className="p-2">操作</th><th className="p-2">资源</th><th className="p-2">有效期</th><th className="p-2">管理</th></tr></thead><tbody>{rules.map((rule,index)=><tr key={index} className="border-t" style={{borderColor:'var(--color-border)'}}><td className="p-2">{rule.effect==='deny'?'黑名单':'白名单'} · {permissionNames[rule.scope]||rule.scope}</td><td className="p-2 font-mono">{rule.method}</td><td className="max-w-72 break-all p-2 font-mono">{rule.resource}<small className="mt-1 block opacity-60">{rule.resourceMatch==='exact'?'精确匹配':rule.resourceMatch==='glob'?'通配匹配':rule.effect==='allow'&&rule.resource.includes('*')?'旧版规则：需重新授权':'旧版匹配'}</small></td><td className="p-2">{!rule.lease?'永久':rule.lease.sessionId?(rule.lease.sessionId===info?.permissionSessionId?'本次软件运行':'已失效（上次运行）'):rule.lease.expiresAt?(rule.lease.expiresAt*1000<=now?'已到期':`到 ${new Date(rule.lease.expiresAt*1000).toLocaleString()}`):'已失效'}</td><td className="p-2"><button type="button" disabled={busy} onClick={()=>{setRules(rules.filter((_,i)=>i!==index));changed();}}>删除</button></td></tr>)}</tbody></table>{!rules.length&&<p className="py-4 text-xs opacity-50">暂无细分规则，未授权的调用会弹窗询问。</p>}</div>
  {conflict&&<p role="alert" className="text-sm text-amber-500">权限已在其他窗口修改，当前草稿未覆盖新规则。请重新加载后编辑。</p>}
  {error&&<p role="alert" className="text-sm text-red-500">{error}</p>}
  <button type="button" disabled={busy||!dirty||conflict} className="rounded-lg px-4 py-2 text-white" style={{background:'var(--color-accent)'}} onClick={()=>void save()}>{busy?'保存中…':'保存规则'}</button>{dirty&&<span className="ml-3 text-xs opacity-60">存在未保存的更改；重新加载会丢弃草稿</span>}
  {info&&<PluginStorageMigrations pluginId={pluginId} targetVersion={info.storageSchemaVersion} permissions={info.requested}/>}
  <details><summary className="cursor-pointer font-medium">最近权限检查记录</summary><p className="my-2 text-xs opacity-60">记录当前工作区、当前插件内容版本的权限检查结果。仅本次软件运行有效，全局最多保留 200 条；不记录密钥、消息、工具输入和资源原文。此记录不等同于操作执行成功。</p><button disabled={busy} className="rounded border px-3 py-2 text-xs" onClick={()=>void loadAudit()}>加载调用记录</button>{audit&&<ul className="mt-3 max-h-64 space-y-2 overflow-auto text-xs">{audit.map((entry,index)=><li key={index} className="rounded border p-2"><span>{new Date(entry.timestamp*1000).toLocaleString()} · {entry.allowed?'允许':'拒绝'} · {entry.method}</span><span className="mt-1 block opacity-60">{reasonNames[entry.reason]||entry.reason} · {entry.resourceCount} 个资源 · {entry.scope}</span></li>)}{!audit.length&&<li>暂无记录</li>}</ul>}</details>
 </div>;
}

