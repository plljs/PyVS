import React from 'react';
import {createRoot} from 'react-dom/client';
import {Sidebar} from './src/components/sidebar/Sidebar';
import {WorkspaceTabs} from './src/components/layout/WorkspaceTabs';
import {usePanelStreaming} from './src/hooks/usePanelStreaming';
import {usePanelStore} from './src/stores/usePanelStore';
import {useSessionStore} from './src/stores/useSessionStore';
import {useMessageStore} from './src/stores/useMessageStore';
import {useConfigStore} from './src/stores/useConfigStore';
import chinese from './src/locales/zh-CN.json';
import './src/index.css';
const backend:any[]=[];const callbacks=new Map<number,Function>();const listeners=new Map<string,number>();let clock=0,callbackId=0,created=0;
(window as any).__TAURI_INTERNALS__={transformCallback:(callback:Function)=>{callbacks.set(++callbackId,callback);return callbackId;},invoke:async(command:string,args:any)=>{
 if(command==='plugin:event|listen'){listeners.set(args.event,args.handler);return args.handler;}
 if(command==='plugin:event|unlisten'){listeners.delete(args.event);return;}
 if(command==='gui_load_locale')return chinese;
 if(command==='begin_session_selection')return ++clock;
 if(command==='get_all_agent_status')return [];
 if(command==='list_sessions')return structuredClone(backend);
 if(command==='create_session'){const session={id:`fixture-${++created}`,title:'新对话',message_count:0,status:'active',created_at:new Date().toISOString(),updated_at:new Date().toISOString(),working_directory:'D:/isolated-sidebar-test'};backend.push(session);return structuredClone(session);}
 if(command==='switch_session')return structuredClone(backend.find(item=>item.id===args.sessionId));
 if(command==='get_session_messages_by_id')return [];
 if(command==='flush_session'||command==='clear_session_selection')return true;
 return null;
}};
useConfigStore.setState({config:{working_directory:'D:/isolated-sidebar-test',language:'zh-CN',theme:'dark',agents:[],skills:[]} as any});
function persistAndStart(){const id=usePanelStore.getState().getActivePanel()?.sessionId;const session=backend.find(item=>item.id===id);if(!session)throw Error('no bound session');session.title='侧栏首条消息回归';session.message_count=2;session.updated_at=new Date().toISOString();useMessageStore.setState({messages:[{id:'fixture-user',role:'user',content:session.title,timestamp:Date.now(),status:'complete'},{id:'fixture-assistant',role:'assistant',content:'正在生成的内容',timestamp:Date.now(),status:'streaming'}],isQuerying:true});callbacks.get(listeners.get('query-event')!)?.({payload:{type:'started',sessionId:id}});}
(window as any).sidebarTest={ready:()=>listeners.has('query-event'),state:()=>({sessions:useSessionStore.getState().sessions,current:useSessionStore.getState().currentSession?.id,panel:usePanelStore.getState().getActivePanel()?.sessionId,messages:useMessageStore.getState().messages,isQuerying:useMessageStore.getState().isQuerying}),refresh:()=>useSessionStore.getState().refreshSessions()};
function Harness(){usePanelStreaming();return <div style={{display:'flex',height:'100vh'}}><div data-testid="sidebar"><Sidebar/></div><main style={{flex:1}}><WorkspaceTabs/><button onClick={persistAndStart}>模拟后端保存首条消息并开始生成</button></main></div>;}
createRoot(document.getElementById('test-root')!).render(<Harness/>);
