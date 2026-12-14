const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'..'),ui=path.join(root,'crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
const ownership={pluginId:'plugin',sessionId:'session',workspace:'D:/work',revision:'rev'};
const panel={id:'panel',title:'Panel',html:'<p>Panel</p>'},card={id:'card',title:'Card',body:'Body',html:null,panelId:'panel'};
const ownedPanel={...panel,...ownership},ownedCard={...card,...ownership};
const modules={
 '@tauri-apps/api/core':{invoke:()=>{}},'./pluginCatalog':{loadPluginCatalog:async()=>({items:[{kind:'plugin',id:'plugin',enabled:true}]})},
 './pluginHost':{pluginHost:()=>({describe:async()=>({revision:'rev',workspace:'D:/work'})})},
 '../stores/usePluginWorkspaceStore':{sameWorkspace:(a,b)=>a===b,usePluginWorkspaceStore:{getState:()=>({})}},
 '../stores/useConfigStore':{useConfigStore:{getState:()=>({config:{working_directory:'D:/work'}})}},
 '../stores/usePanelStore':{usePanelStore:{getState:()=>({openSession:async()=>{}})}},
 '../stores/useSessionStore':{useSessionStore:{getState:()=>({})}},'../stores/useUIStore':{},
};
const m={exports:{}};vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(ui,'src/utils/pluginWorkspace.ts'),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText,{module:m,exports:m.exports,require:name=>{if(!(name in modules))throw Error(name);return modules[name]},window:{dispatchEvent:()=>{}},CustomEvent:class{},Event:class{}});
(async()=>{
 const native={},publicResults={};
 for(const [prefix,names,value,owned] of [['workspace.panels',['create','list','open','rename','remove'],panel,ownedPanel],['chat.cards',['upsert','list','remove'],card,ownedCard]])for(const name of names){
  const method=prefix+'.'+name,result=name==='list'?[value]:owned;
  native[method]=result;publicResults[method]=await m.exports.applyPluginWorkspaceResult('plugin',method,{sessionId:'session',id:value.id},result);
  assert.deepEqual(JSON.parse(JSON.stringify(publicResults[method])),name==='open'?{id:'panel',title:'Panel',sessionId:'session'}:result);
 }
 console.log('CONTRIBUTION_CONTRACT '+JSON.stringify({native,public:publicResults}));
})().catch(error=>{console.error(error);process.exitCode=1});
