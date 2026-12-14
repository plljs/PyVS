const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'..'),ui=path.join(root,'crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
const subscriptions=[];let warnings=0;
const listen=(name,callback)=>new Promise((resolve,reject)=>subscriptions.push({name,callback,resolve,reject,stopped:0}));
const sameWorkspace=(a,b)=>a.replaceAll('\\','/').replace(/\/$/,'').toLowerCase()===b.replaceAll('\\','/').replace(/\/$/,'').toLowerCase();
const moduleValue={exports:{}};
vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(ui,'src/utils/pluginActionEvents.ts'),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText,{module:moduleValue,exports:moduleValue.exports,console:{warn(){warnings++;}},require:name=>name==='@tauri-apps/api/event'?{listen}:{sameWorkspace}});
const subscribe=moduleValue.exports.listenForPluginActionChanges;
const settle=()=>new Promise(resolve=>setImmediate(resolve));
(async()=>{
 let first=0,second=0,other=0;
 const stopFirst=subscribe('D:/work',()=>first++),stopSecond=subscribe('d:\\work\\',()=>second++),stopOther=subscribe('D:/other',()=>other++);
 assert.equal(subscriptions.length,6);
 for(const item of subscriptions){assert(['plugin-workspace-actions-changed','plugin-contributions-cleared'].includes(item.name));item.resolve(()=>item.stopped++);}
 await settle();
 for(const item of subscriptions.filter(item=>item.name==='plugin-workspace-actions-changed'))item.callback({payload:{workspace:'D:/work'}});
 assert.deepEqual([first,second,other],[1,1,0]);
 for(const item of subscriptions.filter(item=>item.name==='plugin-contributions-cleared'))item.callback({payload:{workspace:'D:/work'}});
 assert.deepEqual([first,second,other],[2,2,0],'native contribution cleanup refreshes every matching window');
 stopFirst();stopFirst();subscriptions[0].callback({payload:{workspace:'D:/work'}});
 assert.equal(first,2);assert.equal(subscriptions[0].stopped,1);assert.equal(subscriptions[1].stopped,1);
 const pendingStart=subscriptions.length,disposePending=subscribe('D:/work',()=>first++),pending=subscriptions.slice(pendingStart);
 disposePending();for(const item of pending){item.callback({payload:{workspace:'D:/work'}});item.resolve(()=>item.stopped++);}
 await settle();assert.equal(first,2);for(const item of pending)assert.equal(item.stopped,1,'late registration must be removed after disposal');
 for(const payload of [null,{}, {workspace:3},{workspace:'D:/other'}])subscriptions[2].callback({payload});
 assert.equal(second,2);
 const failedStart=subscriptions.length,stopFailed=subscribe('D:/work',()=>first++);
 subscriptions[failedStart].reject(new Error('event registration failed'));
 subscriptions[failedStart+1].resolve(()=>subscriptions[failedStart+1].stopped++);
 await settle();assert.equal(warnings,1);stopFailed();
 assert.equal(subscriptions[failedStart+1].stopped,1,'a failed subscription must not leak the other registration');
 stopSecond();stopOther();
 console.log('PASS: native action notifications refresh matching window subscriptions, isolate workspaces, ignore malformed events, clean late registrations and handle listener failure. No actual multi-window WebView verification.');
})().catch(error=>{console.error(error);process.exitCode=1;});
