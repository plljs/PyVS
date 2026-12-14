import { useState } from 'react';
import { createRoot } from 'react-dom/client';
import { CollapsibleToolResult } from './src/components/conversation/CollapsibleContent';
import { formatToolCode } from './src/components/common/ToolCodeBlock';
import { initializeI18n } from './src/i18n';
import { useConfigStore } from './src/stores/useConfigStore';
import chinese from './src/locales/zh-CN.json';
import english from './src/locales/en-US.json';
import './src/index.css';

const assertions: string[] = [];
const check = (label: string, condition: unknown) => { if (!condition) throw new Error(label); assertions.push(label); };
const object = { value: false, empty: '', count: 0, nothing: null, unicode: '中文 <script>安全文本</script>' };
check('complete JSON formatting', formatToolCode(JSON.stringify(object)).code === JSON.stringify(object, null, 2));
check('double encoded JSON', formatToolCode(JSON.stringify(JSON.stringify(object))).code === JSON.stringify(object, null, 2));
check('JSON fences', formatToolCode('```json\n'+JSON.stringify(object)+'\n```').language === 'json');
for (const source of ['leading text {"foo":1}', '{"foo":', 'null', 'let code = "<div>";', '']) check('preserve source '+source, formatToolCode(source).code === source);
const path = 'C:/workspace/src/main.rs';
const oldFile = '#[test]\nfn old_name() {\n    let text = "before";\n}\n';
const result = {filePath:path, originalFile:oldFile, oldString:'old_name', newString:'new_name'};
const entries = [
  {entry_index:20,role:'assistant',kind:'tool_use',tool_name:'Sleep',tool_use_id:'sleep-1',text:'{"duration_ms":1000}',offset_chars:0,total_chars:20,truncated:false},
  {entry_index:21,role:'user',kind:'tool_result',tool_use_id:'sleep-1',is_error:false,text:'Slept for\n1000ms.',offset_chars:0,total_chars:17,truncated:false},
  {entry_index:22,role:'assistant',kind:'tool_use',tool_name:'Edit',tool_use_id:'edit-1',text:JSON.stringify({file_path:path,old_string:'old_name',new_string:'new_name'}),offset_chars:0,truncated:false},
  {entry_index:23,role:'user',kind:'tool_result',tool_use_id:'edit-1',is_error:false,text:JSON.stringify(result),offset_chars:0,truncated:false},
  {entry_index:24,role:'user',kind:'tool_result',tool_name:'Edit',tool_use_id:'edit-failed',is_error:true,text:'Permission denied',offset_chars:0,truncated:false},
  {entry_index:25,role:'user',kind:'tool_result',tool_name:'Edit',tool_use_id:'edit-partial',is_error:false,text:JSON.stringify(result),offset_chars:120,total_chars:5000,truncated:true},
  {entry_index:26,role:'assistant',kind:'text',text:'请将 <script>alert(1)</script> 作为原始文本展示。',offset_chars:0,truncated:false},
];
const conversation = {scope:'native_scoped_agent_conversation',agent_id:'tool-test-worker',session_id:'fixture',status:'completed',available:true,snapshot_id:'snapshot-1',total_entries:57,entries,has_more:true,next_cursor:27,next_offset_chars:0,observation:'retained original metadata'};
const longOutput = Array.from({length:1200}, (_,index) => `line ${index+1} ${index === 0 ? 'long-content-'.repeat(80) : ''}`).join('\n');
const cases = {
  conversation: {toolName:'ReadAgentConversation',input:{agent_id:'tool-test-worker',cursor:20,limit:40,max_chars:14000},result:JSON.stringify(conversation)},
  envelope: {toolName:'ReadAgentConversation',result:{content:[{type:'text',text:JSON.stringify(conversation)}]}},
  empty: {toolName:'ReadAgentConversation',result:{...conversation,entries:[],has_more:false,available:false}},
  json: {toolName:'CustomTool',result:JSON.stringify(object)},
  read: {toolName:'Read',result:{type:'text',file:{filePath:path,startLine:5270,numLines:4,totalLines:6000,content:oldFile}}},
  shell: {toolName:'Shell',input:{command:'Write-Output "hello"'},result:{stdout:JSON.stringify(object),stderr:'',exit_code:0}},
  write: {toolName:'Write',input:{file_path:path,content:oldFile},result:{filePath:path,originalFile:null,content:oldFile}},
  long: {toolName:'CustomTool',result:longOutput},
  failed: {toolName:'ReadAgentConversation',result:'Service unavailable'},
  edit: {toolName:'Edit',result},
};
(window as any).__TAURI_INTERNALS__ = {invoke:async (command:string,args:any) => {
  if (command === 'gui_load_locale') return args.locale === 'en-US' ? english : chinese;
  if (command === 'write_clipboard_text') { (window as any).copiedCode = args.text; return; }
  return [];
}};
useConfigStore.setState({config:{language:'zh-CN'} as any});
await initializeI18n('zh-CN');
function Harness() {
  const [sample,setSample] = useState<keyof typeof cases>('conversation');
  const data = cases[sample];
  (window as any).toolCodeTest = {assertions,longOutput,raw:JSON.stringify(conversation,null,2),sample:setSample,
    theme:(theme:string) => {document.documentElement.dataset.theme=theme;document.documentElement.classList.toggle('dark',theme==='dark');},
    language:(language:string) => useConfigStore.setState({config:{language} as any})};
  return <main className="message-item" style={{maxWidth:860,width:'100%',margin:'24px auto',padding:20}}>
    <CollapsibleToolResult key={sample} {...data} status={sample==='failed'?'error':'complete'} isError={sample==='failed'} expandSignal={1}/>
  </main>;
}
createRoot(document.getElementById('root')!).render(<Harness/>);
