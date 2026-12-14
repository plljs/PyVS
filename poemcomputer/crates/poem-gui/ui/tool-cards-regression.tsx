import {useState} from 'react';
import {createRoot} from 'react-dom/client';
import {CollapsibleToolResult} from './src/components/conversation/CollapsibleContent';
import {initializeI18n} from './src/i18n';
import {useConfigStore} from './src/stores/useConfigStore';
import {customizedToolNames,toolCardKind} from './src/utils/toolCards';
import chinese from './src/locales/zh-CN.json';
import english from './src/locales/en-US.json';
import './src/index.css';
const samples:Record<string,{name:string;input?:unknown;result?:unknown;status?:'running'|'error'|'complete';error?:string;progress?:string[]}>= {
 clock:{name:'CurrentTime',result:{current_time:'2026-12-05 15:46:23 UTC'}},
 sleep:{name:'Sleep',input:{duration_ms:2500},result:{duration_ms:2500,message:'等待已结束'}},
 glob:{name:'Glob',input:{pattern:'src/**/*.rs'},result:{files:['src/main.rs','src/lib.rs']}},
 grep:{name:'Grep',input:{pattern:'fn main',path:'src'},result:{numMatches:1,matches:[{path:'src/main.rs',line_number:42,text:'fn main() { println!("hello"); }'}]}},
 tools:{name:'ToolSearch',input:{query:'search file'},result:{query:'search file',matches:[{name:'Read',description:'Read local files'},{name:'Grep',description:'Search file content'}]}},
 skills:{name:'SearchSkills',input:{query:'design'},result:{skills:[{name:'design-review',description:'Review design changes'}]}},
 tasks:{name:'TaskList',result:{tasks:[{id:'T-1',subject:'检查工具卡片',status:'in_progress',owner:'worker',description:'核对布局与颜色'}]}},
 todos:{name:'TodoWrite',input:{todos:[{content:'实现工具卡片',status:'completed',activeForm:'实现卡片中'},{content:'核对页面',status:'in_progress',activeForm:'核对页面中'}]},result:{todos:[{content:'实现工具卡片',status:'completed'},{content:'核对页面',status:'in_progress'}]}},
 agent:{name:'Agent',input:{name:'reviewer',prompt:'检查工具卡片',model:'test-model'},result:{agentId:'agent-1',status:'async_launched',model:'test-model',provider:'provider-1'}},
 agents:{name:'ListAgents',result:{agents:[{id:'agent-1',name:'reviewer',status:'running',current_task:'检查卡片'}]}},
 channels:{name:'ListAgentChannels',result:{scope:'native_durable_agent_channels',channels:[{channel_id:'channel-1',name:'review',members:['reviewer','tester'],archived:true}]}},
 events:{name:'ReadAgentEvents',result:{events:[{type:'tool_completed',agent_id:'agent-1',text:'代码检查已完成'}]}},
 message:{name:'SendMessage',input:{to:'reviewer',content:'请核对最终布局。'},result:{status:'queued',message_id:'msg-1'}},
 web:{name:'WebSearch',input:{query:'Rust documentation'},result:{results:[{url:'https://example.com/rust',title:'Rust reference',snippet:'Language documentation'}]}},
 fetch:{name:'WebFetch',input:{url:'https://example.com'},result:{title:'Example page',content:'## 标题\n\n网页正文。'}},
 cron:{name:'CronCreate',input:{prompt:'核对更新',cron:'0 9 * * *'},result:{id:'job-1',humanSchedule:'每天 09:00',nextRunAt:'2026-12-06 09:00',timezone:'America/Los_Angeles',status:'active'}},
 notebook:{name:'NotebookEdit',input:{notebook_path:'analysis.ipynb',cell_type:'code',new_source:'print("hello")'},result:{filePath:'analysis.ipynb',cell_type:'code',new_source:'print("hello")'}},
 lsp:{name:'LSP',input:{operation:'definition',file_path:'src/main.rs',line:42},result:{operation:'definition',resultCount:1,result:[{uri:'src/lib.rs',line:12}]}},
 resources:{name:'ListMcpResourcesTool',result:{resources:[{uri:'file:///workspace/report.md',name:'报告',description:'测试结果',server:'docs'}]}},
 skill:{name:'Skill',input:{skill:'review'},result:{content:'## Review checklist\n\n- Check layout\n- Check errors'}},
 settings:{name:'Config',input:{setting:'compactMode',value:false},result:{setting:'compactMode',newValue:false,message:'设置已更新'}},
 output:{name:'StructuredOutput',result:{summary:'检查完成',success:false,items:['first','second'],nothing:null}},
 question:{name:'AskUserQuestion',input:{questions:[{question:'选择布局',options:[{label:'紧凑布局'},{label:'宽松布局'}]}]},result:{message:'已选择紧凑布局'}},
 shell:{name:'PowerShell',input:{command:'Get-ChildItem src'},result:{stdout:'main.rs\nlib.rs',stderr:'',exit_code:0}},
 read:{name:'Read',result:{file:{filePath:'src/main.rs',content:'fn main() {}',startLine:42}}},
 write:{name:'Write',input:{file_path:'src/main.rs',content:'fn main() {}'},result:{filePath:'src/main.rs',content:'fn main() {}',originalFile:null}},
 unknown:{name:'CustomPluginTool',input:{original_input:'retained'},result:{unexpected:false,zero:0,nothing:null,text:'<script>window.toolCardXSS=true</script>'}},
 failed:{name:'Grep',input:{pattern:'foo'},result:'Access denied',status:'error',error:'Access denied'},
 running:{name:'WebSearch',input:{query:'test'},status:'running',progress:['连接搜索服务','等待检索结果']},
 empty:{name:'Glob',input:{pattern:'none*'},result:{files:[]}},
 wrapped:{name:'CurrentTime',result:{content:[{type:'text',text:'{"current_time":"2026-12-05 15:46:23 UTC"}'}]}},
 large:{name:'ListAgents',result:{agents:Array.from({length:65},(_,i)=>({id:`agent-${i}`,name:`worker-${i}`,status:'completed'}))}},
 completedAgent:{name:'Agent',result:{agentId:'finished-agent',status:'completed',content:[{type:'text',text:'## 已完成审查\n\n没有阻塞问题。'}]}},
 wrappedSearch:{name:'Grep',result:{success:true,result:{matches:[{path:'src/lib.rs',line:7,text:'match found'}]}}},
 markdownCell:{name:'NotebookEdit',result:{notebook_path:'notes.ipynb',cells:[{cell_type:'markdown',source:['## 笔记\n','\n说明正文'],outputs:[{type:'text',text:'输出已保留'}]}]}},
 definition:{name:'LSP',input:{operation:'definition'},result:{operation:'definition',result:[{uri:'src/main.rs',range:{start:{line:11,character:0},end:{line:11,character:3}}}]}},
 skillResult:{name:'Skill',result:{success:true,commandName:'review',result:'## 实际技能结果\n\n检查完成'}},
 mcp:{name:'McpCall',input:{server:'docs',name:'lookup',arguments:{query:'demo'}},result:{structuredContent:{summary:'MCP 结构化结果',items:[{uri:'src/main.rs',name:'入口'}]}}},
 terminalError:{name:'PowerShell',input:{command:'Get-Content missing.txt'},status:'error',error:'File not found',result:{stdout:'partial output',stderr:'missing.txt does not exist',exit_code:1}},
 actualTools:{name:'ToolSearch',result:{matches:['Read','Grep'],toolReferences:[{type:'tool_reference',tool_name:'Read'}]}},
 truncated:{name:'Grep',result:{content:'src/main.rs:42: fn main()',numMatches:12,truncated:true}},
 answered:{name:'AskUserQuestion',input:{questions:[{question:'选择颜色',options:[{label:'灰色'},{label:'蓝色'}]}]},result:{answers:{'选择颜色':'灰色'}}},
 goal:{name:'GoalUpdate',result:{goal:{id:'goal-1',objective:'完成页面验证',status:'in_progress'}}},
 historicalAnswer:{name:'AskUserQuestion',result:{answers:{'使用哪种布局':'紧凑布局'}}},
 embeddedResource:{name:'ReadMcpResourceTool',result:{content:[{type:'resource',resource:{uri:'file:///workspace/test.md',text:'嵌套资源正文'}}]}},
 cancelled:{name:'WebSearch',input:{query:'cancelled query'},status:'cancelled'},
};
(window as any).__TAURI_INTERNALS__={invoke:async(command:string,args:any)=>{if(command==='gui_load_locale')return args.locale==='en-US'?english:chinese;if(command==='write_clipboard_text'){(window as any).cardCopied=args.text;return;}return [];}};
useConfigStore.setState({config:{language:'zh-CN'} as any});await initializeI18n('zh-CN');
window.addEventListener('poemai:open-subagent',event=>{(window as any).openedAgent=(event as CustomEvent).detail;});
function Harness(){const [sample,setSample]=useState('all');(window as any).cardsFixture={sample:setSample,customizedToolNames,toolCardKind,
  language:(language:string)=>useConfigStore.setState({config:{language} as any}),theme:(theme:string)=>{document.documentElement.dataset.theme=theme;document.documentElement.classList.toggle('dark',theme==='dark');}};
  return <main className="message-item" style={{maxWidth:1000,margin:'24px auto',padding:16}}><div className="cards-regression-grid" style={{display:'grid',gridTemplateColumns:sample==='all'?'repeat(auto-fit,minmax(min(100%,300px),1fr))':'minmax(0,1fr)',gap:16}}>
    {(sample==='all'?Object.keys(samples).slice(0,26):[sample]).map(key=>{const row=samples[key];return <div key={key} data-sample={key} style={{minWidth:0}}><CollapsibleToolResult key={key} toolName={row.name} input={row.input} result={row.result} status={row.status??'complete'} error={row.error} isError={row.status==='error'} progress={row.progress} expandSignal={1} sessionId="fixture-session"/></div>;})}
  </div></main>;
}
createRoot(document.getElementById('root')!).render(<Harness/>);
