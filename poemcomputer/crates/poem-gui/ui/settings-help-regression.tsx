import React from 'react';
import {CacheSettings} from './src/components/settings/CacheSettings';
import {WorkingDirectoryDialog} from './src/components/common/WorkingDirectoryDialog';
import {PluginMarketplaceModal} from './src/components/common/PluginMarketplaceModal';
import {createRoot} from 'react-dom/client';
import {SecuritySettings} from './src/components/settings/SecuritySettings';
import {GeneralSettings} from './src/components/settings/GeneralSettings';
import {useConfigStore} from './src/stores/useConfigStore';
import chinese from './src/locales/zh-CN.json';
import './src/index.css';
import {AppearanceSettings} from './src/components/settings/AppearanceSettings';
import {MemorySettings} from './src/components/settings/MemorySettings';
import {LanguageSettings} from './src/components/settings/LanguageSettings';
import {ApiSettings} from './src/components/settings/ApiSettings';

let disk:any={api_key:'fixture',base_url:'https://example.invalid',provider:'openai',model:'fixture',language:'zh-CN',theme:'dark',working_directory:'D:/isolated-settings-test',max_tokens:8192,permission_rules:[],sandbox:{enabled:false,allowUnsandboxedCommands:true,failIfUnavailable:false,network:{allowedDomains:['fixture.invalid']}},runtime_preferences:{environment:'native'},attachment_access_restricted:true};
const calls:any[]=[];
function merge(base:any,patch:any):any{if(!patch||typeof patch!=='object'||Array.isArray(patch))return structuredClone(patch);const out={...base};for(const [key,value]of Object.entries(patch))out[key]=key==='sandbox'?structuredClone(value):merge(out[key],value);return out;}
(window as any).__TAURI_INTERNALS__={invoke:async(command:string,args:any)=>{
 calls.push({command,args:structuredClone(args)});
 if(command==='gui_load_locale')return chinese;
 if(command==='get_settings_config')return {config:structuredClone(disk),workspace:'D:/isolated-settings-test',sources:['fixture-project'],has_workspace_config:true};
 if(command==='get_runtime_projection')return {skills:[],agents:[],permission_rules:[]};
 if(command==='inspect_poemai_cache')return {root_path:'fixture',exists:true,poem_root_path:'fixture-project',poem_exists:true,session_count:0,total_transcript_bytes:0,total_task_count:0,total_tool_result_count:0,poem_entries:[],sessions:[]};
 if(command==='list_plugin_catalog')return {items:[],diagnostics:[]};
 if(command==='get_plugin_marketplace_config')return {url:'',public_key:''};
 if(command==='get_runtime_environment')return [];
 if(command==='get_storage_status')return {cache_directory:null,entries:[]};
 if(command==='patch_settings'){disk=merge(disk,args.updates);return {path:'fixture-project',application:'next_query'};}
 throw new Error(command);
}};
await useConfigStore.getState().loadConfig();
(window as any).settingsTest={saved:()=>structuredClone(disk),calls,store:useConfigStore,reload:()=>useConfigStore.getState().loadConfig()};
function Harness(){const [tab,setTab]=React.useState('general');(window as any).settingsTest.navigate=setTab;return <main style={{padding:24,maxWidth:1000,margin:'auto'}}><nav style={{display:'flex',gap:12,marginBottom:20}}>{['general','security','appearance','memory','language','api','cache','directory','plugins'].map(name=><button key={name} type="button" onClick={()=>setTab(name)}>{name}</button>)}</nav><div data-testid="settings-panel">{tab==='general'?<GeneralSettings/>:tab==='security'?<SecuritySettings/>:tab==='appearance'?<AppearanceSettings/>:tab==='memory'?<MemorySettings/>:tab==='language'?<LanguageSettings/>:tab==='api'?<ApiSettings/>:tab==='cache'?<CacheSettings/>:tab==='directory'?<WorkingDirectoryDialog title="选择工作目录" allowEmpty onCancel={()=>setTab('general')} onConfirm={()=>setTab('general')}/>:<PluginMarketplaceModal onClose={()=>setTab('general')}/>}</div></main>}
createRoot(document.getElementById('test-root')!).render(<Harness/>);
