const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const ts=require('../crates/poem-gui/ui/node_modules/typescript');
const root=path.resolve(__dirname,'..');
const app=fs.readFileSync(path.join(root,'crates/poem-gui/src/app.rs'),'utf8');
const schema=fs.readFileSync(path.join(root,'crates/poem-config/src/settings_patch.rs'),'utf8');
const fields=[...schema.slice(schema.indexOf('pub const FIELDS'),schema.indexOf('/// Extract')).matchAll(/"([a-z_]+)"/g)].map(match=>match[1]);
const directory=path.join(root,'crates/poem-gui/ui/src/components/settings');
const files=fs.readdirSync(directory).filter(name=>name.endsWith('.tsx')).map(name=>path.join(directory,name));
files.push(path.join(root,'crates/poem-gui/ui/src/stores/useConfigStore.ts'));
const commands=[];let dto=[];
for(const file of files){const source=ts.createSourceFile(file,fs.readFileSync(file,'utf8'),ts.ScriptTarget.Latest,true,file.endsWith('tsx')?ts.ScriptKind.TSX:ts.ScriptKind.TS);
 function visit(node){
  if(ts.isCallExpression(node)&&node.expression.getText(source)==='invoke'&&node.arguments[0]&&ts.isStringLiteral(node.arguments[0])){
   const name=node.arguments[0].text;commands.push({file:path.relative(root,file).replace(/\\/g,'/'),line:source.getLineAndCharacterOfPosition(node.getStart(source)).line+1,command:name,registered:new RegExp('::'+name+'\\s*[,\\]]').test(app)});
  }
  if(ts.isFunctionDeclaration(node)&&node.name?.text==='toSaveAppConfig'){
   const statement=node.body.statements.find(node=>ts.isReturnStatement(node));dto=statement.expression.properties.map(property=>property.name.getText(source));
  }
  ts.forEachChild(node,visit);
 }
 visit(source);
}
const missing=commands.filter(entry=>!entry.registered),unknown=dto.filter(field=>!fields.includes(field));
const result={scope:'Static audit of direct settings component/store invokes and serialized configuration fields; indirect/dynamic calls and live external services require separate validation.',editableFieldCount:fields.length,serializedFieldCount:dto.length,editableFields:fields,unregisteredCommands:missing,unsupportedSerializedFields:unknown,commands};
const output=path.join(root,'artifacts/settings-save-audit-20261029');fs.mkdirSync(output,{recursive:true});fs.writeFileSync(path.join(output,'inventory.json'),JSON.stringify(result,null,2));
assert.deepEqual(missing,[]);assert.deepEqual(unknown,[]);
console.log(`PASS: ${commands.length} direct command references are registered; ${dto.length} serialized fields match ${fields.length} native editable fields. No user settings or secrets read.`);
