const fs=require('node:fs'),vm=require('node:vm'),assert=require('node:assert/strict');
const ts=require('../crates/poem-gui/ui/node_modules/typescript');
const source=fs.readFileSync('crates/poem-gui/ui/src/components/plugins/PluginFrame.tsx','utf8');
const compiled=ts.transpileModule(source,{compilerOptions:{module:ts.ModuleKind.CommonJS,jsx:ts.JsxEmit.ReactJSX,target:ts.ScriptTarget.ES2022}}).outputText;
const pageResults={exports:{}};
vm.runInNewContext(ts.transpileModule(fs.readFileSync('crates/poem-gui/ui/src/utils/pluginPageResults.ts','utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS}}).outputText,{exports:pageResults.exports});
async function run(method,cancel){
 const refs=[],effects=[],events=new Map(),calls=[],settings=[],sessions=[],replies=[];
 let finish;const pending=new Promise(resolve=>{finish=resolve;});
 const target={postMessage:value=>replies.push(value)};
 const config=selector=>selector(config.getState());config.getState=()=>({config:{working_directory:'A'}});
 const dependencies={
  react:{useState:value=>[value,()=>{}],useRef:value=>{const ref={current:value};refs.push(ref);return ref;},useMemo:fn=>fn(),useEffect:fn=>effects.push(fn)},
  'react/jsx-runtime':{jsx:(type,props)=>({type,props}),jsxs:(type,props)=>({type,props})},
  '../../stores/useConfigStore':{useConfigStore:config},
  '../../stores/usePluginWorkspaceStore':{sameWorkspace:(a,b)=>a===b,usePluginWorkspaceStore:{getState:()=>({clearPlugin(){}})}},
  '../../utils/pluginHost':{pluginHost:()=>({request:(name,params)=>{calls.push({name,params});return name==='tasks.cancel'?Promise.resolve({}):pending;}})},
  '../../stores/useUIStore':{useUIStore:{getState:()=>({openSettings:tab=>settings.push(tab)})}},
  '../../stores/usePanelStore':{usePanelStore:{getState:()=>({openSession:async id=>sessions.push(id)})}},
  '../../utils/pluginSession':{syncPluginSession:async()=>{}},
  '../../utils/pluginPageResults':pageResults.exports,
  '../../utils/pluginHostErrors':{toPluginHostError:reason=>({message:String(reason)})},
  '@tauri-apps/api/event':{listen:async()=>()=>{}},
 };
 const mod={exports:{}};
 vm.runInNewContext(compiled,{module:mod,exports:mod.exports,require:name=>dependencies[name]||{},crypto:{randomUUID:()=> 'frame-channel'},Date,console,window:{addEventListener:(name,fn)=>events.set(name,fn),removeEventListener:name=>events.delete(name),dispatchEvent(){}},Event:class{}});
 mod.exports.PluginFrame({pluginId:'plugin',onChat(){},onPages:method==='pages.create'?async()=>({id:'page',title:'P'}):undefined});
 refs[0].current={pluginId:'plugin',workspace:'A',revision:'revision'};refs[1].current={contentWindow:target};
 const cleanup=effects[1]();
 const handler=events.get('message'),requestId='123:request';
 const params=method==='ui.settings'?{tab:'general',_requestId:requestId}:{sessionId:'session',_requestId:requestId};
 const work=handler({source:target,data:{source:'poem-plugin-sdk',channel:'frame-channel',id:'1',method,params}});
 assert.equal(calls[0].params._requestId,requestId,'special UI method must preserve SDK request identity');
 if(cancel){await handler({source:target,data:{source:'poem-plugin-sdk',channel:'frame-channel',event:'cancel-request',requestId}});assert.equal(calls[1].name,'tasks.cancel');assert.equal(calls[1].params.requestId,requestId);}
 finish(null);await work;
 if(cancel){assert.equal(settings.length,0);assert.equal(sessions.length,0);assert(replies.some(value=>value.error),'cancelled delivery must fail');}
 else if(method==='pages.create'){assert.equal(replies.at(-1).result.id,'page');assert.equal(typeof replies.at(-1).result.then,'undefined','async page handler must resolve before reply');}
 else {assert.equal(replies.at(-1).result,null,'settings request returns the native result');assert.equal(settings.length,0,'native settings event owns navigation');}
 cleanup();
}
(async()=>{await run('ui.settings',true);await run('workspace.open',true);await run('ui.settings',false);await run('pages.create',false);console.log('PASS: actual frame preserves special method request IDs, cancels native task and suppresses cancelled UI delivery');})().catch(error=>{console.error(error);process.exitCode=1;});
