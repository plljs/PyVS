// Behavioral and resource regression: real translation modules, mocked desktop transport.
const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'..'),ui=path.join(root,'crates/poem-gui/ui'),src=path.join(ui,'src');
const ts=require(path.join(ui,'node_modules/typescript')),React=require(path.join(ui,'node_modules/react')),server=require(path.join(ui,'node_modules/react-dom/server'));
const dictionaries=Object.fromEntries(['en-US','zh-CN'].map(locale=>[locale,JSON.parse(fs.readFileSync(path.join(src,'locales',locale+'.json'),'utf8'))]));
const config={language:'en-US',theme:'dark',model:'test-model'};
const store=Object.assign(selector=>selector?selector({config}):{config,updateConfig:()=>{},saveConfigPatch:async()=>{}},{getState:()=>({config})});
const counts={};const cache=new Map();
function load(relative,overrides={}){
 const file=path.resolve(src,relative);if(cache.has(file))return cache.get(file);
 const m={exports:{}};cache.set(file,m.exports);
 const requireLocal=name=>{
  if(name in overrides)return overrides[name];
  if(name==='react')return React;if(name==='react/jsx-runtime')return require(path.join(ui,'node_modules/react/jsx-runtime'));
  if(name==='react-dom')return require(path.join(ui,'node_modules/react-dom'));
  if(name==='lucide-react')return require(path.join(ui,'node_modules/lucide-react'));
  if(name==='@tauri-apps/api/core')return {invoke:async(command,{locale}={})=>{assert.equal(command,'gui_load_locale');counts[locale]=(counts[locale]||0)+1;await Promise.resolve();return dictionaries[locale];}};
  if(name.endsWith('/stores/useConfigStore')||name==='./stores/useConfigStore')return {useConfigStore:store};
  if(name.endsWith('/stores/useUIStore'))return {useUIStore:()=>({openSettings:()=>{}})};
  if(name.endsWith('/utils/theme'))return {applyTheme:()=>{}};
  if(name.endsWith('/common/PluginIcon'))return {PluginIcon:()=>React.createElement('svg')};
  if(name.endsWith('/CodeBlock'))return {CodeBlock:({code})=>React.createElement('pre',null,code),inferCodeLanguage:()=> 'text'};
  if(name.endsWith('/StructuredToolValue'))return {StructuredToolValue:({value})=>React.createElement('pre',null,JSON.stringify(value))};
  if(name.endsWith('/ResourceLink'))return {ResourceLink:({children})=>React.createElement('span',null,children)};
  if(name.endsWith('.css'))return {};
  if(name.startsWith('.')){let p=path.resolve(path.dirname(file),name);if(!path.extname(p))p+=fs.existsSync(p+'.tsx')?'.tsx':'.ts';return load(path.relative(src,p));}
  throw Error('Unexpected import '+name+' in '+relative);
 };
 const code=ts.transpileModule(fs.readFileSync(file,'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022,jsx:ts.JsxEmit.ReactJSX}}).outputText;
 vm.runInNewContext(code,{module:m,exports:m.exports,require:requireLocal,console,fetch:async()=>({ok:false})},{filename:file});cache.set(file,m.exports);return m.exports;
}
(async()=>{
 const en=dictionaries['en-US'],zh=dictionaries['zh-CN'];
 assert.deepEqual(Object.keys(en).sort(),Object.keys(zh).sort(),'locale key parity');
 const params=value=>[...value.matchAll(/(?<!\{)\{([A-Za-z_][\w]*)\}(?!\})/g)].map(m=>m[1]).sort();
 for(const key of Object.keys(en)){assert.equal(typeof en[key],'string');assert(en[key].length&&zh[key].length,key);assert.deepEqual(params(en[key]),params(zh[key]),key);}
 for(const locale of Object.keys(dictionaries))assert.deepEqual(dictionaries[locale],JSON.parse(fs.readFileSync(path.join(ui,'../resources/language',locale+'.json'),'utf8')));
 const i18n=load('i18n.ts');
 await Promise.all(Array.from({length:20},()=>i18n.initializeI18n('en-US')));
 assert.equal(counts['en-US'],1);assert.equal(counts['zh-CN'],1);
 assert.equal(i18n.translate('en-US','ui.text.347dbd61a9a0',{p0:'{p1}',p1:'next'}),'Saved to {p1}; next','parameter values are not interpreted as translation templates');
 const errors=load('utils/errors.ts');
 const errorSource=fs.readFileSync(path.join(src,'utils/errors.ts'),'utf8').split('const codeToMessageKey')[1].split('};')[0];
 for(const match of errorSource.matchAll(/'[^']+'\s*:\s*'([^']+)'/g))assert(match[1] in en,`error mapping: ${match[1]}`);
 assert.equal(errors.formatInvokeError({message_key:'gui.config.saveFailed',detail:'test-detail'}),'Failed to save configuration: test-detail');
 assert(!errors.formatInvokeError({message_key:'gui.queryFailed',detail:'test-detail'}).startsWith('gui.'));
 const help=load('components/settings/settingHelpContent.ts').settingHelp;
 const appearance=load('utils/appearance.ts');
 const englishTitle=help['ActivationMemorySettings:0'].title;
 assert.equal(englishTitle,'Activation memory check interval');assert.equal(appearance.appearanceRegions[0][0],'app');
 config.language='zh-CN';assert.equal(help['ActivationMemorySettings:0'].title,'激活记忆检查间隔');assert.equal(appearance.appearanceRegions[0][1],'整体页面');
 config.language='en-US';assert.equal(help['ActivationMemorySettings:0'].title,englishTitle);assert.equal(appearance.appearanceRegions[0][1],'Entire application');
 const {ProductRail}=load('components/layout/ProductRail.tsx'),{ReasoningEffortPicker}=load('components/input/ReasoningEffortPicker.tsx'),{ToolResultView}=load('components/common/ToolResultView.tsx');
 const snapshots={};
 for(const locale of ['zh-CN','en-US']){
  config.language=locale;
  const html=server.renderToStaticMarkup(React.createElement(React.Fragment,null,React.createElement(ProductRail,{activeProduct:'PoemCode',onSelect:()=>{}}),React.createElement(ReasoningEffortPicker),React.createElement(ToolResultView,{toolName:'PowerShell',value:{stdout:'原始输出必须保留',stderr:'',exitCode:9,timed_out:true}})));
  assert(!html.includes('ui.text.'),html);assert(html.includes('原始输出必须保留'),'raw tool payload preserved');
  assert(html.includes(locale==='en-US'?'AI coding workspace':'AI 编程工作台'));assert(html.includes(locale==='en-US'?'Execution timed out':'执行超时'));snapshots[locale]=html;
 }
 // Validate static UI calls, static label keys, and backend message-key producers together.
 let checked=0;const missing=[];
 function walk(dir){for(const e of fs.readdirSync(dir,{withFileTypes:true})){const file=path.join(dir,e.name);if(e.isDirectory()){if(e.name!=='locales')walk(file);continue;}if(!/\.tsx?$/.test(file))continue;const source=ts.createSourceFile(file,fs.readFileSync(file,'utf8'),ts.ScriptTarget.Latest,true);function visit(n){
  if(ts.isStringLiteralLike(n)&&/^ui\.text\.[0-9a-f]{12}$/.test(n.text)){checked++;if(!(n.text in en))missing.push(n.text);}
  if(ts.isCallExpression(n)&&ts.isIdentifier(n.expression)&&['t','translate','translateCurrent'].includes(n.expression.text)){const arg=n.arguments[n.expression.text==='translate'?1:0];if(arg&&ts.isStringLiteralLike(arg)){checked++;if(!(arg.text in en))missing.push(path.relative(root,file)+': '+arg.text);}}
  ts.forEachChild(n,visit);
 }visit(source);}}
 walk(src);
 function backend(dir){for(const e of fs.readdirSync(dir,{withFileTypes:true})){const file=path.join(dir,e.name);if(e.isDirectory()){backend(file);continue;}if(!file.endsWith('.rs'))continue;const text=fs.readFileSync(file,'utf8').split('#[cfg(test)]')[0];for(const m of text.matchAll(/GuiError::coded\(\s*"[^"]+"\s*,\s*"([^"]+)"|\.with_message_key\(\s*"([^"]+)"/g)){const key=m[1]||m[2];checked++;if(!(key in en))missing.push(path.relative(root,file)+': '+key);}}}
 backend(path.join(ui,'../src'));
 for(const crate of ['poem-gui','poem-gui-core','poem-tui','poem-cli','poem-i18n']){
  function rustKeys(dir){for(const e of fs.readdirSync(dir,{withFileTypes:true})){const file=path.join(dir,e.name);if(e.isDirectory()){rustKeys(file);continue;}if(!file.endsWith('.rs'))continue;const text=fs.readFileSync(file,'utf8');for(const m of text.matchAll(/\b(?:t|t_with_params)\(\s*"((?:ui\.|gui\.text\.|tui\.(?:text|label)\.|i18n\.manager\.)[^"\s]+)"/g)){checked++;if(!(m[1] in en))missing.push(path.relative(root,file)+': '+m[1]);}}}
  rustKeys(path.join(root,'crates',crate,'src'));
 }
 assert.deepEqual(missing,[],'all statically referenced keys exist');
 const out=path.join(root,'artifacts/i18n-completion');fs.mkdirSync(out,{recursive:true});for(const [locale,html] of Object.entries(snapshots))fs.writeFileSync(path.join(out,'regression-'+locale+'.html'),html);
 console.log(`PASS: ${Object.keys(en).length} bilingual keys, placeholder parity, resource parity, ${checked} static references, cold-load deduplication, live label switching, current-language errors, bilingual SSR, raw payload preservation`);
})().catch(error=>{console.error(error);process.exitCode=1;});
