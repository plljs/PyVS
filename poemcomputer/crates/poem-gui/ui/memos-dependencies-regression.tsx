import React from 'react';
import { createRoot } from 'react-dom/client';
import { MemorySettings } from './src/components/settings/MemorySettings';
import { useConfigStore } from './src/stores/useConfigStore';
import chinese from './src/locales/zh-CN.json';
import './src/index.css';

let saved: any = {language:'zh-CN',working_directory:'D:/isolated-memos-test',memory_mode:'memos',memory_scheduler:{enabled:false,top_k:5,capacity:30,retention:5,retrieval_interval:300},permission_rules:[],sandbox:{enabled:false}};
let failNext = false;
const calls: any[] = [];
(window as any).__TAURI_INTERNALS__ = {invoke:async (command:string, args:any) => {
  calls.push({command,args:structuredClone(args)});
  if (command === 'gui_load_locale') return chinese;
  if (command === 'get_settings_config') return {config:structuredClone(saved),workspace:'D:/isolated-memos-test',sources:['fixture']};
  if (command === 'get_runtime_projection') return {skills:[],agents:[],permission_rules:[]};
  if (command === 'has_workspace_config') return true;
  if (command === 'get_memos_local_services_status') return {phase:'disabled',error:null,restart_required:Object.values(saved.memory_local_services || {}).some(Boolean),dependencies:['erlang','java','neo4j','postgres','qdrant','rabbitmq','redis'].map(name => ({name,path:`D:/Desktop/PoemAI/poemcli/rust/dist/services/${name}`,available:true,running:false}))};
  if (command === 'patch_settings') {
    if (failNext) {failNext=false;throw new Error('simulated save failure');}
    const services = args.updates.memory_local_services;
    if (services?.neo4j && !services.java) throw new Error('missing Java');
    if (services?.rabbitmq && !services.erlang) throw new Error('missing Erlang');
    const merge = (target:any, patch:any):any => {
      if (!patch || typeof patch !== 'object' || Array.isArray(patch)) return structuredClone(patch);
      const result = {...target}; for (const [key,value] of Object.entries(patch)) result[key] = merge(target?.[key],value); return result;
    };
    saved = merge(saved,args.updates);return {path:"fixture",application:services ? "restart" : "next_query"};
  }
  if (command === 'migrate_memory_records') return 0;
  throw new Error(`Unexpected command: ${command}`);
}};
await useConfigStore.getState().loadConfig();
const root = createRoot(document.getElementById('test-root')!);
let version = 0;
(window as any).memosTest = {saved:() => structuredClone(saved),calls,fail:() => {failNext=true;},reload:async () => {
  useConfigStore.setState({config:null});
  await useConfigStore.getState().loadConfig();
  root.render(<MemorySettings key={++version} />);
}};
root.render(<MemorySettings />);
