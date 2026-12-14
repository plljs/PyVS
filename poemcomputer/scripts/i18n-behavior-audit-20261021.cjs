const fs = require('node:fs'), path = require('node:path'), vm = require('node:vm'), assert = require('node:assert/strict');
const root = path.resolve(__dirname, '..'), ui = path.join(root, 'crates/poem-gui/ui');
const ts = require(path.join(ui, 'node_modules/typescript'));
const dict = Object.fromEntries(['en-US','zh-CN'].map(l => [l, JSON.parse(fs.readFileSync(path.join(ui,'src/locales',l+'.json'),'utf8'))]));
const config = {language:'en-US'};
function transpile(file, deps) {
  const m = {exports:{}};
  vm.runInNewContext(ts.transpileModule(fs.readFileSync(file,'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText,{module:m,exports:m.exports,require:n=>deps[n]||{},console,fetch:async()=>({ok:false})});
  return m.exports;
}
(async()=>{
  const i18n=transpile(path.join(ui,'src/i18n.ts'),{'@tauri-apps/api/core':{invoke:async(_,p)=>dict[p.locale]},react:{},'./stores/useConfigStore':{useConfigStore:{getState:()=>({config})}}});
  await i18n.initializeI18n();
  const results = [];
  results.push({case:'English requested before English resource loaded',actual:i18n.translate('en-US','common.cancel')});
  assert.equal(results[0].actual,'common.cancel');
  await i18n.loadLocale('en-US');
  assert.equal(i18n.translate('en-US','common.cancel'),'Cancel');
  const errors=transpile(path.join(ui,'src/utils/errors.ts'),{'../i18n':i18n});
  results.push({case:'formatInvokeError omitted language despite English store',actual:errors.formatInvokeError({message_key:'gui.config.saveFailed',detail:'audit-detail'})});
  assert.equal(results[1].actual,dict['zh-CN']['gui.config.saveFailed'].replace('{detail}','audit-detail'));
  results.push({case:'Backend key absent from both dictionaries falls back to raw detail',actual:errors.formatInvokeError({message_key:'gui.queryFailed',detail:'raw backend message'},'en-US')});
  assert.equal(results[2].actual,'raw backend message');
  for(const key of ['agentCatalog.type.mcp','agentCatalog.type.skill','agentCatalog.type.agent','agentCatalog.fallback.mcp','agentCatalog.fallback.skill']){
    assert.equal(i18n.translate('en-US',key),key);
    results.push({case:'Missing English key '+key,actual:i18n.translate('en-US',key)});
  }
  // TypeScript AST: exact direct t('...') and translate(language,'...') calls.
  const refs=[], dynamic=[], literalCounts={};
  function scan(dir){for(const e of fs.readdirSync(dir,{withFileTypes:true})){
    const p=path.join(dir,e.name);if(e.isDirectory()){if(e.name!=='locales')scan(p);continue;}
    if(!/\.tsx?$/.test(e.name))continue;
    const source=ts.createSourceFile(p,fs.readFileSync(p,'utf8'),ts.ScriptTarget.Latest,true);
    let literals=0;
    function visit(n){
      if((ts.isStringLiteralLike(n)||ts.isJsxText(n))&&/[\u4e00-\u9fff]/.test(n.text))literals++;
      if(ts.isCallExpression(n)&&ts.isIdentifier(n.expression)&&['t','translate'].includes(n.expression.text)){
        const arg=n.arguments[n.expression.text==='translate'?1:0];
        const entry={file:path.relative(root,p).replaceAll('\\','/'),line:source.getLineAndCharacterOfPosition(n.getStart()).line+1};
        if(arg&&ts.isStringLiteralLike(arg)&&!arg.text.includes('${'))refs.push({...entry,key:arg.text});else dynamic.push(entry);
      }
      ts.forEachChild(n,visit);
    }visit(source);if(literals)literalCounts[path.relative(root,p).replaceAll('\\','/')]=literals;
  }}scan(path.join(ui,'src'));
  const missing=refs.filter(r=>!(r.key in dict['en-US'])||!(r.key in dict['zh-CN']));
  const report={behavior:results,static_calls:refs.length,dynamic_calls:dynamic.length,missing,files_with_cjk_literals:Object.keys(literalCounts).length,cjk_literal_nodes:Object.values(literalCounts).reduce((a,b)=>a+b,0),top_cjk_files:Object.fromEntries(Object.entries(literalCounts).sort((a,b)=>b[1]-a[1]).slice(0,30))};
  fs.writeFileSync(path.join(root,'artifacts/i18n-audit-20261021/frontend-ast-and-behavior.json'),JSON.stringify(report,null,2));
  console.log(JSON.stringify(report,null,2));
})().catch(e=>{console.error(e);process.exitCode=1;});
