import {useEffect,useRef,useState} from 'react';
import {pluginHost} from '../../utils/pluginHost';
import {formatInvokeError} from '../../utils/errors';
import {useConfigStore} from '../../stores/useConfigStore';

interface Status {current_version:number;target_version:number;revision:string;pending:boolean;backup_available:boolean;migration_required:boolean}
interface Preview {revision:string;pending:boolean;backup_available:boolean;keys:string[];from_version:number;to_version:number;journal_id:string|null}
interface Change {key:string;value?:unknown;remove?:boolean}
export function PluginStorageMigrations({pluginId,targetVersion,permissions}:{pluginId:string;targetVersion?:number|null;permissions:string[]}){
 const [status,setStatus]=useState<Status|null>(null),[preview,setPreview]=useState<Preview|null>(null),[snapshot,setSnapshot]=useState(''),[keys,setKeys]=useState(''),[changes,setChanges]=useState('[]'),[busy,setBusy]=useState(false),[error,setError]=useState(''),[confirm,setConfirm]=useState<'commit'|'recover'|'restore'|'release'|null>(null);
 const workspace=useConfigStore(s=>s.config?.working_directory),context=useRef({key:'',epoch:0});const contextKey=JSON.stringify([pluginId,targetVersion,workspace]);if(context.current.key!==contextKey)context.current={key:contextKey,epoch:context.current.epoch+1};
 const operation=useRef<object|null>(null),mounted=useRef(true);
 const [viewEpoch,setViewEpoch]=useState(-1);
 const clear=()=>{operation.current=null;setViewEpoch(context.current.epoch);setStatus(null);setPreview(null);setSnapshot('');setKeys('');setChanges('[]');setError('');setConfirm(null);setBusy(false);};
 useEffect(()=>{mounted.current=true;const stop=useConfigStore.subscribe((state,previous)=>{if(state.config?.working_directory!==previous.config?.working_directory){++context.current.epoch;clear();}});return()=>{mounted.current=false;stop();};},[]);
 useEffect(()=>{clear();return()=>{++context.current.epoch;};},[pluginId,targetVersion,workspace]);
 const api=pluginHost(pluginId);
 const run=async(action:(current:()=>boolean)=>Promise<void>)=>{
  if(operation.current||busy||viewEpoch!==context.current.epoch||context.current.key!==contextKey||workspace!==useConfigStore.getState().config?.working_directory)return;
  const owner={};operation.current=owner;
  const captured=context.current.epoch,capturedKey=context.current.key;
  const current=()=>mounted.current&&operation.current===owner&&context.current.epoch===captured&&context.current.key===capturedKey&&workspace===useConfigStore.getState().config?.working_directory;
  setBusy(true);setError('');
  try{await action(current);if(current())setConfirm(null);}catch(reason){if(current())setError(formatInvokeError(reason));}
  finally{if(operation.current===owner){operation.current=null;if(mounted.current&&context.current.epoch===captured)setBusy(false);}}
 };
 const load=()=>run(async current=>{const value=await api.request<Status>('storage.migrations.status');if(current())setStatus(value);});
 const inspect=()=>run(async current=>{const value=await api.request<Preview>('storage.migrations.preview');if(current())setPreview(value);});
 const read=()=>run(async current=>{const selected=keys.split(/[\s,]+/).filter(Boolean);if(!selected.length||selected.length>64)throw new Error('请输入 1–64 个公共数据键');const result=await api.request<{status:Status;values:unknown}>('storage.migrations.snapshot',{keys:selected});if(current()){setStatus(result.status);setSnapshot(JSON.stringify(result.values,null,2));}});
 const commit=()=>run(async current=>{
  if(!status||!targetVersion)throw new Error('请先读取迁移状态并在清单中声明 storageSchemaVersion');
  const parsed:unknown=JSON.parse(changes);if(!Array.isArray(parsed)||parsed.length>64)throw new Error('变更必须为最多 64 项的 JSON 数组');
  const list=parsed as Change[];if(list.some(change=>{
   if(!change||typeof change!=='object'||typeof change.key!=='string'||!/^[A-Za-z0-9_.-]{1,100}$/.test(change.key)||change.key.startsWith('__host_')||Object.keys(change).some(key=>!['key','value','remove'].includes(key)))return true;
   if(change.remove!==undefined&&typeof change.remove!=='boolean')return true;
   const hasValue=Object.prototype.hasOwnProperty.call(change,'value');
   return change.remove===true?hasValue:!hasValue;
  }))throw new Error('变更必须使用有效公共键，并且明确指定 value（可为 null）或 remove:true，不能同时指定两者');
  const value=await api.request<Status>('storage.migrations.commit',{expectedRevision:status.revision,fromVersion:status.current_version,toVersion:targetVersion,changes:list});if(current()){setStatus(value);setPreview(null);setSnapshot('');}
 });
 const recover=()=>run(async current=>{if(!preview)throw new Error('请先检查待恢复记录');const value=await api.request<Status>('storage.migrations.recover',{preview,confirm:true});if(current()){setStatus(value);setPreview(null);setSnapshot('');}});
 const restore=()=>run(async current=>{if(!preview)throw new Error('请先检查成功迁移的恢复副本');const value=await api.request<Status>('storage.migrations.restoreBackup',{preview,confirm:true});if(current()){setStatus(value);setPreview(null);setSnapshot('');}});
 const release=()=>run(async current=>{if(!preview)throw new Error('请先检查恢复副本');await api.request('storage.migrations.releaseBackup',{preview,confirm:true});if(current()){setPreview(null);setStatus(null);}});
 if(!permissions.includes('host.storage.migrate'))return null;
 if(viewEpoch!==context.current.epoch||context.current.key!==contextKey)return <p role="status">迁移上下文正在切换，旧快照与恢复预览已隐藏。</p>;
 return <details className="rounded-xl border p-3" style={{borderColor:'var(--color-border)'}}><summary className="cursor-pointer font-medium">插件存储结构迁移与恢复</summary>
  <p className="my-3 text-xs leading-6 opacity-70">清单声明版本：{targetVersion??'未声明'}。只执行显式数据替换，不运行迁移脚本。每次快照和变更仍经过原生权限、公共数据键规则和并发版本检查；声明版本不限制宿主页面与卡片的正常访问；存在中断迁移时整个存储空间暂时阻断，恢复后继续使用。快照和恢复副本可能包含敏感内容。</p>
  <div className="flex flex-wrap gap-2 text-xs"><button disabled={busy} className="rounded border px-3 py-2" onClick={()=>void load()}>读取迁移状态</button><button disabled={busy} className="rounded border px-3 py-2" onClick={()=>void inspect()}>检查恢复记录 / 副本</button></div>
  {status&&<p className="my-3 break-all text-xs">当前版本 {status.current_version} → 清单版本 {status.target_version} · {status.pending?'有中断记录，需显式恢复':status.migration_required?'需要迁移后才能普通写入':'结构已匹配'} · {status.backup_available?'保留恢复副本':'无恢复副本'}<br/>版本令牌：{status.revision}</p>}
  {preview&&<p className="my-3 break-all text-xs">恢复记录 {preview.from_version} → {preview.to_version} · {preview.pending?'待恢复':'已保留副本'} · 涉及公共键：{preview.keys.join('、')||'仅结构版本'}<br/>记录标识：{preview.journal_id||'无'}</p>}
  <label className="mt-3 block text-xs">选择快照键（逗号或空白分隔）<input className="themed-input mt-1 block w-full rounded border p-2" value={keys} onChange={event=>setKeys(event.target.value)} placeholder="draft, preferences"/></label>
  <button disabled={busy||!permissions.includes('host.storage.read')} className="mt-2 rounded border px-3 py-2 text-xs" onClick={()=>void read()}>读取所选公共数据快照</button>
  {snapshot&&<pre className="my-3 max-h-64 overflow-auto whitespace-pre-wrap break-all rounded border p-3 text-xs">{snapshot}</pre>}
  <label className="mt-3 block text-xs">显式变更 JSON（替换：key/value；删除：key/remove:true；空数组仅升级版本）<textarea className="themed-input mt-1 block min-h-28 w-full rounded border p-2 font-mono" value={changes} onChange={event=>setChanges(event.target.value)}/></label>
  <div className="my-3 flex flex-wrap gap-2 text-xs"><button disabled={busy||!status||!targetVersion||status.pending||status.backup_available||targetVersion<=status.current_version} className="rounded border px-3 py-2" onClick={()=>setConfirm('commit')}>检查并提交迁移</button><button disabled={busy||!preview?.pending} className="rounded border px-3 py-2" onClick={()=>setConfirm('recover')}>恢复中断迁移</button><button disabled={busy||!preview?.backup_available||preview.pending||(!permissions.includes('host.storage.write')&&preview.keys.length>0)||(!!status&&status.current_version!==preview.to_version)} className="rounded border px-3 py-2" onClick={()=>setConfirm('restore')}>从成功备份回退</button><button disabled={busy||!preview?.backup_available||preview.pending||!permissions.includes('host.storage.backup.delete')} className="rounded border px-3 py-2" onClick={()=>setConfirm('release')}>释放恢复副本</button></div>
  {confirm&&<div role="alert" className="space-y-2 rounded border border-amber-500/50 p-3 text-xs"><p>{confirm==='commit'?'确认将按 JSON 替换或删除指定键，并保留一份恢复副本。不会自动修改未列出的键。':confirm==='recover'?'确认回滚该中断迁移涉及的键与结构版本；检测到并发修改会拒绝覆盖。':confirm==='restore'?`确认将数据和结构版本从 ${preview?.to_version} 降回 ${preview?.from_version}。迁移后存在任何写入都会拒绝覆盖；恢复副本继续保留。清单版本不会自动修改，普通写入可能被版本准入阻止。`:'确认永久删除此迁移恢复副本。不会删除当前业务数据，但不能再使用该副本恢复。此操作需要独立备份删除授权。'}</p><button disabled={busy} className="mr-3 rounded border px-3 py-2" onClick={()=>void(confirm==='commit'?commit():confirm==='recover'?recover():confirm==='restore'?restore():release())}>确认{confirm==='release'?'删除副本':confirm==='recover'?'恢复':confirm==='restore'?'回退':'迁移'}</button><button disabled={busy} onClick={()=>setConfirm(null)}>取消</button></div>}
  {error&&<p role="alert" className="my-3 break-all text-xs text-red-500">{error}</p>}
 </details>;
}
