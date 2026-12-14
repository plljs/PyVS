const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
function load(name){const m={exports:{}};const filename=path.join(ui,'src/utils',name+'.ts');vm.runInNewContext(ts.transpileModule(fs.readFileSync(filename,'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText,{module:m,exports:m.exports,require:n=>load(n.replace('./',''))});return m.exports;}
const {explicitToolName,toolDetails}=load('toolPresentation');
assert.equal(explicitToolName('Edit',{file_path:'test.py'},null),'Edit');
assert.equal(explicitToolName('tool_result',null,{tool_name:'Read'}),'Read');
assert.equal(explicitToolName('McpCall',{server:'kicad',name:'create_board'},null),'kicad / create_board');
assert.equal(explicitToolName('unknown',{name:'create_circle'},null),undefined);
const details=toolDetails({arguments:{command:'pwsh run.ps1',file_path:'D:/test.py',cwd:'D:/work',timeout_ms:0,expires_at:'2026-10-10T00:00:00Z',run_in_background:false,api_key:'SECRET',content:'LARGE BODY'}});
for(const value of ['pwsh run.ps1','D:/test.py','D:/work','0 ms','2026-10-10T00:00:00Z','false']) assert.ok(details.some(item=>item.value===value),value);
assert.ok(!JSON.stringify(details).includes('SECRET'));assert.ok(!JSON.stringify(details).includes('LARGE BODY'));
assert.equal(toolDetails({timeout:30})[0].value,'30');
assert.equal(toolDetails({timeoutSeconds:30})[0].value,'30 秒');
assert.equal(toolDetails({}, {output_file:'image.png'})[0].value,'image.png');
console.log('PASS: actual tool identity, MCP identity, nested arguments, paths, command, timeout, expiry, zero/false, secret exclusions');
