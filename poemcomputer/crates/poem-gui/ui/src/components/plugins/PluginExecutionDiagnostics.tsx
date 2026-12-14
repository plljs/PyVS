import {PluginWorkspaceScope,type PluginWorkspaceToken} from '../../utils/pluginWorkspaceScope';
import {useCallback,useEffect,useRef,useState} from 'react';
import {invoke} from '@tauri-apps/api/core';
import {useConfigStore} from '../../stores/useConfigStore';
interface Entry {id:string;request:string;method:string;started_ms:number;duration_ms:number;outcome:'succeeded'|'failed'|'outcome_unknown'|'cancelled'}
export function PluginExecutionDiagnostics({pluginId}:{pluginId:string}){
 const [entries,setEntries]=useState<Entry[]>([]),[error,setError]=useState(''),[busy,setBusy]=useState(false),[token,setToken]=useState(''),[resetConfirm,setResetConfirm]=useState(false);
 const workspace=useConfigStore(s=>s.config?.working_directory),sequence=useRef(0);
 const scopeKey=JSON.stringify([pluginId.trim(),workspace??'']);
 const context=useRef(new PluginWorkspaceScope(scopeKey));context.current.sync(scopeKey);
 const pluginRef=useRef(pluginId);pluginRef.current=pluginId;
 const current=(owner:PluginWorkspaceToken)=>context.current.isCurrent(owner,JSON.stringify([pluginId.trim(),useConfigStore.getState().config?.working_directory??'']));
 const [viewOwner,setViewOwner]=useState<PluginWorkspaceToken|null>(null),[errorOwner,setErrorOwner]=useState<PluginWorkspaceToken|null>(null);
 const operation=useRef<object|null>(null);
 const visibleEntries=viewOwner&&current(viewOwner)?entries:[];
 const visibleError=errorOwner&&current(errorOwner)?error:'';
 useEffect(()=>{context.current.mount();const stop=useConfigStore.subscribe((state,previous)=>{if(state.config?.working_directory!==previous.config?.working_directory){context.current.sync(JSON.stringify([pluginRef.current.trim(),state.config?.working_directory??'']));setEntries([]);setToken('');setResetConfirm(false);setError('');}});return()=>{stop();context.current.unmount();};},[]);
 const refresh=useCallback(async()=>{
  const owner=context.current.capture(),serial=++sequence.current;
  const live=()=>sequence.current===serial&&current(owner);
  if(!current(owner))return;setError('');setResetConfirm(false);
  if(!pluginId.trim()){setEntries([]);setViewOwner(null);setToken('');return;}
  try{const result=await invoke<{entries:Entry[];workspaceToken:string}>('list_plugin_execution_diagnostics',{pluginId:pluginId.trim()});if(live()){setViewOwner(owner);setEntries(result.entries);setToken(result.workspaceToken);}}
  catch(error){if(live()){setErrorOwner(owner);setError(String(error));setEntries([]);setToken('');}}
 },[pluginId,workspace]);
 useEffect(()=>{operation.current=null;setViewOwner(null);setErrorOwner(null);setEntries([]);setToken('');setBusy(false);setResetConfirm(false);void refresh();return()=>{++sequence.current;};},[refresh]);
 const clear=async(all=false)=>{
  if(operation.current||busy||all&&(!resetConfirm||!errorOwner||!current(errorOwner))||!all&&(!viewOwner||!current(viewOwner)||!token||!pluginId.trim()))return;
  const owner=context.current.capture(),request={};operation.current=request;++sequence.current;
  const live=()=>operation.current===request&&current(owner);
  setBusy(true);
  try{await invoke(all?'reset_all_plugin_execution_diagnostics':'clear_plugin_execution_diagnostics',all?{}:{pluginId:pluginId.trim(),workspaceToken:token});if(live()){setResetConfirm(false);await refresh();}}
  catch(error){if(live()){setErrorOwner(owner);setError(String(error));}}
  finally{if(operation.current===request){operation.current=null;if(current(context.current.capture()))setBusy(false);}}
 };
 const download=()=>{if(operation.current||busy||!viewOwner||!current(viewOwner)||!entries.length)return;const blob=new Blob([JSON.stringify({version:1,pluginId:pluginId.trim(),workspace:workspace??'',entries},null,2)],{type:'application/json'});const url=URL.createObjectURL(blob);const a=document.createElement('a');a.href=url;a.download='plugin-execution-diagnostics.json';a.click();window.setTimeout(()=>URL.revokeObjectURL(url),1000);};
 return <details className="rounded border border-[var(--color-border)] p-3"><summary>执行诊断</summary><p className="my-2 text-xs opacity-70">当前工作区近 7 天的宿主请求结果，全局最多保留 2048 条。高负载时可能跳过诊断，不影响操作结果；失败的有副作用请求保守显示结果未知，请先检查实际状态。仅记录方法、耗时、结果和请求哈希，不记录聊天、参数、返回内容或原始错误。重启后仍可查看；七天清理在读取或下一次写入时落盘，软件未运行时不主动清理；进程异常退出前未完成的请求不在此记录中。</p><div className="flex gap-3 text-sm"><button disabled={busy||!pluginId.trim()} onClick={()=>void refresh()}>刷新</button><button disabled={busy||!visibleEntries.length} onClick={download}>导出 JSON</button><button disabled={busy||!token||!viewOwner||!current(viewOwner)} onClick={()=>void clear()}>清空此插件诊断</button></div>{visibleError&&<div role="alert" className="mt-2 text-xs text-red-500"><p className="break-all">{visibleError}</p><label className="mt-2 block"><input type="checkbox" checked={resetConfirm} onChange={e=>setResetConfirm(e.target.checked)}/> 确认丢弃所有工作区和插件的执行诊断以重置历史（不影响业务数据）</label><button disabled={!resetConfirm||busy} onClick={()=>void clear(true)}>重置全部诊断</button></div>}<div className="mt-3 max-h-72 overflow-auto">{!visibleEntries.length?<p className="text-xs opacity-70">暂无执行记录</p>:<table className="w-full text-left text-xs"><thead><tr><th>时间</th><th>方法</th><th>结果</th><th>耗时</th></tr></thead><tbody>{visibleEntries.map(e=><tr key={e.id} title={`请求哈希：${e.request}`}><td className="py-1">{new Date(e.started_ms).toLocaleString()}</td><td>{e.method}</td><td>{e.outcome==='succeeded'?'成功':e.outcome==='outcome_unknown'?'结果未知':e.outcome==='cancelled'?'已取消':'失败'}</td><td>{e.duration_ms} ms</td></tr>)}</tbody></table>}</div></details>;
}
