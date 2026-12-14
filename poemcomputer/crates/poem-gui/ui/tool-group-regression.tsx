import {useState} from 'react';
import {createRoot} from 'react-dom/client';
import {MessageItem} from './src/components/conversation/MessageItem';
import {groupProcessItems} from './src/components/conversation/ToolCallGroup';
import {toolDisplayLabel} from './src/utils/toolPresentation';
import type {Message,ProcessItem} from './src/stores/useMessageStore';
import {initializeI18n} from './src/i18n';
import {useConfigStore} from './src/stores/useConfigStore';
import chinese from './src/locales/zh-CN.json';
import english from './src/locales/en-US.json';
import './src/index.css';
const tools: Extract<ProcessItem,{type:'tool'}>[] = Array.from({length:9},(_,i)=>({type:'tool',tool:{tool_use_id:`test-${i}`,tool_name:'Shell',input:{command:`rg --files example-${i}`},result:`result-${i}\n`+'output line\n'.repeat(30),success:true,status:'complete'}}));
const process: ProcessItem[] = [{type:'text',text:'我会先检查项目结构，然后读取相关文件。'},...tools.slice(0,4)];
for (const [index,tool] of tools.slice(4).entries()) process.push({type:'text',text:index%2===0?'\n\n':`检查步骤 ${index}`},tool);
const initial: Message={id:'group-test',role:'assistant',timestamp:Date.now(),content:'',status:'streaming',process_items:process};
const assertions:string[]=[];
function check(label:string,condition:unknown){if(!condition)throw new Error(label);assertions.push(label);}
const grouped=groupProcessItems(process);
check('split at commentary only',JSON.stringify(grouped.filter(item=>item.type==='tools').map(item=>item.items.length))==='[5,2,2]');
const flattened=grouped.flatMap(item=>item.type==='tools'?item.items:[item]);
const visible=process.filter(item=>item.type!=='text'||item.text.trim());
check('preserve event references and order',flattened.every((item,index)=>item===visible[index])&&flattened.length===visible.length);
check('preserve leading note',grouped[0]===process[0]);
check('no group for notes only',groupProcessItems([{type:'text',text:'仅文字'},{type:'warning',text:'warning'}]).every(item=>item.type!=='tools'));
check('empty input',groupProcessItems([]).length===0);
const copy=JSON.stringify(process);groupProcessItems(process);check('no mutation',JSON.stringify(process)===copy);
const batch=(count:number):Extract<ProcessItem,{type:'tool'}>[]=>Array.from({length:count},(_,i)=>({type:'tool',tool:{...tools[i%tools.length].tool,tool_use_id:`batch-${i}`}}));
const sizes=(items:ProcessItem[])=>groupProcessItems(items).filter(item=>item.type==='tools').map(item=>item.items.length);
check('no count limit for consecutive tools',JSON.stringify(sizes(batch(23)))==='[23]');
check('commentary splits large groups',JSON.stringify(sizes([...batch(23),{type:'text',text:'接下来核对修改结果。'},...batch(23)]))==='[23,23]');
check('eleventh tool stays in same group',JSON.stringify(sizes(batch(11)))==='[11]');
check('whitespace does not split',JSON.stringify(sizes([tools[0],{type:'text',text:'\n\t '},tools[1]]))==='[2]');
const diagnostics=groupProcessItems([tools[0],{type:'warning',text:'warning'},{type:'error',text:'error'},tools[1]]);
check('diagnostics remain outside groups',diagnostics[1].type==='warning'&&diagnostics[2].type==='error'&&JSON.stringify(sizes([tools[0],{type:'warning',text:'warning'},tools[1]]))==='[1,1]');
check('streamed commentary becomes boundary when nonempty',JSON.stringify(sizes([tools[0],{type:'text',text:'下一步'},tools[1]]))==='[1,1]');
(window as any).__TAURI_INTERNALS__={invoke:async(command:string,args:any)=>command==='gui_load_locale'?(args.locale==='en-US'?english:chinese):[]};
useConfigStore.setState({config:{language:'zh-CN'} as any});
await initializeI18n('zh-CN');
const storageKey='poem-sectioned-tool-group-regression';
const pageId=crypto.randomUUID();
function Fixture(){const [message,setMessage]=useState<Message>(()=>JSON.parse(localStorage.getItem(storageKey)||'null')||initial);
  const [second,setSecond]=useState(false);
  (window as any).groupFixture={assertions,pageId,
    label:toolDisplayLabel,
    labels:()=>setMessage({...initial,process_items:['CurrentTime','TodoWrite','Glob','Write','Read','NotebookEdit','Grep','ToolSearch','WebSearch','ReadAgentConversation','ListAgentChannels','PowerShell','CustomTool','McpCall'].map((name,index)=>({type:'tool',tool:{tool_use_id:`label-${index}`,tool_name:name,input:name==='McpCall'?{server:'plugin:Read:host',name:'custom_read'}:{file_path:'notes/hello.txt'},result:'ok',status:'complete',success:true}}))}),
    language:(language:string)=>useConfigStore.setState({config:{language} as any}),
    comment:()=>setMessage(m=>({...m,process_items:[...m.process_items!,{type:'text',text:'已经完成检查，接下来修复问题。'}]})),
    tool:()=>setMessage(m=>({...m,process_items:[...m.process_items!,{type:'tool',tool:{...tools[0].tool,tool_use_id:`test-${m.process_items!.length}`,tool_name:'Read',input:{file_path:'src/main.rs'},result:{file:{filePath:'src/main.rs',startLine:42,content:'fn next_step() {}'}}}}]})),
    diagnostic:()=>setMessage(m=>({...m,process_items:[...m.process_items!,{type:'warning',text:'provider retry warning'},{type:'error',text:'provider final error'},{type:'tool',tool:{...tools[0].tool,tool_use_id:'failed',status:'error',success:false,error:'command failed'}}]})),
    finish:()=>setMessage(m=>({...m,status:'complete',content:'检查完成。'})),
    persist:()=>localStorage.setItem(storageKey,JSON.stringify(message)),
    search:()=>window.dispatchEvent(new CustomEvent('poem-search-navigate',{detail:{messageId:'group-test',source:'tool_call'}})),
    legacy:()=>setMessage({...initial,status:'complete',process_items:undefined,tool_uses:tools.map(item=>item.tool)}),
    legacyBatch:()=>setMessage({...initial,status:'complete',process_items:undefined,tool_uses:batch(23).map(item=>item.tool)}),
    batch:(count:number)=>setMessage({...initial,process_items:batch(count)}),
    textOnly:()=>setMessage({...initial,process_items:[{type:'text',text:'只有说明，没有工具调用。'}]}),
    activity:()=>setMessage({...initial,process_items:[...tools.slice(0,2),
      {type:'tool',tool:{...tools[0].tool,tool_use_id:'active-shell',status:'running',success:false,result:undefined}},
      {type:'tool',tool:{...tools[0].tool,tool_use_id:'active-read',tool_name:'Read',input:{file_path:'src/main.rs'},status:'running',success:false,result:undefined}},
      tools[2]]}),
    splitActivity:()=>setMessage({...initial,process_items:[...tools.slice(0,2),
      {type:'tool',tool:{...tools[0].tool,tool_use_id:'active-shell',status:'running',success:false,result:undefined}},
      {type:'text',text:'继续读取文件并核对运行结果。'},
      {type:'tool',tool:{...tools[0].tool,tool_use_id:'active-read',tool_name:'Read',input:{file_path:'src/main.rs'},status:'running',success:false,result:undefined}},tools[2]]}),
    completeTool:(id:string)=>setMessage(m=>({...m,process_items:m.process_items?.map(item=>item.type==='tool'&&item.tool.tool_use_id===id?{...item,tool:{...item.tool,status:'complete',success:true}}:item)})),
    setStatus:(status:string)=>setMessage(m=>({...m,status})),
    pending:()=>setMessage({...initial,status:'pending',process_items:undefined}),
    answer:()=>setMessage(m=>({...m,content:'正在整理检查结果。'})),
    waitingPermission:()=>setMessage(m=>({...m,process_items:m.process_items?.map(item=>item.type==='tool'&&item.tool.status==='running'?{...item,tool:{...item.tool,status:'permission_requested'}}:item)})),
    twoReplies:()=>setSecond(true),
    reset:()=>{localStorage.removeItem(storageKey);setSecond(false);setMessage(initial);},
  };
  return <main style={{maxWidth:950,margin:'32px auto',padding:16}}><MessageItem message={message} readOnly sessionId="fixture-session"/>
    {second&&<><MessageItem message={{id:'next-user',role:'user',content:'下一轮',timestamp:Date.now(),status:'complete'}} readOnly sessionId="fixture-session"/>
      <MessageItem message={{...initial,id:'next-assistant'}} readOnly sessionId="fixture-session"/></>}
  </main>;
}
createRoot(document.getElementById('root')!).render(<Fixture/>);
