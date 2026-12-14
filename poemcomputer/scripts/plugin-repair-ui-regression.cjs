const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
function load(file,deps={}){const m={exports:{}};vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(ui,file),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,jsx:ts.JsxEmit.ReactJSX,target:ts.ScriptTarget.ES2022}}).outputText,{module:m,exports:m.exports,require:name=>{if(!(name in deps))throw Error(name);return deps[name];},document:{body:{},activeElement:null},window:{addEventListener(){},removeEventListener(){}},JSON,Set,Array});return m.exports;}
const controllerModule=load('src/utils/pluginRepair.ts'),{PluginRepairController}=controllerModule;
const plan=token=>({canApply:true,reviewToken:token.repeat(64),repairId:null,reason:null,preview:{records:[{}]}});
const done={completed:true,repairId:'repair',journalCount:1,evidenceDirectory:'private'};
function deferred(){let resolve,reject;const promise=new Promise((a,b)=>{resolve=a;reject=b;});return {promise,resolve,reject};}
const flush=()=>new Promise(resolve=>setImmediate(resolve));
(async()=>{
 let reapprovalWrites=0;
 const blocked=new PluginRepairController(()=>true,async command=>{
  if(command!=='preview_plugin_legacy_repair'){reapprovalWrites++;return done;}
  return {canApply:false,reviewToken:null,repairId:'pending',reason:'repair_current_state_changed',preview:null,
   reapproval:{generation:1,managementToken:'a'.repeat(64),previousReviewToken:'b'.repeat(64),preview:{records:[{}]}}};
 });
 blocked.mount();await blocked.refresh();blocked.confirm(blocked.snapshot().revision,true);await blocked.apply(blocked.snapshot().revision);
 assert.equal(reapprovalWrites,0,'read-only reapproval token cannot authorize legacy completion');blocked.dispose();
 let submitted;
 const renewedPlan={canApply:true,reviewToken:'c'.repeat(64),repairId:'pending',reason:null,preview:null,
  reapproval:{generation:2,managementToken:'c'.repeat(64),previousReviewToken:'b'.repeat(64),preview:{records:[{}]}}};
 const renewed=new PluginRepairController(()=>true,async(command,args)=>command==='preview_plugin_legacy_repair'?renewedPlan:(submitted=args,done));
 renewed.mount();await renewed.refresh();await renewed.apply(renewed.snapshot().revision);assert.equal(submitted,undefined);
 renewed.confirm(renewed.snapshot().revision,true);await renewed.apply(renewed.snapshot().revision);
 assert.equal(submitted.reviewToken,'c'.repeat(64));assert.equal(submitted.confirmKeepCurrent,true);renewed.dispose();
 const mismatched=new PluginRepairController(()=>true,async()=>({...renewedPlan,reviewToken:'d'.repeat(64)}));
 mismatched.mount();await mismatched.refresh();assert.equal(mismatched.snapshot().plan,null);assert(mismatched.snapshot().error);mismatched.dispose();
 let current=true;const reads=[],writes=[];
 const c=new PluginRepairController(()=>current,(command,args)=>{const d=deferred();(command==='preview_plugin_legacy_repair'?reads:writes).push({...d,args});return d.promise;});c.mount();
 const first=c.refresh(),second=c.refresh();reads[1].resolve(plan('a'));await second;reads[0].resolve(plan('b'));await first;
 assert.equal(c.snapshot().plan.reviewToken,'a'.repeat(64),'older preview cannot replace a newer one');
 const old=c.snapshot().revision;await c.apply(old);assert.equal(writes.length,0,'unchecked confirmation cannot apply');c.confirm(old,true);
 const refreshed=c.refresh();assert.equal(c.snapshot().confirmed,false);reads[2].resolve(plan('a'));await refreshed;
 c.confirm(old,true);assert.equal(c.snapshot().confirmed,false,'old checkbox cannot approve a new preview with the same token');
 let revision=c.snapshot().revision;c.confirm(revision,true);const write=c.apply(revision);await c.apply(revision);await c.refresh();assert.equal(writes.length,1);assert.equal(reads.length,3);
 assert.deepEqual(JSON.parse(JSON.stringify(writes[0].args)),{reviewToken:'a'.repeat(64),confirmKeepCurrent:true});
 writes[0].reject(Error('outcome uncertain'));await write;assert.equal(c.snapshot().plan,null);assert.equal(c.snapshot().outcomeUnknown,true);await c.apply(revision);assert.equal(writes.length,1,'failure never automatically retries');
 const again=c.refresh();reads[3].resolve(plan('b'));await again;revision=c.snapshot().revision;c.confirm(revision,true);const obsolete=c.apply(revision);
 c.dispose();c.mount();const replacement=c.refresh();reads[4].resolve(plan('a'));await replacement;const replacementRevision=c.snapshot().revision;c.confirm(replacementRevision,true);const freshWrite=c.apply(replacementRevision);
 writes[1].reject(Error('old owner'));await obsolete;assert.equal(c.snapshot().applying,true);assert.equal(c.snapshot().error,null,'old failure cannot overwrite replacement operation');
 writes[2].resolve(done);assert.equal((await freshWrite).completed,true);assert(c.isCurrent(replacementRevision));c.dispose();assert(!c.isCurrent(replacementRevision),'a completed old owner cannot close a replacement dialog');c.mount();
 const changed=c.refresh();current=false;reads[5].resolve(plan('b'));await changed;assert.equal(c.snapshot().plan,null);await c.apply(c.snapshot().revision);assert.equal(writes.length,3,'workspace change blocks delivery and submission');c.dispose();

 let slots=[],cursor=0,effects=[],complete=0;const jsx=(type,props)=>({type,props:props||{}});const writeReply=deferred();
 const react={useRef(value){const n=cursor++;return slots[n]??(slots[n]={current:value});},useMemo(fn){const n=cursor++;return slots[n]??(slots[n]=fn());},useState(initial){const n=cursor++;if(!(n in slots))slots[n]=initial;return [slots[n],value=>{slots[n]=typeof value==='function'?value(slots[n]):value;}];},useEffect(fn){const n=cursor++;if(!(n in slots)){slots[n]=true;effects.push(fn);}}};
 const component=load('src/components/plugins/PluginRepairReview.tsx',{'react':react,'react-dom':{createPortal:node=>node},'react/jsx-runtime':{jsx,jsxs:jsx},'@tauri-apps/api/core':{invoke:command=>command==='preview_plugin_legacy_repair'?Promise.resolve(plan('a')):writeReply.promise},'../../i18n':{useI18n:()=>({t:key=>key})},'../../utils/errors':{formatInvokeError:String},'../../utils/pluginRepair':controllerModule,'./PluginRepairReview.css':{}});
 const props={isCurrent:()=>true,onClose(){},onCompleted(){complete++;}};
 function render(){cursor=0;effects=[];const tree=component.PluginRepairReview(props);effects.forEach(fn=>fn());return tree;}
 function nodes(n){if(!n||typeof n!=='object')return [];if(Array.isArray(n))return n.flatMap(nodes);return [n,...nodes(n.props.children)];}
 render();await flush();let tree=nodes(render());assert.ok(tree.some(n=>n.props.role==='alertdialog'));
 let apply=tree.find(n=>n.type==='button'&&n.props.children==='plugins.repair.apply');assert.equal(apply.props.disabled,true);
 tree.find(n=>n.type==='input'&&n.props.type==='checkbox').props.onChange({target:{checked:true}});tree=nodes(render());apply=tree.find(n=>n.type==='button'&&n.props.children==='plugins.repair.apply');assert.equal(apply.props.disabled,false);
 apply.props.onClick();tree=nodes(render());assert.equal(tree.find(n=>n.type==='button'&&n.props.children==='plugins.repair.close').props.disabled,true);writeReply.resolve(done);await flush();assert.equal(complete,1);
 for(const locale of ['zh-CN','en-US']){const dict=JSON.parse(fs.readFileSync(path.join(ui,'src/locales',locale+'.json'),'utf8'));assert.deepEqual(dict,JSON.parse(fs.readFileSync(path.join(ui,'../resources/language',locale+'.json'),'utf8')));const source=fs.readFileSync(path.join(ui,'src/components/plugins/PluginRepairReview.tsx'),'utf8');for(const match of source.matchAll(/'(plugins\.(?:repair|recovery)\.[^']+)'/g))assert.ok(dict[match[1]],match[1]);}
 console.log('PASS: repair preview ownership, per-preview confirmation, duplicate prevention, unknown outcomes, remount/workspace races, real component wiring and translations');
})().catch(error=>{console.error(error);process.exitCode=1;});
