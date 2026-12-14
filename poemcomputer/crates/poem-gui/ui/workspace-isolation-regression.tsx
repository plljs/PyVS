import React from 'react';
import {createRoot} from 'react-dom/client';
import {Sidebar} from './src/components/sidebar/Sidebar';
import {WorkspaceTabs} from './src/components/layout/WorkspaceTabs';
import {InputComposer} from './src/components/input/InputComposer';
import {GeneralSettings} from './src/components/settings/GeneralSettings';
import {usePanelStreaming} from './src/hooks/usePanelStreaming';
import {usePanelStore} from './src/stores/usePanelStore';
import {useSessionStore} from './src/stores/useSessionStore';
import {useMessageStore} from './src/stores/useMessageStore';
import {useConfigStore} from './src/stores/useConfigStore';
import chinese from './src/locales/zh-CN.json';
import './src/index.css';
const backend:any[]=[];const callbacks=new Map<number,Function>();const listeners=new Map<string,number>();const calls:any[]=[];let clock=0,callbackId=0,created=0;
let disk:any={working_directory:'D:/fixture-install',default_work_directory:'D:/fixture-work',language:'zh-CN',theme:'dark',api_key:'fixture',base_url:'https://fixture.invalid',provider:'openai',model:'fixture',max_tokens:8192,sandbox:{},runtime_preferences:{},permission_rules:[],appearance:{},agents:[],skills:[]};
const emit=(payload:any)=>callbacks.get(listeners.get('query-event')!)?.({payload});
(window as any).__TAURI_INTERNALS__={transformCallback:(callback:Function)=>{callbacks.set(++callbackId,callback);return callbackId;},invoke:async(command:string,args:any)=>{
 calls.push({command,args});
 if(command==='plugin:event|listen'){listeners.set(args.event,args.handler);return args.handler;}
 if(command==='plugin:event|unlisten'){listeners.delete(args.event);return;}
 if(command==='gui_load_locale')return chinese;
 if(command==='get_settings_config')return {config:structuredClone(disk),workspace:disk.working_directory,sources:['fixture-user']};
 if(command==='get_runtime_projection')return {skills:[],agents:[],permission_rules:[]};
 if(command==='patch_settings'){Object.assign(disk,args.updates);return {path:'fixture-user',application:'next_query'};}
 if(command==='get_storage_status')return {cache_directory:null,entries:[]};
 if(['get_runtime_environment','get_all_agent_status','list_api_profiles','list_prompt_templates','list_gui_slash_commands'].includes(command))return [];
 if(command==='begin_session_selection')return ++clock;
 if(command==='list_sessions')return structuredClone(backend.map(({messages,...record})=>({...record,message_count:messages.length})));
 if(command==='create_session'){const id=`fixture-${++created}`;const session={id,title:'新对话',message_count:0,status:'active',created_at:new Date().toISOString(),updated_at:new Date().toISOString(),working_directory:args.workingDirectory||`${disk.default_work_directory}/${id}`,messages:[]};backend.push(session);return structuredClone(session);}
 if(command==='switch_session')return structuredClone(backend.find(item=>item.id===args.sessionId));
 if(command==='get_session_messages_by_id')return structuredClone(backend.find(item=>item.id===args.sessionId)?.messages||[]);
 if(command==='process_query'){
  const session=backend.find(item=>item.id===args.sessionId);session.title=args.prompt;session.messages=[{id:args.userMessageId,role:'user',content:args.prompt,status:'complete'},{id:args.assistantMessageId,role:'assistant',content:'',status:'streaming'}];emit({type:'started',sessionId:session.id});
  return await new Promise(resolve=>{setTimeout(()=>emit({type:'content_delta',sessionId:session.id,delta:'原会话持续输出'}),100);setTimeout(()=>{session.messages[1].content='原会话持续输出';session.messages[1].status='complete';emit({type:'finished',sessionId:session.id});resolve('原会话持续输出');},900);});
 }
 if(command==='flush_session'||command==='clear_session_selection')return true;
 return null;
}};
await useConfigStore.getState().loadConfig();
(window as any).workspaceTest={ready:()=>listeners.has('query-event'),calls,backend,state:()=>({panelSessions:usePanelStore.getState().panels.filter(panel=>!panel.detached).map(panel=>panel.sessionId),current:useSessionStore.getState().currentSession?.id,panel:usePanelStore.getState().getActivePanel()?.sessionId,sessions:useSessionStore.getState().sessions,messages:useMessageStore.getState().messages}),open:(id:string)=>usePanelStore.getState().openSession(id),saved:()=>disk,reload:()=>useConfigStore.getState().loadConfig()};
function Harness(){usePanelStreaming();const selected=useSessionStore(state=>state.currentSession?.id);React.useEffect(()=>{if(selected)void usePanelStore.getState().ensurePanelForSession(selected)},[selected]);const messages=useMessageStore(state=>state.messages);return <div style={{display:'flex',minHeight:'100vh'}}><div data-testid="sidebar"><Sidebar/></div><main style={{flex:1,padding:20}}><WorkspaceTabs/><pre data-testid="messages">{messages.map(message=>message.content).join('\n')}</pre><InputComposer/><details open style={{marginTop:40}}><summary>设置</summary><GeneralSettings/></details></main></div>;}
createRoot(document.getElementById('test-root')!).render(<Harness/>);
