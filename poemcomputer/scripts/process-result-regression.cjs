const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
const React=require(path.join(ui,'node_modules/react')),server=require(path.join(ui,'node_modules/react-dom/server'));
const labels=JSON.parse(fs.readFileSync(path.join(ui,'src/locales/zh-CN.json'),'utf8'));
const deps={
 'react/jsx-runtime':require(path.join(ui,'node_modules/react/jsx-runtime')),
 '../../stores/useConfigStore':{useConfigStore:{getState:()=>({config:{language:'zh-CN'}})}},
 '../../i18n':{translate:(_,key)=>labels[key]||key},
 '../../utils/toolValues':{parseToolValue:v=>{try{return JSON.parse(v)}catch{return v}},findAsyncAgentLaunch:()=>null},
 '../../utils/pathDisplay':{normalizeDisplayPath:v=>v},
 '../../utils/chatMedia':{toolMedia:()=>[],uniqueMedia:v=>v},
 './ChatMediaCard':{ChatMediaGallery:()=>null},
 './CodeBlock':{inferCodeLanguage:()=> 'text',CodeBlock:({code})=>React.createElement('pre',null,code)},
};
const m={exports:{}};vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(ui,'src/components/common/StructuredToolValue.tsx'),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,jsx:ts.JsxEmit.ReactJSX}}).outputText,{module:m,exports:m.exports,require:n=>deps[n]||{}});
const render=value=>server.renderToStaticMarkup(React.createElement(m.exports.StructuredToolValue,{value}));
const html=render(JSON.stringify({behavior:'allow',permission:'resolved',message:'saved rule'}));
assert.ok(html.includes('允许')&&html.includes('审批状态')&&html.includes('已处理')&&html.includes('saved rule'));assert.ok(!html.includes('<pre'));
assert.ok(render({stdout:'actual shell output',exitCode:0}).includes('actual shell output'));
assert.ok(render({custom_property:'visible value'}).includes('custom_property'));
console.log('PASS: parsed permission result, readable values, shell output preserved, unknown field names preserved');

const params=server.renderToStaticMarkup(React.createElement(m.exports.StructuredToolValue,{inlineParameters:true,value:{output_mode:'files_with_matches',path:'poemcli/rust',pattern:'build|render',limit:0,enabled:false,empty:'',nested:{a:1},items:['x','y']}}));
for(const text of ['tool-parameter-line','files_with_matches','poemcli/rust','build|render','0','false','nested','items']) assert.ok(params.includes(text),text);
assert.ok(!params.includes('<pre')); assert.ok(!params.includes('<br'));assert.equal((params.match(/class="tool-parameter-entry"/g)||[]).length,8);
console.log('PASS: one-row parameters retain unknown keys, nested objects, arrays, empty strings, zero and false');
