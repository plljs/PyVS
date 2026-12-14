const fs=require('fs');const vm=require('vm');const assert=require('assert/strict');
const ts=require('../crates/poem-gui/ui/node_modules/typescript');
const source=fs.readFileSync('crates/poem-gui/ui/src/components/plugins/PluginRecoveryNotice.tsx','utf8');
const js=ts.transpileModule(source,{compilerOptions:{module:ts.ModuleKind.CommonJS,jsx:ts.JsxEmit.ReactJSX,target:ts.ScriptTarget.ES2022}}).outputText;
const moduleValue={exports:{}};const jsx=(type,props)=>({type,props:props||{}});
vm.runInNewContext(js,{exports:moduleValue.exports,module:moduleValue,require(name){if(name==='react/jsx-runtime')return {jsx,jsxs:jsx};if(name==='../../i18n')return {useI18n:()=>({t:key=>key})};throw Error(name);},JSON});
const render=moduleValue.exports.PluginRecoveryNotice;
function nodes(node){if(!node)return [];if(Array.isArray(node))return node.flatMap(nodes);if(typeof node!=='object')return [];return [node,...nodes(node.props.children)];}
let actions=[];const callbacks={onRecover:()=>actions.push('recover'),onPreserveSettings:()=>actions.push('preserve'),onRefresh:()=>actions.push('refresh'),onCopy:()=>actions.push('copy')};
const report={pending:false,busy:false,store:'D:/workspace/plugins',error:null,records:[]};
assert.equal(render({report,working:false,...callbacks}),null);
report.pending=true;report.busy=true;
let tree=nodes(render({report,working:false,...callbacks}));let buttons=tree.filter(n=>n.type==='button');
assert.equal(buttons[0].props.disabled,true);assert.equal(buttons[1].props.disabled,false);
buttons[1].props.onClick();buttons[2].props.onClick();assert.deepEqual(actions,['refresh','copy']);
report.busy=false;report.error='multiple_transactions_require_review';
report.records=[{file:'broken.json',recordValid:false,error:'malformed_or_unreadable_record',target:null}];
tree=nodes(render({report,working:true,...callbacks}));buttons=tree.filter(n=>n.type==='button');assert.equal(buttons[0].props.disabled,true);assert.equal(buttons[1].props.disabled,true);
assert.ok(tree.some(n=>n.props.role==='alert'));
const diagnostic=tree.find(n=>n.type==='textarea');assert.equal(diagnostic.props.readOnly,true);assert.deepEqual(JSON.parse(diagnostic.props.value),report);
tree=nodes(render({report,working:false,...callbacks}));buttons=tree.filter(n=>n.type==='button');assert.equal(buttons[0].props.disabled,true);
report.error=null;report.records=[{file:'conflict.json',kind:'single',canPreserveSettings:true,recordValid:true,error:'settings_conflict',target:'D:/workspace/plugins/base'}];
tree=nodes(render({report,working:false,...callbacks}));buttons=tree.filter(n=>n.type==='button');
const preserve=buttons.find(n=>n.props.children==='plugins.recovery.preserveSettings');assert.ok(preserve);assert.equal(preserve.props.disabled,false);preserve.props.onClick();assert.equal(actions.at(-1),'preserve');
tree=nodes(render({report,working:true,...callbacks}));assert.equal(tree.find(n=>n.type==='button'&&n.props.children==='plugins.recovery.preserveSettings').props.disabled,true);
for(const [error,kind,message] of [['settings_conflict','group','groupSettingsConflict'],['index_ownership_conflict','single','indexConflict'],['legacy_index_ownership_unavailable','single','legacyJournal']]){
 report.records=[{file:'blocked.json',recordValid:error!=='legacy_index_ownership_unavailable',error,target:null,kind,canPreserveSettings:false}];
 tree=nodes(render({report,working:false,...callbacks}));buttons=tree.filter(n=>n.type==='button');
 assert.equal(buttons[0].props.disabled,true);
 assert.ok(!buttons.some(n=>n.props.children==='plugins.recovery.preserveSettings'));
 assert.ok(tree.some(n=>n.props.role==='alert'&&n.props.children==='plugins.recovery.'+message));
 assert.equal(buttons.find(n=>n.props.children==='plugins.recovery.refresh').props.disabled,false);
}
report.records=[{file:'safe.json',recordValid:true,error:null,target:null}];
const fencedTree=nodes(render({report:{...report,error:'repair_in_progress',records:[]},working:false,...callbacks}));
assert.ok(fencedTree.some(n=>n.props.role==='alert'&&n.props.children==='plugins.recovery.repairInProgress'));
assert.equal(fencedTree.find(n=>n.type==='button'&&n.props.children==='plugins.recovery.retry').props.disabled,true);
const legacyReport={...report,records:[{file:'legacy.json',recordValid:false,error:'legacy_index_ownership_unavailable',target:null}]};
let previewCalls=0;
let previewTree=nodes(render({report:legacyReport,working:false,...callbacks,onPreview:()=>previewCalls++}));
const previewButton=previewTree.find(n=>n.type==='button'&&n.props.children==='plugins.recovery.preview');
assert.ok(previewButton);assert.equal(previewButton.props.disabled,false);previewButton.props.onClick();assert.equal(previewCalls,1);
previewTree=nodes(render({report:{...legacyReport,busy:true},working:false,...callbacks,onPreview:()=>previewCalls++}));
assert.equal(previewTree.find(n=>n.type==='button'&&n.props.children==='plugins.recovery.preview').props.disabled,true);
tree=nodes(render({report,working:false,...callbacks}));buttons=tree.filter(n=>n.type==='button');
assert.equal(buttons[0].props.disabled,false);buttons[0].props.onClick();assert.equal(actions.at(-1),'recover');
report.records=[{file:'old-host.json',recordValid:true,error:'settings_conflict',target:null}];
tree=nodes(render({report,working:false,...callbacks}));assert.ok(!tree.some(n=>n.type==='button'&&n.props.children==='plugins.recovery.preserveSettings'));
report.records=[{file:'single.json',recordValid:true,error:'settings_conflict',target:null,kind:'single',canPreserveSettings:true},{file:'foreign.json',recordValid:true,error:'index_ownership_conflict',target:null,kind:'single',canPreserveSettings:false}];
tree=nodes(render({report,working:false,...callbacks}));assert.ok(!tree.some(n=>n.type==='button'&&n.props.children==='plugins.recovery.preserveSettings'));
for(const locale of ['zh-CN','en-US']){const dict=JSON.parse(fs.readFileSync('crates/poem-gui/ui/src/locales/'+locale+'.json','utf8'));assert.deepEqual(dict,JSON.parse(fs.readFileSync('crates/poem-gui/resources/language/'+locale+'.json','utf8')));for(const match of source.matchAll(/'((?:plugins\.recovery\.)[^']+)'/g))assert.ok(dict[match[1]],'Missing recovery translation: '+locale+'/'+match[1]);}
const modal=fs.readFileSync('crates/poem-gui/ui/src/components/common/PluginMarketplaceModal.tsx','utf8');assert.ok(modal.includes("'inspect_plugin_recovery'"));assert.ok(modal.includes("'recover_plugin_transactions'"));
const app=fs.readFileSync('crates/poem-gui/src/app.rs','utf8');for(const command of ['inspect_plugin_recovery','recover_plugin_transactions'])assert.ok(app.includes('config::'+command));
console.log('PASS: recovery diagnostics remain readable, conflict warnings, busy/recovery controls, copy callbacks and native command registration');

