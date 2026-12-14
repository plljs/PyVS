// Actual loadSkill handler with deferred calls; no WebView/native side effects.
const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
const file=path.join(ui,'src/components/common/PluginMarketplaceModal.tsx'),source=ts.createSourceFile(file,fs.readFileSync(file,'utf8'),ts.ScriptTarget.Latest,true,ts.ScriptKind.TSX);
let initializer;function visit(node){if(ts.isVariableDeclaration(node)&&node.name.getText(source)==='loadSkill')initializer=node.initializer.getText(source);ts.forEachChild(node,visit);}visit(source);assert(initializer);
const pending=[],contents=[],toasts=[];let scopeLive=true;
const ctx={exports:{},selectedRef:{current:null},skillLoadGeneration:{current:0},workspaceScope:{current:{capture:()=>({})}},isCurrentScope:()=>scopeLive,
 invoke:()=>new Promise((resolve,reject)=>pending.push({resolve,reject})),setSkillContent:value=>contents.push(value),addToast:value=>toasts.push(value),formatInvokeError:String};
vm.createContext(ctx);vm.runInContext(ts.transpileModule('exports.loadSkill='+initializer,{compilerOptions:{target:ts.ScriptTarget.ES2022,module:ts.ModuleKind.CommonJS}}).outputText,ctx);
(async()=>{
 const item={kind:'skill',id:'same-id',runtimeId:'runtime-id'};ctx.selectedRef.current={source:'installed',item};
 const old=ctx.exports.loadSkill(item),latest=ctx.exports.loadSkill(item);pending[1].resolve({content:'latest'});await latest;pending[0].resolve({content:'old'});await old;assert.equal(contents.length,1);assert.equal(contents[0].content,'latest');
 const replaced=ctx.exports.loadSkill(item);ctx.selectedRef.current={source:'installed',item:{...item}};pending[2].resolve({content:'stale same ID'});await replaced;assert.equal(contents.length,1);
 const currentItem=ctx.selectedRef.current.item;const staleError=ctx.exports.loadSkill(currentItem);ctx.selectedRef.current=null;pending[3].reject(new Error('old error'));await staleError;assert.equal(toasts.length,0);
 ctx.selectedRef.current={source:'installed',item};const closed=ctx.exports.loadSkill(item);scopeLive=false;pending[4].resolve({content:'old workspace'});await closed;assert.equal(contents.length,1);
 scopeLive=true;await ctx.exports.loadSkill({...item,kind:'mcp'});assert.equal(pending.length,5);
 const text=fs.readFileSync(file,'utf8');assert(text.includes('skillContent.owner===selected')&&text.includes('isCurrentScope(skillContent.scope)'),'render must hide content from a previous selected record');
 console.log('PASS: actual Skill handler rejects out-of-order loads, replaced same-ID records, stale errors and old workspace delivery; preview has selection ownership. No actual WebView verification.');
})().catch(error=>{console.error(error);process.exitCode=1;});
