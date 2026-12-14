import {useState,useEffect,useRef} from 'react';
import {invoke} from '@tauri-apps/api/core';
import {useI18n} from '../../i18n';
interface Policy {version:number;keys:Record<string,string>;revokedKeys:string[];revokedPackages:string[];revokedSources:string[]}
interface Snapshot {revision:string;policy:Policy|null;error?:string}
const empty:Policy={version:1,keys:{},revokedKeys:[],revokedPackages:[],revokedSources:[]};
export function PluginSourcePolicy(){
 const {t}=useI18n();
 const [snapshot,setSnapshot]=useState<Snapshot|null>(null),[text,setText]=useState(''),[busy,setBusy]=useState(false),[message,setMessage]=useState(''),[repair,setRepair]=useState(false);
 const [publicKey,setPublicKey]=useState('');
 const operation=useRef<object|null>(null),mounted=useRef(true);
 useEffect(()=>{mounted.current=true;return()=>{mounted.current=false;operation.current=null;};},[]);
 const run=async(action:(current:()=>boolean)=>Promise<void>)=>{
  if(operation.current||!mounted.current)return;
  const owner={};operation.current=owner;
  const current=()=>mounted.current&&operation.current===owner;
  setBusy(true);setMessage('');
  try{await action(current);}catch(error){if(current())setMessage(String(error));}
  finally{if(operation.current===owner){operation.current=null;if(mounted.current)setBusy(false);}}
 };
 const load=()=>run(async current=>{const value=await invoke<Snapshot>('inspect_plugin_source_policy');if(current()){setSnapshot(value);setText(JSON.stringify(value.policy||empty,null,2));setRepair(false);}});
 const save=()=>{if(!snapshot)return;return run(async current=>{const policy:Policy=JSON.parse(text);const value=await invoke<Snapshot>('save_plugin_source_policy',{revision:snapshot.revision,policy,confirmRepair:repair});if(current()){setSnapshot(value);setText(JSON.stringify(value.policy,null,2));setRepair(false);setMessage(t('plugins.sourcePolicy.saved'));}});};
 const pinKey=()=>{if(!snapshot)return;return run(async current=>{
  const key=publicKey.trim().toLowerCase();
  if(!/^[0-9a-f]{64}$/.test(key))throw new Error(t('plugins.sourcePolicy.invalidKey'));
  const bytes=Uint8Array.from(key.match(/../g)!,part=>parseInt(part,16));
  const digest=await crypto.subtle.digest('SHA-256',bytes);
  const fingerprint=Array.from(new Uint8Array(digest),byte=>byte.toString(16).padStart(2,'0')).join('');
  if(!current())return;
  const policy:Policy=JSON.parse(text);
  policy.keys={...policy.keys,[fingerprint]:key};
  const value=await invoke<Snapshot>('save_plugin_source_policy',{revision:snapshot.revision,policy,confirmRepair:repair});
  if(current()){setSnapshot(value);setText(JSON.stringify(value.policy,null,2));setRepair(false);setPublicKey('');setMessage(t('plugins.sourcePolicy.pinned',{fingerprint}));}
 });};
 return <details className="rounded border p-3"><summary>{t('plugins.sourcePolicy.title')}</summary>
  <p className="my-3 text-xs opacity-70">{t('plugins.sourcePolicy.description')}</p>
  <button disabled={busy} onClick={()=>void load()}>{t('plugins.sourcePolicy.load')}</button>
  {snapshot&&<div className="mt-3 space-y-2">
   {snapshot.error&&<><p role="alert" className="text-xs text-red-500">{snapshot.error}</p><label className="text-xs"><input type="checkbox" checked={repair} onChange={e=>setRepair(e.target.checked)}/>{t('plugins.sourcePolicy.repair')}</label></>}
   <label className="block text-xs">{t('plugins.sourcePolicy.key')}<input aria-label={t('plugins.sourcePolicy.key')} className="themed-input mt-1 w-full rounded border p-2 font-mono" value={publicKey} onChange={event=>setPublicKey(event.target.value)} disabled={busy} placeholder={t('plugins.sourcePolicy.placeholder')}/></label>
   <button disabled={busy||!publicKey.trim()||!!snapshot.error&&!repair} onClick={()=>void pinKey()}>{t('plugins.sourcePolicy.pin')}</button>
   <p className="text-xs opacity-70">{t('plugins.sourcePolicy.trust')}</p>
   <textarea aria-label={t('plugins.sourcePolicy.json')} className="themed-input h-64 w-full rounded border p-2 font-mono text-xs" value={text} onChange={e=>setText(e.target.value)} disabled={busy}/>
   <button disabled={busy||!!snapshot.error&&!repair} onClick={()=>void save()}>{t('plugins.sourcePolicy.save')}</button>
  </div>}{message&&<p role="status" className="mt-2 break-all text-xs">{message}</p>}</details>;
}
