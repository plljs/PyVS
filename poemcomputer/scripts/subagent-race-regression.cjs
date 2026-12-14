const fs=require('node:fs'),vm=require('node:vm'),assert=require('node:assert/strict');
const base='crates/poem-gui/ui/src/components/';
function deferred(){let resolve;const promise=new Promise(r=>resolve=r);return {promise,resolve};}
(async()=>{
 const source=fs.readFileSync(base+'common/AgentMonitorBar.tsx','utf8');
 const match=source.match(/const refreshStatus = useCallback\((async \(\) => \{[\s\S]*?)\, \[currentSessionId\]\)/);
 assert(match);
 let visible=[];const pending=[];const statusRequest={current:0};const selectedSession={current:'parent-b'};
 const create=session=>vm.runInNewContext('('+match[1].replace(/invoke<[^>]+>/g,'invoke')+')',{currentSessionId:session,statusRequest,selectedSession,invoke:()=>{const d=deferred();pending.push(d);return d.promise;},setWorkers:v=>visible=v,setSelectedAgent:()=>{},console});
 const a=create('parent-a')(),b=create('parent-b')();
 pending[1].resolve([{id:'same-worker',session_id:'parent-b'}]);await b;
 pending[0].resolve([{id:'same-worker',session_id:'parent-a'}]);await a;
 assert.equal(visible[0].session_id,'parent-b');
 console.log('PASS: late parent-a response cannot overwrite current parent-b.');
 const workspace=fs.readFileSync(base+'layout/SubagentWorkspace.tsx','utf8');
 const refresh=workspace.match(/const refresh = useCallback\((async \(\) => \{[\s\S]*?)\, \[initialAgent, parentSessionId\]\)/);
 assert(refresh);const queue=[];let agents=[];
 const run=vm.runInNewContext('('+refresh[1].replace(/invoke<[^>]+>/g,'invoke')+')',{listRequest:{current:0},parentSessionId:'parent-a',currentParent:{current:'parent-a'},initialAgent:{id:'reader'},invoke:()=>{const d=deferred();queue.push(d);return d.promise;},setAgents:v=>agents=v});
 const older=run(),newer=run();
 queue[1].resolve([{id:'reader',status:'completed'}]);await newer;
 queue[0].resolve([{id:'reader',status:'running'}]);await older;
 assert.equal(agents[0].status,'completed');
 console.log('PASS: old running response cannot regress the newer completed state.');
})().catch(error=>{console.error(error);process.exitCode=1;});
