const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
let states=[],cursor=0,effects=[],oldDeps=[],newDeps=[];
const react={memo:f=>f,useState:v=>{const i=cursor++;if(!(i in states))states[i]=typeof v==='function'?v():v;return[states[i],value=>states[i]=typeof value==='function'?value(states[i]):value]},useEffect:(f,deps)=>{const i=newDeps.length;newDeps.push(deps);if(JSON.stringify(deps)!==JSON.stringify(oldDeps[i]))effects.push(f)}};
const element=(type,props)=>({type,props});
function load(file,deps,extra='',globals={}){const m={exports:{}};vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(ui,'src',file),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,jsx:ts.JsxEmit.ReactJSX,target:ts.ScriptTarget.ES2022}}).outputText+extra,{module:m,exports:m.exports,require:n=>deps[n]||{},...globals});return m.exports;}
function render(fn,props){cursor=0;newDeps=[];const tree=fn(props);oldDeps=newDeps;while(effects.length)effects.shift()();return tree;}
function reset(){states=[];oldDeps=[];effects=[];}
function find(n,p){if(!n||typeof n!=='object')return;if(p(n))return n;for(const c of [n.props?.children].flat(Infinity)){const f=find(c,p);if(f)return f;}}
const deps={'../common/CodeBlock':{inferCodeLanguage:()=> 'text'},react,'react/jsx-runtime':{jsx:element,jsxs:element},'../../i18n':{useI18n:()=>({t:x=>x})},'../../utils/todos':{todoItemsFromToolUse:()=>null},'../../utils/toolValues':{parseToolValue:v=>{try{return JSON.parse(v)}catch{return v}},toolValueRecords:v=>v && typeof v==='object'?[v]:[]},'../../utils/pathDisplay':{normalizeDisplayPath:x=>x},'../common/StructuredToolValue':{formatToolValuePlain:v=>JSON.stringify(v),isAsyncAgentLaunchValue:()=>false}};
deps['../../utils/toolPresentation']=load('utils/toolPresentation.ts',{'./toolValues':deps['../../utils/toolValues'],'./pathDisplay':deps['../../utils/pathDisplay']});
const tool=load('components/conversation/CollapsibleContent.tsx',deps,'\nexports.__ToolTitle=ToolTitle;');
let props={toolName:'PowerShell',input:{command:'Get-Content README.md'},result:{stdout:'hello'},status:'running'};
let tree=render(tool.CollapsibleToolResult,props);let toggle=find(tree,n=>n.type==='button');assert.equal(toggle.props['aria-expanded'],false);toggle.props.onClick();tree=render(tool.CollapsibleToolResult,props);assert.equal(find(tree,n=>n.type==='button').props['aria-expanded'],true);find(tree,n=>n.type==='button').props.onClick();tree=render(tool.CollapsibleToolResult,props);assert.equal(find(tree,n=>n.type==='button').props['aria-expanded'],false);
reset();props={...props,status:'error',isError:true,error:'failed'};render(tool.CollapsibleToolResult,props);tree=render(tool.CollapsibleToolResult,props);assert.equal(find(tree,n=>n.type==='button').props['aria-expanded'],true);find(tree,n=>n.type==='button').props.onClick();tree=render(tool.CollapsibleToolResult,props);assert.equal(find(tree,n=>n.type==='button').props['aria-expanded'],false);
const title=tool.__ToolTitle({toolName:'PowerShell',input:{command:'Get-Content README.md'},result:{}});assert.equal(find(title,n=>n.type==='code').props.className,'process-command');
reset();let now=65000,tick;const timing=load('utils/processTiming.ts',{});
const clockDeps={react,'react/jsx-runtime':deps['react/jsx-runtime'],'../../utils/processTiming':timing,
 '../../stores/useMessageStore':{useMessageStore:fn=>fn({isQuerying:true,messages:[{id:'round-1'}]})},
 '../../stores/usePanelStore':{usePanelStore:fn=>fn({panels:[]})}};
const messageModule=load('components/conversation/MessageItem.tsx',clockDeps,'\nexports.__ProcessTime=ProcessTime;exports.__mergeDisplayTool=mergeDisplayTool;',{Date:{now:()=>now},window:{setInterval:f=>{tick=f;return 1},clearInterval:()=>{}}});
const time=messageModule.__ProcessTime;
const merged=messageModule.__mergeDisplayTool({tool_name:'Read',tool_use_id:'x',input:{file_path:'a.py'},result:''},{tool_name:'unknown',tool_use_id:'x',input:undefined,result:'content'});assert.equal(merged.tool_name,'Read');assert.equal(merged.input.file_path,'a.py');
let message={id:'round-1',role:'assistant',timestamp:1,status:'streaming',processStartedAt:5000};render(time,{message});now=70000;tick();tree=render(time,{message});assert.ok(JSON.stringify(tree).includes('1分 5秒'));
message=timing.stampProcessStatus(message,'complete',70000);now=999999999;tree=render(time,{message});assert.ok(JSON.stringify(tree).includes('1分 5秒'));assert.ok(JSON.stringify(tree).includes('用时 '));
reset();tree=render(time,{message:{id:'old',role:'assistant',timestamp:1,status:'streaming'}});assert.ok(JSON.stringify(tree).includes('思考过程'));assert.ok(!JSON.stringify(tree).includes('小时'));
let next=timing.stampProcessStatus({role:'assistant',status:'pending'},'pending',80000);assert.equal(timing.processElapsed(next,82000,true),2000);
next=timing.stampProcessStatus(next,'cancelled',83000);assert.equal(timing.processElapsed(next,999999999,false),3000);
console.log('PASS: tool folding, command markup, per-round clock, frozen terminal clock, historical timestamps ignored, cancel clock');
