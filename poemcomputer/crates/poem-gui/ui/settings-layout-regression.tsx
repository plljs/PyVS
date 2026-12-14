import {useSessionStore} from './src/stores/useSessionStore';
import React from 'react';
import {createRoot} from 'react-dom/client';
import {SettingsModal} from './src/components/settings/SettingsModal';
import {useConfigStore} from './src/stores/useConfigStore';
import chinese from './src/locales/zh-CN.json';
import './src/index.css';

// Isolated backend fixture: UI regression never reads or writes real user configuration.
let disk:any={api_key:'fixture',base_url:'https://example.invalid',provider:'openai',model:'fixture',language:'zh-CN',theme:'dark',working_directory:'D:/isolated-settings-test',max_tokens:8192,permission_rules:[],sandbox:{enabled:false,allowUnsandboxedCommands:true,failIfUnavailable:false,network:{allowedDomains:['fixture.invalid']}},runtime_preferences:{environment:'native'},attachment_access_restricted:true};
let profiles:any[]=[{id:'legacy',name:'Legacy incomplete provider',api_key:'',base_url:'https://example.invalid',provider:'openai',model:'fixture',models:['fixture'],kind:'text',max_tokens:8192}];
let templates:any[]=[];
const createdAgents:any[]=[];
let permissionRules:any[]=[];
const faults={profile:false,patch:false};
const calls:any[]=[];
function merge(base:any,patch:any):any{if(!patch||typeof patch!=='object'||Array.isArray(patch))return structuredClone(patch);const out={...base};for(const [key,value]of Object.entries(patch))out[key]=key==='sandbox'?structuredClone(value):merge(out[key],value);return out;}
(window as any).__TAURI_INTERNALS__={invoke:async(command:string,args:any)=>{
 calls.push({command,args:structuredClone(args)});
 if(command==='gui_load_locale')return chinese;
 if(command==='list_agents')return createdAgents;
 if(command==='list_agent_configs')return [];
 if(command==='get_all_agent_status'||command==='list_tasks')return [];
 if(command==='get_agent_snapshot')return {total_workers:0,active_workers:0,completed_tasks:0,failed_tasks:0};
 if(command==='save_created_agent'){createdAgents.push({...args.draft,id:args.draft.agent_type,name:args.draft.agent_type,can_delete:true});return;}
 if(command==='list_api_profiles')return structuredClone(profiles);
 if(command==='save_api_profile'){if(faults.profile)throw new Error('fixture profile save failure');const saved={...args.profile,id:args.profile.id||'fixture-new'};profiles=[saved];return structuredClone(saved);}
 if(command==='activate_api_profile'){const profile=profiles.find(profile=>profile.id===args.id);disk=merge(disk,profile);return structuredClone(disk);}
 if(command==='list_prompt_templates')return structuredClone(templates);
 if(command==='save_prompt_template'){templates=[args.template];return;}
 if(command==='list_available_permission_tools')return [{name:'Read',category:'file',behavior:'ask',default_behavior:'ask'}];
 if(command==='list_global_permission_rules')return structuredClone(permissionRules);
 if(command==='list_terminal_rule_projects')return [{path:'D:/isolated-settings-test',exists:true,rule_count:0,current:true,trusted:true}];
 if(command==='migrate_legacy_terminal_rules_to_current_project')return {found:0,moved:0,target:null};
 if(command==='list_project_terminal_rules')return [];
 if(command==='list_project_permission_rules')return [];
 if(command==='validate_project_path')return args.path;
 if(command==='trust_project')return;
 if(command==='list_permission_presets')return ['ask_external','risk_only','full_access'].map(id=>({id,name:'',description:'',level:id,builtin:true}));
 if(command==='save_global_permission_rules'){permissionRules=args.rules;return;}
 if(command==='get_permission_preset'||command==='get_global_permission_preset')return null;
 if(command==='get_memos_local_services_status')return {phase:'stopped',restart_required:false,dependencies:[]};
 if(command==='get_settings_config')return {config:structuredClone(disk),workspace:'D:/isolated-settings-test',sources:['fixture-project'],has_workspace_config:true};
 if(command==='get_runtime_projection')return {skills:[],agents:[],permission_rules:[]};
 if(command==='inspect_poemai_cache')return {root_path:'fixture',exists:true,poem_root_path:'fixture-project',poem_exists:true,session_count:0,total_transcript_bytes:0,total_task_count:0,total_tool_result_count:0,poem_entries:[],sessions:[]};
 if(command==='list_plugin_catalog')return {items:[],diagnostics:[]};
 if(command==='get_plugin_marketplace_config')return {url:'',public_key:''};
 if(command==='get_runtime_environment')return [];
 if(command==='get_storage_status')return {cache_directory:null,entries:[]};
 if(command==='patch_settings'){if(faults.patch)throw new Error('fixture patch save failure');disk=merge(disk,args.updates);return {path:'fixture-project',application:'next_query'};}
 throw new Error(command);
}};
await useConfigStore.getState().loadConfig();
(window as any).settingsTest={saved:()=>structuredClone(disk),calls,faults,createdAgents,sessions:useSessionStore,profiles:()=>structuredClone(profiles),templates:()=>structuredClone(templates),rules:()=>structuredClone(permissionRules),store:useConfigStore,reload:()=>useConfigStore.getState().loadConfig()};
function Harness(){const [open,setOpen]=React.useState(true);return open?<SettingsModal onClose={()=>setOpen(false)}/>:<button onClick={()=>setOpen(true)}>Open settings</button>}
createRoot(document.getElementById('test-root')!).render(<Harness/>);
