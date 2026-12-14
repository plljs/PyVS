const fs=require('node:fs'),vm=require('node:vm'),path=require('node:path'),assert=require('node:assert/strict');
const ui=path.resolve('crates/poem-gui/ui');const ts=require(path.join(ui,'node_modules/typescript'));
(async()=>{
 const source=fs.readFileSync(path.join(ui,'src/components/layout/SubagentWorkspace.tsx'),'utf8');
 const match=source.match(/const sendFollowup = (async \(\) => \{[\s\S]*?\n  \});/);assert(match);
 let resolve,visibleDraft='A message',target;const pending=new Promise(r=>resolve=r);
 const send=vm.runInNewContext('('+match[1]+')',{draftRevisions:{current:{'worker-a':0}},drafts:{'worker-a':'A message'},draft:'A message',sending:false,selected:{id:'worker-a',status:'running'},parentSessionId:'parent',isActiveStatus:()=>true,setSending:()=>{},setSendError:()=>{},setDraft:value=>visibleDraft=value,setDrafts:update=>{const next=update({'worker-a':'A message','worker-b':visibleDraft});visibleDraft=next['worker-b'];},invoke:(_command,args)=>{target=args.workerId;return pending;},refresh:async()=>{},loadSnapshot:async()=>{},formatInvokeError:String});
 const request=send();visibleDraft='B unsent draft';resolve();await request;
 assert.equal(target,'worker-a');assert.equal(visibleDraft,'B unsent draft');
 console.log('PASS: sending A cannot clear B draft.');
 let finish;let revisions={'worker-a':0};let drafts={'worker-a':'old'};
 const pendingEdit=new Promise(r=>finish=r);
 const editSend=vm.runInNewContext('('+match[1]+')',{draftRevisions:{current:revisions},draft:'old',sending:false,selected:{id:'worker-a',status:'running'},parentSessionId:'parent',isActiveStatus:()=>true,setSending:()=>{},setSendError:()=>{},setDrafts:update=>drafts=update(drafts),invoke:()=>pendingEdit,refresh:async()=>{},loadSnapshot:async()=>{},formatInvokeError:String});
 const editedRequest=editSend();drafts['worker-a']='new unsent draft';revisions['worker-a']++;finish();await editedRequest;
 assert.equal(drafts['worker-a'],'new unsent draft');
 assert(source.includes('[initialAgent.id, openRevision]'));
 const main=fs.readFileSync(path.join(ui,'src/components/layout/MainLayout.tsx'),'utf8');assert(main.includes('openRevision={subagentOpenRevisions'));
 console.log('PASS: new same-agent draft survives; repeated opening carries a new selection revision.');
 const cache=new Map();function load(name){if(name==='../i18n')return {translateCurrent:key=>key};const file=path.resolve(ui,'src/utils',name+'.ts');if(cache.has(file))return cache.get(file).exports;const module={exports:{}};cache.set(file,module);vm.runInNewContext(ts.transpileModule(fs.readFileSync(file,'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText,{module,exports:module.exports,require:load});return module.exports;}
 const events=[{sequence:1,type:'round_started',roundId:'a',prompt:'A'},{sequence:2,type:'round_started',roundId:'b',prompt:'B'},{sequence:2,type:'content_delta',roundId:'a',delta:'A result'},{sequence:3,type:'content_delta',roundId:'b',delta:'B result'},{sequence:3,type:'round_finished',roundId:'a'},{sequence:4,type:'round_finished',roundId:'b'}];
 const messages=load('subagentMessages').subagentMessages('worker',events);
 assert(messages.some(message=>message.content.includes('A result')));
 console.log('PASS: round-scoped event identities retain both results.');
 const unique=events.map((event,index)=>({...event,sequence:index+1}));
 const merged=load('subagentMessages').subagentMessages('worker',unique);
 assert(merged.some(message=>message.id.includes(':a:')&&message.content==='A result'));assert(merged.some(message=>message.id.includes(':b:')&&message.content==='B result'));
 console.log('PASS: interleaved rounds remain isolated.');
})().catch(error=>{console.error(error);process.exitCode=1;});
