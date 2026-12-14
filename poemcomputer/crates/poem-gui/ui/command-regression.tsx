import React from 'react';
import { createRoot } from 'react-dom/client';
import { InputComposer } from './src/components/input/InputComposer';
import { useConfigStore } from './src/stores/useConfigStore';
import { useSessionStore } from './src/stores/useSessionStore';
import { useMessageStore } from './src/stores/useMessageStore';
import chinese from './src/locales/zh-CN.json';
import './src/index.css';
const calls: any[] = []; const prompts: string[] = [];
const sessions = ['current','restored'].map(id => ({id, title:id, message_count:2, created_at:'2026-10-06',updated_at:'2026-10-06',working_directory:'D:/test'}));
const saved: any = {language:'zh-CN',provider:'test',model:'test',api_key:'test',working_directory:'D:/test',agents:[],skills:[],permission_rules:[]};
(window as any).__TAURI_INTERNALS__ = { invoke: async (command: string, args: any) => {
 calls.push({command,args});
 if (command === 'gui_load_locale') return chinese;
 if (command === 'list_gui_slash_commands') return ['goal','compose','resume','config','model','sandbox','mcp','tasks','clear','help'].map(name=>({name,description:name,aliases:name === 'resume' ? ['continue'] : []}));
 if (command === 'get_base_config') return saved;
 if (command === 'get_runtime_projection') return {skills:[],agents:[],permission_rules:[]};
 if (command === 'has_workspace_config') return true;
 if (command === 'list_sessions') return sessions;
 if (command === 'list_api_profiles') return [];
 if (command === 'get_session_messages_by_id') return [{id:'message',role:'user',content:'preserved history',status:'complete'}];
 if (command === 'execute_gui_slash_command') {
  if (args.command === 'resume') return {output:'restored',sessionId:'restored',refreshMessages:true};
  if (args.command === 'goal' && args.args.startsWith('start')) return {output:'active',refreshMessages:true,followUpPrompt:'execute actual goal'};
  return {output:'executed',refreshMessages:true};
 }
 return null;
}};
useConfigStore.setState({config:saved}); useSessionStore.setState({currentSession:sessions[0] as any,sessions:sessions as any});
useMessageStore.setState({sendMessage:async (prompt:string)=>{prompts.push(prompt);},loadMessages:async()=>{},messages:[]});
(window as any).commandTest = {calls,prompts,current:()=>useSessionStore.getState().currentSession?.id,noApi:()=>useConfigStore.setState({config:{...saved,api_key:''}}),querying:(value:boolean)=>useMessageStore.setState({isQuerying:value})};
createRoot(document.getElementById('test-root')!).render(<InputComposer/>);
