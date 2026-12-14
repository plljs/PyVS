const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript')),React=require(path.join(ui,'node_modules/react')),server=require(path.join(ui,'node_modules/react-dom/server'));
const deps={react:React,'react/jsx-runtime':require(path.join(ui,'node_modules/react/jsx-runtime')),'../../utils/toolValues':{parseToolValue:v=>{try{return JSON.parse(v)}catch{return v}}},'../../utils/pathDisplay':{normalizeDisplayPath:v=>v.replace(/^\\\\\?\\/,'')},'./CodeBlock':{CodeBlock:({code,language})=>React.createElement('pre',{'data-language':language},code),inferCodeLanguage:()=> 'text'},'./ResourceLink':{ResourceLink:({href,children})=>React.createElement('a',{href},children)},'./StructuredToolValue':{StructuredToolValue:({value})=>React.createElement('div',null,JSON.stringify(value))}};
function load(react=React){const m={exports:{}};vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(ui,'src/components/common/ToolResultView.tsx'),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,jsx:ts.JsxEmit.ReactJSX,target:ts.ScriptTarget.ES2022}}).outputText,{module:m,exports:m.exports,require:n=>n==='react'?react:deps[n]||{}});return m.exports;}
const moduleApi=load(),render=(name,value)=>server.renderToStaticMarkup(React.createElement(moduleApi.ToolResultView,{toolName:name,value}));
const read=render('Read',{type:'text',file:{filePath:'test.rs',content:'content unchanged\n  indented',numLines:0,startLine:1160,totalLines:9999}});assert.ok(read.includes('1160')&&read.includes('9999')&&read.includes('读取 0 行')&&read.includes('  indented'));
const shell=render('PowerShell',{stdout:'STDOUT',stderr:'STDERR',exitCode:0,durationMs:0,interrupted:false,outputFilePath:'run.log'});for(const expected of ['STDOUT','STDERR','exitCode: 0','durationMs: 0','interrupted: false','run.log'])assert.ok(shell.includes(expected),expected);
const grep=render('Grep',{mode:'files_with_matches',filenames:['a.rs','b.rs'],numFiles:2});assert.ok(grep.includes('href="a.rs"')&&grep.includes('href="b.rs"')&&grep.includes('files_with_matches'));
assert.ok(render('Grep',{mode:'count',content:'a.rs:0',numMatches:0}).includes('numMatches: 0'));
const edit=render('Edit',{filePath:'a.py',structuredPatch:[{lines:['-old','+new',' context']}],originalFile:'ORIGINAL'});assert.ok(edit.includes('data-language="diff"')&&edit.includes('-old')&&edit.includes('+new'));
const task=render('TaskGet',{task:{id:'task1',status:'completed',description:'DONE'}});assert.ok(task.includes('task1')&&task.includes('DONE'));
const mcp=render('mcp__cad__draw',{isError:true,structuredContent:{ok:false,empty:null},content:[{type:'text',text:'{"count":0}'}]});assert.ok(mcp.includes('MCP 返回错误')&&mcp.includes('false')&&mcp.includes('null')&&mcp.includes('count'));
const unknown=render('future_tool',{unknownKey:false,empty:null,zero:0,blank:'',array:[],object:{}});for(const expected of ['unknownKey','false','null','zero','blank','array','object'])assert.ok(unknown.includes(expected));
const forced=load({...React,useState:v=>[typeof v==='boolean'?true:v,()=>{}]});const all=server.renderToStaticMarkup(React.createElement(forced.ToolResultView,{toolName:'Read',value:{file:{content:'x'},unexpected:'PRESERVED'}}));assert.ok(all.includes('PRESERVED'));
assert.equal(moduleApi.toolResultKind('REPL',{stdout:'x'}),'shell');assert.equal(moduleApi.toolResultKind('custom',{type:'image',data:'x'}),'media');
console.log('PASS: Read ranges, stdout + stderr, exit flags, Grep files/count, Edit patches, Task metadata, MCP errors/blocks, null/false/zero/empty, unknown fields and lazy full detail');

assert.ok(render('Read',null).includes('null'));assert.ok(render('Read','').includes('&quot;&quot;'));
console.log('PASS: completed null and empty results remain visible');

const web=render('WebSearch',{query:'Rust',results:[{tool_use_id:'search1',content:[{title:'Rust documentation',url:'https://rust-lang.org',snippet:'Official guide'}]}]});
assert.ok(web.includes('href="https://rust-lang.org"')&&web.includes('Rust documentation')&&web.includes('Official guide'));
const notebook=render('NotebookEdit',{notebook_path:'example.ipynb',new_source:'print(42)',cell_id:'cell-1',cell_type:'code',edit_mode:'replace',language:'python',error:''});
assert.ok(notebook.includes('data-result-kind="notebook"')&&notebook.includes('print(42)')&&notebook.includes('href="example.ipynb"')&&notebook.includes('cell-1'));
const cells=render('Read',{file:{filePath:'example.ipynb',cells:[{cell_id:'intro',cellType:'markdown',source:'# Introduction',outputs:[{text:'CELL OUTPUT'}]}]}});
assert.ok(cells.includes('# Introduction')&&cells.includes('CELL OUTPUT'));
const lsp=render('LSP',{operation:'hover',result:{contents:{value:'HOVER TYPE'}}});assert.ok(lsp.includes('HOVER TYPE')&&lsp.includes('hover'));
const cron=render('CronList',{jobs:[{id:'job1',humanSchedule:'every 5 minutes',recurring:false,durable:true,prompt:'CRON PROMPT'}]});
assert.ok(cron.includes('CRON PROMPT')&&cron.includes('every 5 minutes')&&cron.includes('false')&&cron.includes('true'));
const skill=render('Skill',{success:false,commandName:'cad',result:'SKILL FAILURE',allowedTools:['Read'],unknown:null});assert.ok(skill.includes('SKILL FAILURE')&&skill.includes('null')&&skill.includes('允许的工具'));
const nestedMcp=render('McpCall',{results:[{content:[{type:'resource_link',uri:'file:///example.txt',name:'example'},{type:'resource',resource:{uri:'poemai://status',text:'RESOURCE TEXT'}}]}]});
assert.ok(nestedMcp.includes('href="file:///example.txt"')&&nestedMcp.includes('RESOURCE TEXT')&&nestedMcp.includes('href="poemai://status"'));
const multi=render('MultiEdit',{filePath:'multi.py',edits:[{old_string:'BEFORE 1',new_string:'AFTER 1'},{old_string:'BEFORE 2',new_string:'AFTER 2'}]});assert.ok(multi.includes('AFTER 1')&&multi.includes('AFTER 2'));
console.log('PASS: nested web links, notebook cells/output, LSP, schedule flags, skill errors, MCP resource links/envelopes, multiple edits');
