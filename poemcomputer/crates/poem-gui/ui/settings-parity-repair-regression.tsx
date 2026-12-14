import React from 'react';
import {createRoot} from 'react-dom/client';
import {SecuritySettings} from './src/components/settings/SecuritySettings';
import {GeneralSettings} from './src/components/settings/GeneralSettings';
import {useConfigStore} from './src/stores/useConfigStore';
import chinese from './src/locales/zh-CN.json';
import './src/index.css';
let disk:any={api_key:'fixture',base_url:'https://example.invalid',provider:'openai',model:'fixture',language:'zh-CN',theme:'dark',working_directory:'D:/isolated-settings-test',max_tokens:8192,permission_rules:[],sandbox:{enabled:false,allowUnsandboxedCommands:true,failIfUnavailable:false,network:{allowedDomains:['fixture.invalid']}},runtime_preferences:{environment:'native'},attachment_access_restricted:true};
const calls:any[]=[];
function merge(base:any,patch:any):any{if(!patch||typeof patch!=='object'||Array.isArray(patch))return structuredClone(patch);const out={...base};for(const [key,value]of Object.entries(patch))out[key]=key==='sandbox'?structuredClone(value):merge(out[key],value);return out;}
(window as any).__TAURI_INTERNALS__={invoke:async(command:string,args:any)=>{
 calls.push({command,args:structuredClone(args)});
 if(command==='gui_load_locale')return chinese;
 if(command==='get_settings_config')return {config:structuredClone(disk),workspace:'D:/isolated-settings-test',sources:['fixture-project'],has_workspace_config:true};
 if(command==='get_runtime_projection')return {skills:[],agents:[],permission_rules:[]};
 if(command==='get_runtime_environment')return [];
 if(command==='get_storage_status')return {cache_directory:null,entries:[]};
 if(command==='patch_settings'){disk=merge(disk,args.updates);return {path:'fixture-project',application:'next_query'};}
 throw new Error(command);
}};
await useConfigStore.getState().loadConfig();
(window as any).settingsTest={saved:()=>structuredClone(disk),calls,store:useConfigStore,reload:()=>useConfigStore.getState().loadConfig()};
createRoot(document.getElementById('test-root')!).render(<><SecuritySettings/><GeneralSettings/></>);
