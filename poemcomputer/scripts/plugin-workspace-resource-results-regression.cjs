const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'..'),ui=path.join(root,'crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
const ownership={pluginId:'plugin',sessionId:'session',workspace:'D:/work',revision:'rev'};
const panel={id:'panel',title:'Panel',html:'<p>Panel</p>'},card={id:'card',title:'Card',body:'Body',html:null,panelId:'panel'};
const ownedPanel={...panel,...ownership},ownedCard={...card,...ownership};
const modules={
 '@tauri-apps/api/core':{invoke:()=>{}},'./pluginCatalog':{loadPluginCatalog:async()=>({items:[{kind:'plugin',id:'plugin',enabled:true}]})},
 './pluginHost':{pluginHost:()=>({describe:async()=>({revision:'rev',workspace:'D:/work'})})},
 '../stores/usePluginWorkspaceStore':{sameWorkspace:(a,b)=>a===b,usePluginWorkspaceStore:{getState:()=>({register:()=>{},remove:()=>{}})}},
 '../stores/useConfigStore':{useConfigStore:{getState:()=>({config:{working_directory:'D:/work'}})}},
 '../stores/usePanelStore':{usePanelStore:{getState:()=>({openSession:async()=>{}})}},
 '../stores/useSessionStore':{useSessionStore:{getState:()=>({currentSession:{id:'session'}})}},'../stores/useUIStore':{},
};
const m={exports:{}};vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(ui,'src/utils/pluginWorkspace.ts'),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText,{module:m,exports:m.exports,require:name=>{if(!(name in modules))throw Error(name);return modules[name]},window:{dispatchEvent:()=>{}},CustomEvent:class{},Event:class{},URL});
(async()=>{
 const action={id:'action',title:'Action',description:'',target:{type:'plugin'},pluginId:'plugin',workspace:'D:/work',revision:'rev'};
 const preview={path:'D:/work/file.md',kind:'markdown',content:'# Document',revision:'rev',sessionId:'session',workspace:'D:/work'};
 const native={'workspace.actions.register':action,'workspace.actions.list':[action],'workspace.actions.remove':null,'workspace.actions.resolve':action,'documents.open':preview,'navigation.open':{url:'https://example.test/',mode:'workspace',workspace:'D:/work'},'navigation.external':{url:'https://example.test/',mode:'external',workspace:'D:/work'},'ui.settings':null};
 const publicResults={};
 for(const [method,result] of Object.entries(native)){
  publicResults[method]=await m.exports.applyPluginWorkspaceResult('plugin',method,{sessionId:'session',id:'action'},result);
  assert.deepEqual(JSON.parse(JSON.stringify(publicResults[method])),method==='documents.open'?{path:preview.path,kind:preview.kind,revision:preview.revision,sessionId:preview.sessionId}:result);
 }
 const frame=fs.readFileSync(path.join(ui,'src/components/plugins/PluginFrame.tsx'),'utf8');
 assert(!frame.includes("else if(data.method==='ui.settings')"));
 const nativeHost=fs.readFileSync(path.join(root,'crates/poem-gui/src/commands/plugin_host.rs'),'utf8');
 assert(nativeHost.includes('emit("open-settings-modal", json!({"tab": text(&params,"tab")?}))'));
 assert(nativeHost.includes('params["mode"]=json!("external");return Ok(("navigation.external".into(),params));'));
 console.log('RESOURCE_CONTRACT '+JSON.stringify({native,public:publicResults}));
})().catch(error=>{console.error(error);process.exitCode=1});
