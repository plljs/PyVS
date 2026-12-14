import {PluginWorkspaceScope,type PluginWorkspaceToken} from '../../utils/pluginWorkspaceScope';
import {useCallback,useEffect,useRef,useState} from 'react';
import {invoke} from '@tauri-apps/api/core';
import {useConfigStore} from '../../stores/useConfigStore';
import {PluginExecutionDiagnostics} from './PluginExecutionDiagnostics';
interface Inventory {pluginId:string;workspace:string;enabled:boolean;installed:boolean;snapshotToken:string;counts:Record<string,number>;groups:{kind:string;sessionId?:string;currentRevision:boolean;entries:{id:string;title:string}[]}[]}
const labels:Record<string,string>={pages:'插件页面',panels:'会话侧栏面板',cards:'聊天内容卡片',actions:'工作区操作'};
export function PluginContributionManager({pluginId}:{pluginId:string}){
 const [owner,setOwner]=useState(pluginId),[inventory,setInventory]=useState<Inventory|null>(null),[selected,setSelected]=useState<string[]>([]),[busy,setBusy]=useState(false),[message,setMessage]=useState('');
 const workspace=useConfigStore(s=>s.config?.working_directory),sequence=useRef(0);
 const scopeKey=JSON.stringify([pluginId,owner.trim(),workspace??'']);
 const scope=useRef(new PluginWorkspaceScope(scopeKey));scope.current.sync(scopeKey);
 const current=(token:PluginWorkspaceToken)=>scope.current.isCurrent(token,JSON.stringify([pluginId,owner.trim(),useConfigStore.getState().config?.working_directory??'']));
 const request=useRef<object|null>(null);
 const [inventoryOwner,setInventoryOwner]=useState<PluginWorkspaceToken|null>(null);
 const inventoryCurrent=inventoryOwner!==null&&current(inventoryOwner);
 const [messageOwner,setMessageOwner]=useState<PluginWorkspaceToken|null>(null);
 useEffect(()=>{scope.current.mount();return()=>scope.current.unmount();},[]);
 const refresh=useCallback(async(preserveMessage=false)=>{
  const token=scope.current.capture(),serial=++sequence.current;
  if(!current(token))return;setMessageOwner(token);
  const live=()=>serial===sequence.current&&current(token);
  if(!owner.trim()){setInventory(null);setInventoryOwner(null);return;}
  if(!preserveMessage)setMessage('');
  try{const value=await invoke<Inventory>('inspect_plugin_contributions',{pluginId:owner.trim()});if(live()){if(value.pluginId!==owner.trim())throw new Error('Contribution inventory owner mismatch');setInventoryOwner(token);setInventory(value);setSelected([]);}}
  catch(error){if(live())setMessage(previous=>preserveMessage&&previous?previous+'\n'+String(error):String(error));}
 },[owner,workspace,pluginId]);
 useEffect(()=>{setOwner(pluginId);},[pluginId]);
 useEffect(()=>{request.current=null;setBusy(false);setInventory(null);setInventoryOwner(null);setSelected([]);setMessage('');const timer=window.setTimeout(()=>void refresh(),250);return()=>{window.clearTimeout(timer);++sequence.current;};},[refresh]);
 const clear=async()=>{
  if(!inventory||!inventoryOwner||!current(inventoryOwner)||inventory.pluginId!==owner.trim()||inventory.enabled||!selected.length||busy||request.current)return;
  const operation={};request.current=operation;
  const token=inventoryOwner;
  const live=()=>request.current===operation&&current(token);
  let notified=false;const notify=()=>{if(!notified){notified=true;window.dispatchEvent(new CustomEvent('poem-plugin-contributions-cleared',{detail:{pluginId:inventory.pluginId}}));}};
  setMessageOwner(token);setBusy(true);setMessage('');
  try{
   const result=await invoke<{complete:boolean;removed:Record<string,number>;failures:unknown[]}>('clear_plugin_contributions',{pluginId:inventory.pluginId,kinds:selected,snapshotToken:inventory.snapshotToken});
   notify();if(!live())return;
   setMessage(result.complete?`清理完成：${Object.entries(result.removed).map(([kind,count])=>`${labels[kind]} ${count}`).join('，')}`:`部分清理失败，已完成结果保留：${JSON.stringify(result)}`);
   await refresh(true);
  }catch(error){if(live())setMessage(String(error));}
  finally{notify();if(request.current===operation){request.current=null;if(current(scope.current.capture()))setBusy(false);}}
 };
 return <section className="space-y-4" aria-label="插件内容管理"><h2 className="font-semibold">插件持久内容</h2><p className="text-xs opacity-70">禁用仅停止和隐藏内容；卸载默认保留可恢复数据。仅勾选的内容会永久清理，插件业务存储和聊天消息不受影响。</p><div className="flex gap-2"><input placeholder="输入插件 ID，可管理已卸载插件" aria-label="管理内容所属插件 ID" className="themed-input min-w-0 flex-1 rounded border p-2" value={owner} onChange={event=>setOwner(event.target.value)}/><button disabled={busy} onClick={()=>void refresh()}>重新检查</button></div>{inventoryCurrent&&inventory&&<><p className="text-xs">{inventory.installed?(inventory.enabled?'插件正在启用，请先在插件设置中禁用再清理':'插件已禁用'):'插件已卸载，保留内容可清理'} · 当前工作区所有已有会话</p><div className="grid grid-cols-2 gap-3">{Object.entries(labels).map(([kind,label])=><label key={kind} className="flex items-center gap-2 rounded border border-[var(--color-border)] p-3 text-sm"><input type="checkbox" checked={selected.includes(kind)} disabled={busy} onChange={event=>setSelected(current=>event.target.checked?[...current,kind]:current.filter(item=>item!==kind))}/>{label}：{inventory.counts[kind]||0}</label>)}</div><details><summary className="text-xs">检查保存的内容（包含旧版本）</summary>{inventory.groups.map((group,index)=><div key={index} className="my-2 rounded border p-2 text-xs"><strong>{labels[group.kind]}</strong> · {group.currentRevision?'当前版本':'保留版本'} {group.sessionId&&`· 会话 ${group.sessionId}`}<ul>{group.entries.map(entry=><li key={entry.id}>{entry.title} · {entry.id}</li>)}</ul></div>)}</details><button className="rounded border border-red-500 px-3 py-2 text-sm text-red-500 disabled:opacity-40" disabled={busy||inventory.enabled||!selected.length} onClick={()=>void clear()}>永久清理勾选内容</button></>}<PluginExecutionDiagnostics pluginId={owner}/>{messageOwner&&current(messageOwner)&&message&&<pre role="status" className="whitespace-pre-wrap break-all text-xs">{message}</pre>}</section>;
}
