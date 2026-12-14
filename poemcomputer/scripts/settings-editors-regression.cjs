const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ts=require('../crates/poem-gui/ui/node_modules/typescript');
const source=fs.readFileSync(path.join(__dirname,'../crates/poem-gui/ui/src/components/settings/settingsDrafts.ts'),'utf8');
const moduleObject={exports:{}};
vm.runInNewContext(ts.transpileModule(source,{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText,{module:moduleObject,exports:moduleObject.exports});
const registry=moduleObject.exports;
(async()=>{
 let saves=0,discards=0,scope;const remove=registry.registerSettingsEditor('clean',{dirty:false,save:async()=>{saves++;},discard:()=>{discards++;}});
 assert.equal(registry.hasSettingsDrafts(),false);await registry.flushSettingsDrafts();assert.equal(saves,0);
 const old=registry.registerSettingsEditor('edited',{dirty:true,save:async()=>{saves++;},discard:()=>{discards++;}});
 const invalid=registry.registerSettingsEditor('invalid',{dirty:true,validate:()=>{throw new Error('invalid editor');},save:async()=>{saves++;},discard:()=>{discards++;}});
 await assert.rejects(registry.flushSettingsDrafts(),/invalid editor/);assert.equal(saves,0);invalid();
 const replacement=registry.registerSettingsEditor('edited',{dirty:true,busy:true,save:async context=>{saves++;scope=context?.scope;},discard:()=>{discards++;}});
 old();assert.equal(registry.hasSettingsDrafts(),true);assert.equal(registry.hasBusySettingsEditors(),true);
 await registry.flushSettingsDrafts({scope:'user',workspace:'fixture'});assert.equal(saves,1);assert.equal(scope,'user');registry.discardSettingsDrafts();assert.equal(discards,2);
 replacement();remove();assert.equal(registry.hasSettingsDrafts(),false);
 console.log('PASS: clean editors do not save; all dirty editors validate before writes; replacement ownership, busy state and discard are retained.');
})().catch(error=>{console.error(error);process.exitCode=1;});
