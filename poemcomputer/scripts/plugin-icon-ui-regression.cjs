const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
function load(file,deps,extra={}){const m={exports:{}};vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(ui,file),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,jsx:ts.JsxEmit.ReactJSX,target:ts.ScriptTarget.ES2022}}).outputText,{module:m,exports:m.exports,require:n=>deps[n]||{},URL,window:{location:{origin:'https://tauri.localhost'}},...extra});return m.exports;}
const helper=load('src/utils/pluginIcons.ts',{});
assert.equal(helper.safePluginIcon('javascript:alert(1)'),undefined);
assert.equal(helper.safePluginIcon('file:///C:/private.png'),undefined);
assert.equal(helper.safePluginIcon('http://example.com/icon.png'),undefined);
assert.equal(helper.safePluginIcon('https://name:secret@example.com/icon.png'),undefined);
assert.equal(helper.safePluginIcon('data:text/html;base64,PHNjcmlwdD4='),undefined);
assert.equal(helper.safePluginIcon('https://example.com/icon.png'),'https://example.com/icon.png');
assert.equal(helper.safePluginIcon('http://127.0.0.1/icon.png'),'http://127.0.0.1/icon.png');
const data='data:image/png;base64,iVBORw0KGgo=';assert.equal(helper.safePluginIcon(data),data);
let failed;
const component=load('src/components/common/PluginIcon.tsx',{'react':{useState:()=>[failed,value=>{failed=value;}]},'react/jsx-runtime':{jsx:(type,props)=>({type,props})},'lucide-react':{Plug:'plug',Puzzle:'puzzle',Wrench:'wrench'},'../../utils/pluginIcons':helper});
let tree=component.PluginIcon({kind:'mcp',iconUrl:'https://example.com/broken.png',name:'Example'});
assert.equal(tree.props.children.type,'img');tree.props.children.props.onError();
tree=component.PluginIcon({kind:'mcp',iconUrl:'https://example.com/broken.png'});assert.equal(tree.props.children.type,'plug');
tree=component.PluginIcon({kind:'mcp',iconUrl:data});assert.equal(tree.props.children.type,'img','a new URL is retried after previous failure');
let revoked=false,drawArgs;
const upload=load('src/utils/pluginIcons.ts',{}, {URL:{createObjectURL:()=> 'blob:fixture',revokeObjectURL:()=>{revoked=true;}},Image:class{naturalWidth=800;naturalHeight=400;async decode(){}},document:{createElement:()=>({getContext:()=>({drawImage:(...args)=>{drawArgs=args;}}),toDataURL:()=>data})}});
(async()=>{
 await assert.rejects(()=>helper.preparePluginIcon({size:3*1024*1024,type:'image/png'}),/tooLarge/);
 await assert.rejects(()=>helper.preparePluginIcon({size:10,type:'text/html'}),/invalid/);
 assert.equal(await upload.preparePluginIcon({size:100,type:'image/png'}),data);assert(revoked);assert.equal(drawArgs[1],0);assert.equal(drawArgs[2],64);assert.equal(drawArgs[3],256);assert.equal(drawArgs[4],128);
 console.log('PASS: safe icon sources, broken-image fallback, new-image recovery, upload limits, proportional sizing and object URL cleanup');
})().catch(e=>{console.error(e);process.exitCode=1;});
