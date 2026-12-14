const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript')),React=require(path.join(ui,'node_modules/react')),server=require(path.join(ui,'node_modules/react-dom/server'));
function load(file,deps={}){const m={exports:{}};vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(ui,'src',file),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,jsx:ts.JsxEmit.ReactJSX,target:ts.ScriptTarget.ES2022}}).outputText,{module:m,exports:m.exports,require:n=>deps[n]||{}});return m.exports;}
const paths=load('utils/pathDisplay.ts');
assert.equal(paths.normalizeDisplayPath('\\\\?\\C:\\Users\\ljs\\file.py'),'C:\\Users\\ljs\\file.py');
assert.equal(paths.normalizeDisplayPath('\\\\?\\UNC\\server\\share\\file.py'),'\\\\server\\share\\file.py');
const deps={react:React,'react/jsx-runtime':require(path.join(ui,'node_modules/react/jsx-runtime')),'lucide-react':require(path.join(ui,'node_modules/lucide-react')),'../../utils/pathDisplay':paths};
const component=load('components/layout/ResourceWorkspace.tsx',deps);
const html=server.renderToStaticMarkup(React.createElement(component.ResourceWorkspace,{resource:{id:'file',kind:'file',target:'\\\\?\\C:\\Users\\ljs\\file.py',sessionId:'session',title:'file.py'},onDirtyChange:()=>{}}));
assert.ok(html.includes('title="C:\\Users\\ljs\\file.py"'));assert.ok(!html.includes('title="\\\\?\\'));
assert.equal((html.match(/class="resource-icon-button"/g)||[]).length,4);assert.equal((html.match(/role="tooltip"/g)||[]).length,4);
assert.ok(html.includes('复制文件路径 / Copy file path'));assert.ok(html.includes('<svg'));assert.ok(!html.includes('VS Code ↗'));
console.log('PASS: extended drive and UNC display paths, icon controls, bilingual accessible delayed tooltips');

let stateIndex=0;const states=[{path:'C:/file.py',kind:'code',content:'print(1)',revision:'r1'},'print(1)','',false,'preview',0];
const loaded=load('components/layout/ResourceWorkspace.tsx',{...deps,react:{...React,useState:()=>[states[stateIndex++],()=>{}]},'../common/CodeBlock':{CodeBlock:()=>null}});
const loadedHtml=server.renderToStaticMarkup(React.createElement(loaded.ResourceWorkspace,{resource:{id:'loaded',kind:'file',target:'C:/file.py',title:'file.py',sessionId:'session'},onDirtyChange:()=>{}}));
assert.equal((loadedHtml.match(/class="resource-icon-button"/g)||[]).length,8);assert.ok(loadedHtml.includes('aria-pressed="true"'));assert.ok(loadedHtml.includes('保存 · Ctrl+S / Save · Ctrl+S'));assert.ok(loadedHtml.includes('disabled=""'));
console.log('PASS: loaded-file preview/source/edit/save icons, selected mode and disabled save retained');
