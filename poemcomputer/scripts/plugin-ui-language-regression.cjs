const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript')),React=require(path.join(ui,'node_modules/react')),server=require(path.join(ui,'node_modules/react-dom/server'));
const source=fs.readFileSync(path.join(ui,'src/components/settings/PluginsSettings.tsx'),'utf8');
function transpile(file,deps){const m={exports:{}};vm.runInNewContext(ts.transpileModule(fs.readFileSync(file,'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,jsx:ts.JsxEmit.ReactJSX,target:ts.ScriptTarget.ES2022}}).outputText,{module:m,exports:m.exports,require:n=>deps[n]||{},navigator:{clipboard:{writeText:async()=>{}}}});return m.exports;}
const paths=transpile(path.join(ui,'src/utils/pathDisplay.ts'),{});
assert.equal(paths.normalizeDisplayPath('\\\\?\\D:\\project\\file.py'),'D:\\project\\file.py');
assert.equal(paths.normalizeDisplayPath('\\\\?\\UNC\\server\\share\\x'),'\\\\server\\share\\x');
const fixture={id:'bundle:archify',runtimeId:'archify',name:'Architecture and website design',kind:'skill',origin:'bundled',description:'Bundled package; original directory structure preserved',detail:'bundled',source:'\\\\?\\D:\\project\\SKILL.md',enabled:true,toggleSupported:false,categories:['skill'],children:[],tags:[],status:'enabled'};
for(const locale of ['zh-CN','en-US']){
 const dictionary=JSON.parse(fs.readFileSync(path.join(ui,'src/locales',locale+'.json'),'utf8'));
 assert.deepEqual(dictionary,JSON.parse(fs.readFileSync(path.join(ui,'../resources/language',locale+'.json'),'utf8')),'build language resources must match canonical sources');
 for(const [,key] of source.matchAll(/\bt\('([^']+)'/g))assert(dictionary[key],`${locale}: ${key}`);
 let index=0;const state=[false,[fixture],[],false,null,'','all','all','all',new Set()];
 const t=(key,params={})=>{assert(dictionary[key],`${locale}: missing ${key}`);return Object.entries(params).reduce((v,[k,n])=>v.replaceAll('{'+k+'}',String(n)),dictionary[key]);};
 const deps={'../common/PluginIcon':{PluginIcon:()=>React.createElement('svg')},'./SettingsFieldHelp':{SettingsFieldHelp:({children})=>children,SettingsHelpIcon:()=>null},'../common/PluginMarketplaceModal':{PluginMarketplaceModal:()=>null},'../plugins/McpConnectionsPanel':{McpConnectionsPanel:()=>null},react:{...React,useState:()=>[state[index++],()=>{}],useRef:()=>({current:0}),useCallback:f=>f,useEffect:()=>{},useMemo:f=>f()},'react/jsx-runtime':require(path.join(ui,'node_modules/react/jsx-runtime')),'lucide-react':new Proxy({},{get:()=>()=>React.createElement('svg')}),'../../i18n':{useI18n:()=>({t})},'../../utils/pathDisplay':paths,'../../utils/pluginCatalog':{filterExtensions:items=>items},'../../stores/useConfigStore':{useConfigStore:()=>''},'../../stores/useUIStore':{useUIStore:{}},'../../utils/errors':{formatInvokeError:String}};
 const {PluginsSettings}=transpile(path.join(ui,'src/components/settings/PluginsSettings.tsx'),deps);const html=server.renderToStaticMarkup(PluginsSettings());
 fs.writeFileSync(path.resolve(__dirname,`../artifacts/plugin-ui-${locale}.html`),html);
 assert(!html.includes('plugins.settings.'),html);assert(!html.includes('settings.plugins'));assert(!html.includes('\\\\?\\'));assert(html.includes('plugin-filter-grid'));assert.equal((html.match(/<select/g)||[]).length,3);
 if(locale==='zh-CN'){assert(html.includes('建筑与网站设计'));assert(!html.includes('Architecture and website design'));assert(!html.includes('Bundled package'));assert(!html.includes(' · enabled'));}
}
console.log('PASS: plugin page renders both locales, all labels exist, language resources match, paths normalize, filters have dedicated grid');
