const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const assert = require('node:assert/strict');
const root = path.resolve(__dirname, '..');
const ts = require(path.join(root, 'crates/poem-gui/ui/node_modules/typescript'));
const cache = new Map();
function load(relative) {
  if (relative === '../i18n') return {translateCurrent: key => key};
  const file = path.resolve(root, 'crates/poem-gui/ui/src/utils', relative + '.ts');
  if(cache.has(file)) return cache.get(file).exports;
  const moduleObject = {exports:{}}; cache.set(file,moduleObject);
  const source = fs.readFileSync(file,'utf8');
  vm.runInNewContext(ts.transpileModule(source,{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText,{
    module:moduleObject,exports:moduleObject.exports,require:name=>load(name)
  });
  return moduleObject.exports;
}
const {subagentMessages} = load('subagentMessages');
const {explicitToolName} = load('toolPresentation');
for(const result of [
 {agentId:'file-auditor',agentType:'general-purpose',status:'completed',content:[]},
 JSON.stringify(JSON.stringify({agentId:'file-auditor',agentType:'general-purpose',content:[]})),
 {content:[{type:'text',text:JSON.stringify({agentId:'file-auditor',agentType:'general-purpose',content:[]})}]}
]) assert.equal(explicitToolName('unknown',undefined,result),'Agent');
assert.equal(explicitToolName('未记录工具名称',{name:'file-auditor',subagent_type:'general-purpose',prompt:'inspect workspace'},undefined),'Agent');
assert.equal(explicitToolName('Read',undefined,{agentId:'fixture',agentType:'general-purpose'}),'Read');
assert.equal(explicitToolName('unknown',{name:'file-auditor',description:'inspect'},undefined),undefined);
const late = subagentMessages('worker',[
 {type:'permission_requested',toolUseId:'late-1',toolName:'unknown',input:{}},
 {type:'tool_call',toolCall:{id:'late-1',name:'Agent',input:{subagent_type:'general-purpose',prompt:'inspect'}}},
 {type:'tool_result',toolUseId:'late-1',content:JSON.stringify({agentId:'file-auditor',agentType:'general-purpose',status:'completed'})}
]);
assert.equal(late.flatMap(message=>message.tool_uses||[])[0].tool_name,'Agent');
const orphan = subagentMessages('worker',[{type:'tool_result',toolUseId:'result-first',content:JSON.stringify({agentId:'file-auditor',agentType:'general-purpose',status:'completed'})}]);
assert.equal(orphan.flatMap(message=>message.tool_uses||[])[0].tool_name,'Agent');
const events = [{ type:'round_started', prompt:'first task', roundId:'first' }, ...Array.from({length:350}, () => ({type:'thinking_delta',thinking:'思考'})),
  { type:'permission_requested',toolUseId:'edit-1',toolName:'Edit',input:{file_path:'a.txt'} },
  { type:'permission_resolved',toolUseId:'edit-1' },
  { type:'tool_call',toolCall:{id:'edit-1',name:'Edit',input:{file_path:'a.txt'}} },
  { type:'tool_progress',toolUseId:'edit-1',message:'editing' },
  { type:'message',message:{role:'assistant',content:[{type:'tool_use',id:'edit-1',name:'Edit',input:{file_path:'a.txt'}}]} },
  { type:'tool_result',toolUseId:'edit-1',content:'done',isError:false },
  { type:'content_delta',delta:'回答' },
  { type:'message',message:{role:'assistant',content:[{type:'text',text:'回答'}]} },
  { type:'round_finished' },
  { type:'round_started',prompt:'followup',roundId:'second' },
  { type:'thinking_delta',thinking:'第二轮' },
  { type:'tool_failed',toolUseId:'fail-2',error:'real error' },
  { type:'round_failed',message:'provider disconnected' }
].map((event,index) => ({...event,sequence:index+1,timestamp:123}));
const messages = subagentMessages('worker', [...events, events[0]]);
assert.equal(messages.filter(message=>message.role==='user').length,2);
assert.equal(messages.filter(message=>message.content==='回答').length,1);
const first = messages.find(message=>message.thinking?.length===700);
assert.ok(first);
assert.equal(first.tool_uses.length,1);
assert.equal(first.tool_uses[0].status,'complete');
assert.equal(first.tool_uses[0].progress[0],'editing');
assert.equal(first.tool_uses[0].input.file_path,'a.txt');
assert.equal(messages.at(-1).status,'error');
assert.equal(messages.at(-1).tool_uses[0].error,'real error');
assert.ok(messages.at(-1).process_items.some(item=>item.type==='error'&&item.text==='provider disconnected'));
const legacy = subagentMessages('legacy', [], [
  {role:'assistant',content:[{type:'tool_use',id:'tool',name:'Read',input_json:'{"file_path":"a"}'}]},
  {role:'user',content:[{type:'tool_result',tool_use_id:'tool',content:'old result',is_error:false}]},
  {role:'assistant',content:[{type:'text',text:'final'}]}
]);
assert.equal(legacy.length,2);
assert.equal(legacy[0].tool_uses[0].result,'old result');
assert.equal(legacy[0].tool_uses[0].input.file_path,'a');
assert.equal(subagentMessages('other',events)[0].id.startsWith('other:'),true);
const permission = subagentMessages('permission',[{type:'permission_requested',toolUseId:'pending',toolName:'Write'}]);
assert.equal(permission[0].tool_uses[0].status,'permission_requested');
assert.equal(subagentMessages('migrated',[{type:'base_history',messages:[{role:'user',content:[{type:'text',text:'old conversation'}]}]}, {type:'round_started',prompt:'new turn'}])[0].content,'old conversation');
console.log('PASS: complete child turns, 350 thinking events, tool pairing, approval/progress, failures, duplicate replay, legacy input, history migration, worker isolation.');

const {subagentSelection} = load('subagentNavigation');
for (const result of [
  {agentId:'actual-id',status:'async_launched'},
  JSON.stringify(JSON.stringify({agent_id:'actual-id',status:'completed'})),
  {content:[{type:'text',text:JSON.stringify({agentId:'actual-id',status:'completed'})}]},
  {structuredContent:{result:{agentId:'actual-id',status:'completed'}}},
]) {
  const selection = subagentSelection('parent-a',{name:'launch-name',prompt:'inspect'},result,'complete');
  assert.equal(selection.agent.id,'actual-id');
  assert.equal(selection.parentSessionId,'parent-a');
  assert.equal(selection.agent.session_id,'parent-a');
  assert.equal(selection.agent.current_task,'inspect');
}
assert.equal(subagentSelection(undefined,{name:'worker'},null,'complete'),undefined);
assert.equal(subagentSelection('parent-a',{},null,'error'),undefined);
assert.equal(subagentSelection('parent-a',{name:'worker'},null,'running').agent.status,'running');
assert.equal(subagentSelection('parent-b',{name:'worker'},null,'error','launch failed').agent.error,'launch failed');
console.log('PASS: child navigation handles nested/encoded results, authoritative identity, parent isolation and missing IDs.');
