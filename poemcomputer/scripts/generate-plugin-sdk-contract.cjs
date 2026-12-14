// Generate SDK method identities from native registration; this grants no access.
const fs=require('node:fs'),path=require('node:path');
const root=path.resolve(__dirname,'..');
const source=fs.readFileSync(path.join(root,'crates/poem-plugins/src/host_contract.rs'),'utf8');
function section(name){const match=source.match(new RegExp('pub const '+name+'\\s*:[^=]+=\\s*&?\\s*\\[([\\s\\S]*?)\\];'));if(!match)throw Error('Missing native registry '+name);return match[1];}
function pairs(name){
 const body=section(name).replace(/\/\*[\s\S]*?\*\//g,'').replace(/\/\/[^\n]*/g,'');
 const pattern=/\(\s*"([^"]+)"\s*,\s*"([^"]+)"\s*,?\s*\)/g;
 const entries=[...body.matchAll(pattern)].map(([,method,scope])=>({method,scope}));
 if(body.replace(pattern,'').replace(/[\s,]/g,''))throw Error('Unsupported registry syntax in '+name);
 return entries;
}
const version=Number(source.match(/pub const SDK_VERSION:\s*u32\s*=\s*(\d+)/)?.[1]);
if(!version)throw Error('Missing SDK version');
function strings(name){
 const body=section(name).replace(/\/\*[\s\S]*?\*\//g,'').replace(/\/\/[^\n]*/g,'');
 const pattern=/"([^"\\]+)"/g;
 const values=[...body.matchAll(pattern)].map(match=>match[1]);
 if(body.replace(pattern,'').replace(/[\s,]/g,'')||new Set(values).size!==values.length)throw Error('Unsupported or duplicate registry strings in '+name);
 return values;
}
const scopes=strings('SCOPES');
const errorCodes=strings('ERROR_CODES');
const nativeErrors=fs.readFileSync(path.join(root,'crates/poem-gui/src/commands/plugin_host_errors.rs'),'utf8');
for(const [,code] of nativeErrors.matchAll(/"(plugin\.[a-z_]+)"/g))if(!errorCodes.includes(code))throw Error('Unregistered native error code '+code);
const methods=pairs('METHODS'),secondary=pairs('SECONDARY_METHODS');
if(!methods.length||new Set(methods.map(item=>item.method)).size!==methods.length)throw Error('Empty or duplicate native methods');
for(const item of [...methods,...secondary])if(!scopes.includes(item.scope))throw Error('Unknown scope '+item.scope);
// These two controls are resolved by the native task dispatcher against the
// original request and have no independent blanket permission.
const controls=strings('CONTROL_METHODS'),metadata=strings('METADATA_METHODS');
const taskStatuses=strings('TASK_RECEIPT_STATUSES'),taskCancelStatuses=strings('TASK_CANCEL_STATUSES');
const names=[...methods.map(item=>item.method),...controls,...metadata];
if(new Set(names).size!==names.length)throw Error('Overlapping native method registries');
const contract={sdkVersion:version,authorization:'Declarations and discovery do not grant permission. Secondary scopes are conditional; native authorization remains authoritative.',methods,conditionalSecondaryScopes:secondary,taskControls:controls,metadataMethods:metadata,errorCodes};
const contractPath=path.join(root,'crates/poem-plugins/sdk/host-contract.json');
const callSchemaPath=path.join(root,'crates/poem-plugins/sdk/host-call.schema.json');
const errorSchemaPath=path.join(root,'crates/poem-plugins/sdk/host-error.schema.json');
const settingsSchemaPath=path.join(root,'crates/poem-plugins/sdk/host-settings.schema.json');
const mcpSchemaPath=path.join(root,'crates/poem-plugins/sdk/host-mcp.schema.json');
const toolSchemaPath=path.join(root,'crates/poem-plugins/sdk/host-tools.schema.json');
function numeric(name){const expression=source.match(new RegExp('pub const '+name+':\\s*usize\\s*=\\s*([^;]+);'))?.[1]?.trim();if(!expression||!/^\d[\d_]*(?:\s*\*\s*\d[\d_]*)*$/.test(expression))throw Error('Unsupported native bound '+name);const value=expression.split('*').reduce((product,part)=>product*Number(part.replaceAll('_','').trim()),1);if(!Number.isSafeInteger(value)||value<=0)throw Error('Invalid native bound '+name);return value;}
const settingKeys={type:'array',minItems:1,maxItems:numeric('MAX_SETTINGS_KEYS'),items:{type:'string',minLength:1,maxLength:numeric('MAX_SETTING_PATH_BYTES'),pattern:'^[^*.]+(?:\\.[^*.]+)*$','x-poem-maxUtf8Bytes':numeric('MAX_SETTING_PATH_BYTES'),description:'Native validation additionally enforces the UTF-8 byte limit; maxLength counts characters.'}};
const settingsSchema={
 $schema:'https://json-schema.org/draft/2020-12/schema',title:'Poem settings method parameter and result shapes',
 description:'Parameter and result shapes. Native UTF-8 byte limits, nested setting-value validation, secret/security authorization and runtime application rules remain authoritative.',
 $defs:{
  read:{type:'object',additionalProperties:false,properties:{keys:settingKeys,includeSecrets:{type:'boolean'}}},
  describe:{type:'object',additionalProperties:false,properties:{keys:settingKeys}},
  patch:{type:'object',additionalProperties:false,required:['updates'],properties:{updates:{type:'object'},scope:{enum:['user','workspace']}}},
 },
 oneOf:['read','describe','patch'].map(name=>({type:'object',additionalProperties:false,required:name==='patch'?['method','params']:['method'],properties:{method:{const:'settings.'+name},params:{$ref:'#/$defs/'+name}}})),
};
settingsSchema.$defs.readResult={type:'object',additionalProperties:false,required:['config'],properties:{config:{type:'object',description:'Selected settings; individual setting-value schemas are not covered here.'},sources:{type:'array',items:{type:'string'}},workspace:{type:'string'},has_workspace_config:{type:'boolean'}}};
settingsSchema.$defs.settingField={type:'object',additionalProperties:false,required:['path','type','sensitive','securityManaged','requiredWriteScopes','scopes','application'],properties:{path:{type:'string'},type:{enum:['array','boolean','number','nullable','string']},sensitive:{type:'boolean'},securityManaged:{type:'boolean'},requiredWriteScopes:{type:'array',items:{enum:scopes}},scopes:{type:'array',items:{enum:['user','workspace']}},application:{enum:['restart','next_query']}}};
settingsSchema.$defs.describeResult={type:'object',additionalProperties:false,required:['fields','actions','arrayUpdates','runtimeApplication','nativeProcessSandbox'],properties:{fields:{type:'array',items:{$ref:'#/$defs/settingField'}},actions:{type:'array',items:{enum:['settings.read','settings.patch','ui.settings']}},arrayUpdates:{const:'replace'},runtimeApplication:{const:'next_query'},nativeProcessSandbox:{const:'not_os_isolated'}}};
settingsSchema.$defs.patchResult={type:'object',additionalProperties:false,required:['path','application'],properties:{path:{type:'string'},application:{type:'string'}}};
contract.methodSchemas=Object.fromEntries(['read','describe','patch'].map(name=>['settings.'+name,{params:'host-settings.schema.json#/$defs/'+name,result:'host-settings.schema.json#/$defs/'+name+'Result'}]));
// Keep the plugin result shape aligned with the actual serialized GUI DTO.
// Option fields are emitted as null (there is no skip_serializing_if).
const mcpDto=fs.readFileSync(path.join(root,'crates/poem-gui-core/src/mcp.rs'),'utf8').match(/pub struct GuiMcpServer\s*\{([\s\S]*?)\n\}/)?.[1];
const mcpFields=[['id','String'],['name','String'],['status','String'],['server_type','String'],['source_path','Option<String>'],['detail','Option<String>'],['command','Option<String>'],['url','Option<String>'],['disabled','bool'],['tool_count','Option<usize>'],['resource_count','Option<usize>']];
const actualMcpFields=[...(mcpDto||'').matchAll(/pub\s+(\w+)\s*:\s*([^,]+),/g)].map(([,name,type])=>[name,type.trim()]);
if(JSON.stringify(actualMcpFields)!==JSON.stringify(mcpFields)||!/#\[serde\(rename = "type"\)\]\s*pub server_type: String/.test(mcpDto)||/skip_serializing|flatten|rename_all/.test(mcpDto))throw Error('GUI MCP DTO changed; review MCP SDK result schema');
const mcpId={type:'string',minLength:1,maxLength:numeric('MAX_MCP_SERVER_ID_BYTES'),pattern:'[^\\u0009-\\u000D \\u0085\\u00A0\\u1680\\u2000-\\u200A\\u2028\\u2029\\u202F\\u205F\\u3000]','x-poem-maxUtf8Bytes':numeric('MAX_MCP_SERVER_ID_BYTES'),description:'Exact server ID, preserved without trimming. Must contain a non-whitespace character under Rust str::trim; native validation also enforces the UTF-8 byte limit.'};
const nullableString={type:['string','null']},nullableCount={type:['integer','null'],minimum:0};
const mcpSchema={
 $schema:'https://json-schema.org/draft/2020-12/schema',title:'Poem MCP management method parameters and results',
 description:'Business parameters only; transport _requestId is stripped before validation. No permission is granted. UTF-8 byte bounds remain authoritative in native admission. Status and transport are dynamic strings.',
 $defs:{
  list:{type:'object',additionalProperties:false,properties:{}},
  serverId:mcpId,
  server:{type:'object',additionalProperties:false,required:mcpFields.map(([name])=>name==='server_type'?'type':name),properties:{id:{type:'string'},name:{type:'string'},status:{type:'string'},type:{type:'string'},source_path:nullableString,detail:{type:'null'},command:{type:'null'},url:{type:'null'},disabled:{type:'boolean'},tool_count:nullableCount,resource_count:nullableCount}},
  serverList:{type:'array',items:{$ref:'#/$defs/server'}},
 },
};
for(const name of ['connect','disconnect','reconnect'])mcpSchema.$defs[name]={type:'object',additionalProperties:false,required:['id'],properties:{id:{$ref:'#/$defs/serverId'}}};
const mcpMethods=['list','connect','disconnect','reconnect'];
mcpSchema.oneOf=mcpMethods.map(name=>({type:'object',additionalProperties:false,required:name==='list'?['method']:['method','params'],properties:{method:{const:'mcp.'+name},params:{$ref:'#/$defs/'+name}}}));
for(const name of mcpMethods)contract.methodSchemas['mcp.'+name]={params:'host-mcp.schema.json#/$defs/'+name,result:'host-mcp.schema.json#/$defs/serverList'};
const mcpRequestText={...mcpId,maxLength:numeric('MAX_MCP_REQUEST_TEXT_BYTES'),'x-poem-maxUtf8Bytes':numeric('MAX_MCP_REQUEST_TEXT_BYTES')};
const mcpReads=require('./plugin-mcp-read-schemas.cjs')(mcpRequestText,nullableString,numeric('MAX_MCP_PROMPT_ARGUMENTS'),numeric('MAX_MCP_PROMPT_ARGUMENT_KEY_BYTES'),numeric('MAX_MCP_PROMPT_ARGUMENT_VALUE_BYTES'));
Object.assign(mcpSchema.$defs,mcpReads.defs);
for(const [name,definition] of Object.entries(mcpReads.methods)){
 mcpSchema.oneOf.push({type:'object',additionalProperties:false,required:['method','params'],properties:{method:{const:'mcp.'+name},params:{$ref:'#/$defs/'+definition}}});
 contract.methodSchemas['mcp.'+name]={params:'host-mcp.schema.json#/$defs/'+definition,result:'host-mcp.schema.json#/$defs/'+definition+'Result'};
}
const toolText={...mcpId,maxLength:numeric('MAX_TOOL_REQUEST_TEXT_BYTES'),'x-poem-maxUtf8Bytes':numeric('MAX_TOOL_REQUEST_TEXT_BYTES'),description:'Exact nonblank tool name or session ID; native UTF-8 limits and authorization remain authoritative.'};
const toolSchema=require('./plugin-tool-schemas.cjs')(toolText,mcpSchema.$defs.server);
const storageSchemaPath=path.join(root,'crates/poem-plugins/sdk/host-storage.schema.json');
const storageSchema=require('./plugin-storage-schemas.cjs')();
const storageMethods=['get','readVersioned','set','remove','compareAndSet'];
for(const name of storageMethods)contract.methodSchemas['storage.'+name]={params:'host-storage.schema.json#/$defs/'+name,result:'host-storage.schema.json#/$defs/'+name+'Result'};
const migrationSchemaPath=path.join(root,'crates/poem-plugins/sdk/host-migrations.schema.json');
const migrationContracts=require('./plugin-migration-schemas.cjs')(storageSchema.$defs.get.properties.key,toolText);
const migrationSchema=migrationContracts.schema;
const migrationNative=fs.readFileSync(path.join(root,'crates/poem-plugins/src/storage_migration.rs'),'utf8');
for(const [name,expected]of Object.entries({
 Status:[['current_version','u32'],['target_version','u32'],['revision','String'],['pending','bool'],['backup_available','bool'],['migration_required','bool']],
 Preview:[['revision','String'],['pending','bool'],['backup_available','bool'],['keys','Vec<String>'],['from_version','u32'],['to_version','u32'],['journal_id','Option<String>']],
 StoredValue:[['exists','bool'],['value','Value'],['revision','String']],
 Snapshot:[['status','Status'],['values','BTreeMap<String, StoredValue>']]
})){
 const match=migrationNative.match(new RegExp('((?:#\\[[^\\n]*\\]\\s*)*)pub struct '+name+'\\s*\\{([\\s\\S]*?)\\n\\}'));
 const fields=[...(match?.[2]||'').matchAll(/^\s*pub\s+(\w+)\s*:\s*(.+),\s*$/gm)].map(([,field,type])=>[field,type.trim()]);
 if(JSON.stringify(fields)!==JSON.stringify(expected)||/rename|skip_serializing|flatten/.test(match?.[0]||''))throw Error('Native migration DTO changed; review schema/types: '+name);
}

for(const [name,params]of Object.entries(migrationContracts.methods))contract.methodSchemas['storage.migrations.'+name]={params:'host-migrations.schema.json#/$defs/'+params,result:'host-migrations.schema.json#/$defs/'+name+'Result'};
const toolMethods=['list','describe','call'];
for(const name of toolMethods)contract.methodSchemas['tools.'+name]={params:'host-tools.schema.json#/$defs/'+name,result:'host-tools.schema.json#/$defs/'+name+'Result'};
const pageSchemaPath=path.join(root,'crates/poem-plugins/sdk/host-pages.schema.json');
const pageMethods=['list','create','open','remove'];
const pageSchema=require('./plugin-page-schemas.cjs')({type:'string',minLength:1,pattern:mcpId.pattern},numeric('MAX_PLUGIN_PAGE_TITLE_CHARS'),numeric('MAX_PLUGIN_PAGE_HTML_BYTES'),numeric('MAX_PLUGIN_PAGES'));
for(const name of pageMethods)contract.methodSchemas['pages.'+name]={params:'host-pages.schema.json#/$defs/'+name,result:'host-pages.schema.json#/$defs/'+name+'Result',nativeResult:'host-pages.schema.json#/$defs/'+name+'NativeResult'};
const contributionSchemaPath=path.join(root,'crates/poem-plugins/sdk/host-contributions.schema.json');
const contributionContracts=require('./plugin-contribution-schemas.cjs')({type:'string',minLength:1,pattern:mcpId.pattern},numeric('MAX_TOOL_REQUEST_TEXT_BYTES'),numeric('MAX_PLUGIN_PAGE_HTML_BYTES'));
const contributionSchema=contributionContracts.schema;
for(const [method,key] of Object.entries(contributionContracts.methods))contract.methodSchemas[method]={params:'host-contributions.schema.json#/$defs/'+key,result:'host-contributions.schema.json#/$defs/'+key+'Result',nativeResult:'host-contributions.schema.json#/$defs/'+key+'NativeResult'};
const workspaceResourceSchemaPath=path.join(root,'crates/poem-plugins/sdk/host-workspace-resources.schema.json');
const settingsTabs=strings('SETTINGS_TABS');
const settingsStoreSource=fs.readFileSync(path.join(root,'crates/poem-gui/ui/src/stores/useUIStore.ts'),'utf8');
const uiSettingsTabs=[...(settingsStoreSource.match(/export type BuiltinSettingsTab\s*=\s*([^;]+);/)?.[1]||'').matchAll(/'([^']+)'/g)].map(match=>match[1]);
if(JSON.stringify([...uiSettingsTabs].sort())!==JSON.stringify([...settingsTabs].sort()))throw Error('Native and UI settings tabs differ');
const workspaceResourceContracts=require('./plugin-workspace-resource-schemas.cjs')({type:'string',minLength:1,pattern:mcpId.pattern},settingsTabs);
const workspaceResourceSchema=workspaceResourceContracts.schema;
for(const [method,key] of Object.entries(workspaceResourceContracts.methods))contract.methodSchemas[method]={params:'host-workspace-resources.schema.json#/$defs/'+key,result:'host-workspace-resources.schema.json#/$defs/'+key+'Result',...(method==='documents.open'?{nativeResult:'host-workspace-resources.schema.json#/$defs/documentOpenNativeResult'}:{})};
const extensionSchemaPath=path.join(root,'crates/poem-plugins/sdk/host-extensions.schema.json');
const extensionContracts=require('./plugin-extension-schemas.cjs')({type:'string',minLength:1,maxLength:1000000,'x-poem-maxUtf8Bytes':1000000,pattern:mcpId.pattern});
const extensionSchema=extensionContracts.schema;
const extensionDtoSource=fs.readFileSync(path.join(root,'crates/poem-gui/src/commands/plugin_catalog.rs'),'utf8');
const extensionDtoBody=extensionDtoSource.match(/pub struct Extension\s*\{([\s\S]*?)\n\}/)?.[1];
const extensionDtoFields=[...(extensionDtoBody||'').matchAll(/pub\s+(\w+)\s*:\s*([^,]+),/g)].map(([,key,type])=>[key,type.trim()]);
const expectedExtensionFields=[['preflight','Option<poem_plugins::preflight::PreflightReport>'],['host_permissions','Option<HostPermissionSummary>'],['readiness','String'],['id','String'],['name','String'],['description','String'],['kind','String'],['origin','String'],['version','Option<String>'],['enabled','bool'],['toggle_supported','bool'],['manage_supported','bool'],['runtime_id','String'],['source','Option<String>'],['detail','Option<String>'],['tags','Vec<String>'],['categories','Vec<String>'],['status','String'],['children','Vec<Extension>'],['capabilities','Vec<String>'],['ui','Option<serde_json::Value>'],['icon_url','Option<String>'],['icon_customized','bool']];
if(JSON.stringify(extensionDtoFields)!==JSON.stringify(expectedExtensionFields)||!/#[\[]serde\(rename_all = "camelCase"\)\]\s*pub struct Extension/.test(extensionDtoSource)||/skip_serializing|flatten/.test(extensionDtoBody||''))throw Error('Extension DTO changed; review SDK schemas/types');

for(const [method,[params,result]] of Object.entries(extensionContracts.methods))contract.methodSchemas[method]={params:'host-extensions.schema.json#/$defs/'+params,result:'host-extensions.schema.json#/$defs/'+result};
const errorSchema={
 $schema:'https://json-schema.org/draft/2020-12/schema',title:'Poem host structured error',
 type:'object',additionalProperties:false,required:['code','message','retryable','outcomeUnknown','requestId'],
 properties:{code:{type:'string',enum:errorCodes},message:{type:'string',maxLength:1000},retryable:{type:'boolean'},outcomeUnknown:{type:'boolean'},requestId:{anyOf:[{type:'null'},{type:'string',maxLength:256,not:{pattern:'[^A-Za-z0-9:_-]'}}]}},
 allOf:[{if:{properties:{outcomeUnknown:{const:true}}},then:{properties:{retryable:{const:false}}}}],
};
const callSchema={
 $schema:'https://json-schema.org/draft/2020-12/schema',
 title:'PoemHost.call method and parameter envelope',
 description:'Validates method identity and the call envelope only. Individual parameter/result schemas and native permission checks remain authoritative. No access is granted by validation.',
 type:'object',additionalProperties:false,required:['method'],
 properties:{method:{type:'string',enum:[...names].sort()},params:{type:'object',description:'Method-specific parameters. This envelope schema does not validate their contents.'}},
};
const commandSchemaPath=path.join(root,'crates/poem-plugins/sdk/host-commands.schema.json');
const commandSchema=require('./plugin-command-schemas.cjs')();
const chatSchemaPath=path.join(root,'crates/poem-plugins/sdk/host-chat.schema.json');
const chatSchema=require('./plugin-chat-schemas.cjs')(numeric('MAX_TOOL_REQUEST_TEXT_BYTES'));
const chatMethods=['list','create','get','rename','messages','send','cancel','delete','copy','exportMarkdown'].map(name=>['chat.'+name,name]).concat([['workspace.current','current'],['workspace.open','open']]);
for(const [method,name] of chatMethods)contract.methodSchemas[method]={params:'host-chat.schema.json#/$defs/'+name,result:'host-chat.schema.json#/$defs/'+name+'Result'};
for(const name of ['register','list','remove'])contract.methodSchemas['commands.'+name]={params:'host-commands.schema.json#/$defs/'+name,result:'host-commands.schema.json#/$defs/'+name+'Result'};
callSchema.$defs={
 taskRequestId:{type:'string',minLength:1,maxLength:numeric('MAX_TASK_REQUEST_ID_BYTES'),not:{pattern:'[\\u0000-\\u001F\\u007F-\\u009F]'},'x-poem-maxUtf8Bytes':numeric('MAX_TASK_REQUEST_ID_BYTES'),description:'Native validation also rejects whitespace-only identifiers and enforces the UTF-8 byte limit.'},
 taskOriginalRequest:{type:'object',additionalProperties:false,required:['method'],properties:{method:{enum:methods.map(item=>item.method)},params:{type:'object'}}},
 taskStatusParams:{type:'object',additionalProperties:false,required:['requestId'],properties:{requestId:{$ref:'#/$defs/taskRequestId'},originalRequest:{$ref:'#/$defs/taskOriginalRequest'}}},
 taskCancelParams:{type:'object',additionalProperties:false,required:['requestId'],properties:{requestId:{$ref:'#/$defs/taskRequestId'}}},
 hostError:errorSchema,
 taskStatusResult:{type:'object',additionalProperties:false,required:['requestId','method','status'],properties:{requestId:{$ref:'#/$defs/taskRequestId'},method:{enum:names},status:{enum:taskStatuses},persistent:{type:'boolean'},resultAvailable:{type:'boolean'},outcomeUnknown:{type:'boolean'},sessionId:{type:['string','null']},result:{},error:{anyOf:[{type:'null'},{$ref:'#/$defs/hostError'}]}},allOf:[{if:{properties:{status:{const:'completed_result_unavailable'}}},then:{properties:{resultAvailable:{const:false},outcomeUnknown:{const:false},result:{type:'null'},error:{type:'null'}}}}]},
 taskCancelResult:{type:'object',additionalProperties:false,required:['requestId','status'],properties:{requestId:{$ref:'#/$defs/taskRequestId'},status:{enum:taskCancelStatuses},persistent:{type:'boolean'}}},
};
callSchema.allOf=['status','cancel'].map(name=>({if:{properties:{method:{const:'tasks.'+name}}},then:{required:['params'],properties:{params:{$ref:'#/$defs/task'+(name==='status'?'Status':'Cancel')+'Params'}}}}));
callSchema.allOf.push(...mcpMethods.map(name=>({if:{properties:{method:{const:'mcp.'+name}}},then:{...(name==='list'?{}:{required:['params']}),properties:{params:{$ref:'host-mcp.schema.json#/$defs/'+name}}}})));
callSchema.allOf.push(...['register','list','remove'].map(name=>({if:{properties:{method:{const:'commands.'+name}}},then:{...(name==='list'?{}:{required:['params']}),properties:{params:{$ref:'host-commands.schema.json#/$defs/'+name}}}})));
callSchema.allOf.push(...chatMethods.map(([method,name])=>({if:{properties:{method:{const:method}}},then:{...(['list','create','current'].includes(name)?{}:{required:['params']}),properties:{params:{$ref:'host-chat.schema.json#/$defs/'+name}}}})));
callSchema.allOf.push(...Object.entries(contributionContracts.methods).map(([method,key])=>({if:{properties:{method:{const:method}}},then:{required:['params'],properties:{params:{$ref:'host-contributions.schema.json#/$defs/'+key}}}})));
callSchema.allOf.push(...Object.entries(workspaceResourceContracts.methods).map(([method,key])=>({if:{properties:{method:{const:method}}},then:{...(method==='workspace.actions.list'?{}:{required:['params']}),properties:{params:{$ref:'host-workspace-resources.schema.json#/$defs/'+key}}}})));
callSchema.allOf.push(...Object.entries(extensionContracts.methods).map(([method,[key]])=>({if:{properties:{method:{const:method}}},then:{...(method.endsWith('.list')?{}:{required:['params']}),properties:{params:{$ref:'host-extensions.schema.json#/$defs/'+key}}}})));
for(const name of ['status','cancel']){const prefix='host-call.schema.json#/$defs/task'+(name==='status'?'Status':'Cancel');contract.methodSchemas['tasks.'+name]={params:prefix+'Params',result:prefix+'Result'};}
const typePath=path.join(root,'crates/poem-plugins/sdk/poem-host.d.ts');
const start='// BEGIN GENERATED HOST METHODS',end='// END GENERATED HOST METHODS';
const block=start+'\nexport type HostMethod = '+names.sort().map(method=>JSON.stringify(method)).join(' | ')+';\nexport type HostScope = '+[...scopes].sort().map(scope=>JSON.stringify(scope)).join(' | ')+';\nexport type HostErrorCode = '+errorCodes.map(code=>JSON.stringify(code)).join(' | ')+';\nexport type HostTaskStatus = '+taskStatuses.map(JSON.stringify).join(' | ')+';\nexport type HostTaskCancelStatus = '+taskCancelStatuses.map(JSON.stringify).join(' | ')+';\n'+end;
let types=fs.readFileSync(typePath,'utf8').replace(/\r\n/g,'\n').replace(/^export type HostErrorCode = .*;\n/gm,'');
// Public permission declarations must use the same native scope inventory.
// A separately maintained union previously omitted host.commands.manage.
if(!/^export type HostPermissionScope = [^\n]+;/m.test(types))throw Error('SDK permission scope declaration anchor changed');
types=types.replace(/^export type HostPermissionScope = [^\n]+;/m,'export type HostPermissionScope = HostScope;');
function checkChatDto(file,name,expected,optionalSource){
 const text=fs.readFileSync(path.join(root,file),'utf8');
 const body=text.match(new RegExp('pub struct '+name+'\\s*\\{([\\s\\S]*?)\\n\\}'))?.[1];
 const fields=[...(body||'').matchAll(/pub\s+(\w+)\s*:\s*([^,]+),/g)].map(([,key,type])=>[key,type.trim()]);
 if(JSON.stringify(fields)!==JSON.stringify(expected)||/skip_serializing|flatten|rename/.test(optionalSource?(body||'').replace('#[serde(default, skip_serializing_if = "Option::is_none")]',''):(body||'')))throw Error('Chat DTO changed: '+name+'; review public SDK schema/types');
}
checkChatDto('crates/poem-gui/src/commands/session.rs','Session',[['id','String'],['title','String'],['created_at','String'],['updated_at','String'],['agent','Option<String>'],['status','String'],['message_count','usize'],['working_directory','Option<String>']]);
checkChatDto('crates/poem-gui/src/commands/message.rs','Message',[['id','String'],['role','String'],['content','String'],['timestamp','i64'],['status','String'],['thinking','Option<String>'],['process_items','Vec<ProcessItem>'],['tool_use','Option<ToolResult>'],['tool_uses','Vec<ToolResult>'],['source','Option<String>']],true);
checkChatDto('crates/poem-gui/src/commands/message.rs','ToolResult',[['tool_use_id','Option<String>'],['tool_name','String'],['result','serde_json::Value'],['success','bool'],['error','Option<String>'],['status','Option<String>'],['input','Option<serde_json::Value>'],['progress','Vec<String>'],['images','Vec<String>']]);
const processItemSource=fs.readFileSync(path.join(root,'crates/poem-gui/src/commands/message.rs'),'utf8');
if(!/#\[serde\(tag = "type", rename_all = "snake_case"\)\]\s*pub enum ProcessItem/.test(processItemSource)||processItemSource.match(/pub enum ProcessItem\s*\{([\s\S]*?)\n\}/)?.[1].replace(/\s/g,'')!=='Text{text:String},Tool{tool:ToolResult},')throw Error('Chat ProcessItem changed; review public SDK variants');
const chatTypes=`export interface HostSession {id:string;title:string;created_at:string;updated_at:string;agent:string|null;status:string;message_count:number;working_directory:string|null}
export interface HostChatToolResult {tool_use_id:string|null;tool_name:string;result:HostJsonValue;success:boolean;error:string|null;status:string|null;input:HostJsonValue;progress:string[];images:string[]}
export type HostChatProcessItem = {type:'text';text:string}|{type:'tool';tool:HostChatToolResult};
export interface HostChatMessage {id:string;role:string;content:string;timestamp:number;status:string;thinking:string|null;process_items:HostChatProcessItem[];tool_use:HostChatToolResult|null;tool_uses:HostChatToolResult[];source?:string}`;
const chatTypeStart='// BEGIN GENERATED CHAT TYPES',chatTypeEnd='// END GENERATED CHAT TYPES';
if(types.includes(chatTypeStart))types=types.replace(new RegExp(chatTypeStart+'[\\s\\S]*?'+chatTypeEnd),chatTypeStart+'\n'+chatTypes+'\n'+chatTypeEnd);
else types=types.replace(/export interface HostSession \{[\s\S]*?\n\}/,chatTypeStart+'\n'+chatTypes+'\n'+chatTypeEnd);
types=types.replace('messages(sessionId:string):Promise<unknown[]>','messages(sessionId:string):HostRequest<HostChatMessage[]>');
types=types.replaceAll('open(sessionId:string):Promise<void>','open(sessionId:string):HostRequest<{id:string}>');
types=types.replace('create(title?:string):Promise<HostSession>','create(title?:string|null):HostRequest<HostSession>');
for(const method of ['delete','cancel'])types=types.replace(method+'(sessionId:string):Promise<void>',method+'(sessionId:string):HostRequest<null>');
types=types.replace('rename(sessionId:string,title:string):Promise<void>','rename(sessionId:string,title:string):HostRequest<null>');
const chatCallStart='// BEGIN GENERATED CHAT CALLS',chatCallEnd='// END GENERATED CHAT CALLS';
const chatCalls=chatCallStart+`
 call(method:'chat.list',params?:Record<string,never>):HostRequest<HostSession[]>;
 call(method:'chat.create',params?:{title?:string|null}):HostRequest<HostSession>;
 call(method:'chat.get',params:{sessionId:string}):HostRequest<HostSession>;
 call(method:'chat.messages',params:{sessionId:string}):HostRequest<HostChatMessage[]>;
 call(method:'chat.rename',params:{sessionId:string;title:string}):HostRequest<null>;
 call(method:'chat.cancel'|'chat.delete',params:{sessionId:string}):HostRequest<null>;
 call(method:'chat.copy'|'chat.exportMarkdown',params:{sessionId:string}):HostRequest<{markdown:string}>;
 call(method:'chat.send',params:{sessionId:string;prompt:string;model?:string;apiProfileId?:string}):HostRequest<{content:string;sessionId:string;status:'completed'}>;
 call(method:'chat.append',params:{sessionId:string;text:string;tools?:Array<{name:string;input?:HostJsonValue;result?:HostJsonValue;success?:boolean}>}):HostRequest<{messageId:string;sessionId:string}>;
 call(method:'chat.update',params:{sessionId:string;messageId:string;text:string;done?:boolean;tools?:Array<{name:string;input?:HostJsonValue;result?:HostJsonValue;success?:boolean}>}):HostRequest<{messageId:string;sessionId:string}>;
 call(method:'workspace.current',params?:Record<string,never>):HostRequest<{directory:string;sessionId:string|null}>;
 call(method:'workspace.open',params:{sessionId:string}):HostRequest<{id:string}>;
 `+chatCallEnd;
if(types.includes(chatCallStart))types=types.replace(new RegExp(chatCallStart+'[\\s\\S]*?'+chatCallEnd),chatCalls);
else types=types.replace(" call(method:'settings.read'",' '+chatCalls+"\n call(method:'settings.read'");
const contributionTypeStart='// BEGIN GENERATED CONTRIBUTION TYPES',contributionTypeEnd='// END GENERATED CONTRIBUTION TYPES';
const contributionTypes=contributionTypeStart+`
export interface HostPanelInput {id:string;title:string;html:string}
export interface HostCardInput {id:string;title:string;body:string;html?:string|null;panelId?:string|null}
export interface HostCardEntry {id:string;title:string;body:string;html:string|null;panelId:string|null}
export interface HostContributionOwnership {pluginId:string;sessionId:string;workspace:string;revision:string}
export type HostOwnedPanel = HostPanelInput & HostContributionOwnership;
export type HostOwnedCard = HostCardEntry & HostContributionOwnership;
`+contributionTypeEnd;
if(types.includes(contributionTypeStart))types=types.replace(new RegExp(contributionTypeStart+'[\\s\\S]*?'+contributionTypeEnd),contributionTypes);
else types=types.replace('export interface PoemHostApi',contributionTypes+'\nexport interface PoemHostApi');
const contributionCallStart='// BEGIN GENERATED CONTRIBUTION CALLS',contributionCallEnd='// END GENERATED CONTRIBUTION CALLS';
const contributionCalls=contributionCallStart+`
 call(method:'workspace.panels.create',params:HostPanelInput & {sessionId:string}):HostRequest<HostOwnedPanel>;
 call(method:'workspace.panels.list',params:{sessionId:string}):HostRequest<HostPanelInput[]>;
 call(method:'workspace.panels.open',params:{sessionId:string;id:string}):HostRequest<{id:string;title:string;sessionId:string}>;
 call(method:'workspace.panels.rename',params:{sessionId:string;id:string;title:string}):HostRequest<HostOwnedPanel>;
 call(method:'workspace.panels.remove',params:{sessionId:string;id:string}):HostRequest<HostOwnedPanel>;
 call(method:'chat.cards.upsert',params:HostCardInput & {sessionId:string}):HostRequest<HostOwnedCard>;
 call(method:'chat.cards.list',params:{sessionId:string}):HostRequest<HostCardEntry[]>;
 call(method:'chat.cards.remove',params:{sessionId:string;id:string}):HostRequest<HostOwnedCard>;
 `+contributionCallEnd;
if(types.includes(contributionCallStart))types=types.replace(new RegExp(contributionCallStart+'[\\s\\S]*?'+contributionCallEnd),contributionCalls);
else types=types.replace(" call(method:'settings.read'",' '+contributionCalls+"\n call(method:'settings.read'");
types=types.replace(/panels:\{create\(sessionId:string,panel:[^\n]*?\};current/, 'panels:{create(sessionId:string,panel:HostPanelInput):HostRequest<HostOwnedPanel>;list(sessionId:string):HostRequest<HostPanelInput[]>;open(sessionId:string,id:string):HostRequest<{id:string;title:string;sessionId:string}>;rename(sessionId:string,id:string,title:string):HostRequest<HostOwnedPanel>;remove(sessionId:string,id:string):HostRequest<HostOwnedPanel>};current');
types=types.replace(/cards:\{upsert\(sessionId:string,card:[^\n]*?\};exportMarkdown/, 'cards:{upsert(sessionId:string,card:HostCardInput):HostRequest<HostOwnedCard>;list(sessionId:string):HostRequest<HostCardEntry[]>;remove(sessionId:string,id:string):HostRequest<HostOwnedCard>};exportMarkdown');
const resourceTypeStart='// BEGIN GENERATED WORKSPACE RESOURCE TYPES',resourceTypeEnd='// END GENERATED WORKSPACE RESOURCE TYPES';
const resourceTypes=resourceTypeStart+`
export type HostSettingsTab = ${settingsTabs.map(tab=>"'"+tab+"'").join('|')};
export interface HostRegisteredWorkspaceAction extends HostWorkspaceAction {description:string;pluginId:string;workspace:string;revision:string}
export interface HostDocumentOpenParams {path:string;kind?:'pdf'|'file';sessionId?:string|null}
export interface HostDocumentOpenResult {path:string;kind:'pdf'|'image'|'markdown'|'html'|'code';revision:string;sessionId:string}
export interface HostNavigationParams {url:string;mode?:'workspace'|'external'}
export interface HostNavigationResult {url:string;mode:'workspace'|'external';workspace:string}
`+resourceTypeEnd;
if(types.includes(resourceTypeStart))types=types.replace(new RegExp(resourceTypeStart+'[\\s\\S]*?'+resourceTypeEnd),resourceTypes);
else types=types.replace('export interface PoemHostApi',resourceTypes+'\nexport interface PoemHostApi');
types=types.replace("{type:'settings';tab:string}","{type:'settings';tab:HostSettingsTab}");
const resourceCallStart='// BEGIN GENERATED WORKSPACE RESOURCE CALLS',resourceCallEnd='// END GENERATED WORKSPACE RESOURCE CALLS';
const resourceCalls=resourceCallStart+`
 call(method:'workspace.actions.register',params:HostWorkspaceAction):HostRequest<HostRegisteredWorkspaceAction>;
 call(method:'workspace.actions.list',params?:Record<string,never>):HostRequest<HostRegisteredWorkspaceAction[]>;
 call(method:'workspace.actions.remove',params:{id:string}):HostRequest<null>;
 call(method:'workspace.actions.resolve',params:{id:string;revision:string}):HostRequest<HostRegisteredWorkspaceAction>;
 call(method:'documents.open',params:HostDocumentOpenParams):HostRequest<HostDocumentOpenResult>;
 call(method:'navigation.open'|'navigation.external',params:HostNavigationParams):HostRequest<HostNavigationResult>;
 call(method:'ui.settings',params:{tab:HostSettingsTab}):HostRequest<null>;
 `+resourceCallEnd;
if(types.includes(resourceCallStart))types=types.replace(new RegExp(resourceCallStart+'[\\s\\S]*?'+resourceCallEnd),resourceCalls);
else types=types.replace(" call(method:'settings.read'",' '+resourceCalls+"\n call(method:'settings.read'");
types=types.replace(/documents:\{open\([^\n]+?\};/,"documents:{open(path:string,options?:Omit<HostDocumentOpenParams,'path'>):HostRequest<HostDocumentOpenResult>};");
types=types.replace(/navigation:\{open\([^\n]+?\};/,"navigation:{open(url:string,mode?:'workspace'|'external'):HostRequest<HostNavigationResult>};");
types=types.replace(/actions:\{register\([^\n]+?\}\};/,"actions:{register(action:HostWorkspaceAction):HostRequest<HostRegisteredWorkspaceAction>;list():HostRequest<HostRegisteredWorkspaceAction[]>;remove(id:string):HostRequest<null>}};");
types=types.replace(/openSettings\(tab:[^\n]+?;/,"openSettings(tab:HostSettingsTab):HostRequest<null>;");
// Plugin-private settings (scope host.plugin.settings): only the calling plugin's own file.
if(!types.includes('pluginSettings:{'))types=types.replace(/ settings:\{describe\(/," pluginSettings:{read():HostRequest<HostPluginSettingsReadResult>;write(values:Record<string,boolean|number|string>):HostRequest<HostPluginSettingsWriteResult>};\n settings:{describe(");
if(!types.includes('interface HostPluginSettingsReadResult'))types=types.replace('export interface HostSettingsPatchResult {',"/** Values of the calling plugin's own settings file. */\nexport interface HostPluginSettingsReadResult {values:Record<string,boolean|number|string>}\n/** application:'restart' — a plugin process reads its settings once, at start-up. */\nexport interface HostPluginSettingsWriteResult {values:Record<string,boolean|number|string>;application:'restart'}\nexport interface HostSettingsPatchResult {");
const extensionTypeStart='// BEGIN GENERATED EXTENSION TYPES',extensionTypeEnd='// END GENERATED EXTENSION TYPES';
const extensionTypes=extensionTypeStart+`
export interface HostPreflightCheck {code:string;status:string;message:string;remediation:string|null}
export interface HostPreflightReport {ready:boolean;checks:HostPreflightCheck[]}
export interface HostExtensionPermissionSummary {declaredScopes:number;blanketGrants:number;customRules:number}
export interface HostExtensionCatalog {items:HostExtension[];diagnostics:string[]}
export interface HostExtensionInstallParams {source:string;kind?:ExtensionKind;id?:string}
export interface HostComponentInstallParams {source:string;id?:string}
export type HostExtensionRemoval = {result:string}|{removed:string;backup:string};
export interface HostLoadedSkill {id:string;content:string;source:string|null}
export interface HostAgent {id:string;name:string;model:string;system_prompt:string;enabled:boolean}
`+extensionTypeEnd;
if(types.includes(extensionTypeStart))types=types.replace(new RegExp(extensionTypeStart+'[\\s\\S]*?'+extensionTypeEnd),extensionTypes);
else types=types.replace('export interface PoemHostApi',extensionTypes+'\nexport interface PoemHostApi');
types=types.replace(/^export interface HostSkill \{[^\n]*\}/m,'export interface HostSkill {id:string;name:string;description:string;enabled:boolean;source:string|null;source_file:string|null}');
types=types.replace(/export interface HostExtension \{[\s\S]*?\n\}/,'export interface HostExtension {\n preflight:HostPreflightReport|null;hostPermissions:HostExtensionPermissionSummary|null;readiness:string;id:string;name:string;description:string;kind:ExtensionKind;origin:string;version:string|null;enabled:boolean;toggleSupported:boolean;manageSupported:boolean;runtimeId:string;source:string|null;detail:string|null;tags:string[];categories:string[];status:string;children:HostExtension[];capabilities:string[];ui:HostJsonValue;iconUrl:string|null;iconCustomized:boolean;\n}');
const extensionCallStart='// BEGIN GENERATED EXTENSION CALLS',extensionCallEnd='// END GENERATED EXTENSION CALLS';
const extensionCalls=extensionCallStart+`
 call(method:'extensions.list',params?:Record<string,never>):HostRequest<HostExtensionCatalog>;
 call(method:'skills.list',params?:Record<string,never>):HostRequest<HostSkill[]>;
 call(method:'agents.list',params?:Record<string,never>):HostRequest<HostAgent[]>;
 call(method:'skills.load',params:{id:string}):HostRequest<HostLoadedSkill>;
 call(method:'extensions.install',params:HostExtensionInstallParams):HostRequest<HostInstallationResult>;
 call(method:'extensions.remove',params:{kind:ExtensionKind;id:string}):HostRequest<HostExtensionRemoval>;
 call(method:'extensions.enable',params:{kind:ExtensionKind;id:string;enabled:boolean}):HostRequest<null>;
 call(method:'skills.install'|'mcp.install',params:HostComponentInstallParams):HostRequest<HostInstallationResult>;
 call(method:'skills.remove'|'mcp.remove',params:{id:string}):HostRequest<HostExtensionRemoval>;
 call(method:'skills.enable'|'mcp.enable',params:{id:string;enabled:boolean}):HostRequest<null>;
 `+extensionCallEnd;
if(types.includes(extensionCallStart))types=types.replace(new RegExp(extensionCallStart+'[\\s\\S]*?'+extensionCallEnd),extensionCalls);
else types=types.replace(" call(method:'settings.read'",' '+extensionCalls+"\n call(method:'settings.read'");
types=types.replace(/skills:\{list\(\)[^\n]*\};/,'skills:{list():HostRequest<HostSkill[]>;load(id:string):HostRequest<HostLoadedSkill>;install(source:string,id?:string):HostRequest<HostInstallationResult>;remove(id:string):HostRequest<HostExtensionRemoval>;enable(id:string,enabled:boolean):HostRequest<null>};');
types=types.replace(/extensions:\{list\(\)[^\n]*\};/,"extensions:{list():HostRequest<HostExtensionCatalog>;install(source:string,options?:Omit<HostExtensionInstallParams,'source'>):HostRequest<HostInstallationResult>;remove(kind:ExtensionKind,id:string):HostRequest<HostExtensionRemoval>;enable(kind:ExtensionKind,id:string,enabled:boolean):HostRequest<null>};");
types=types.replace('remove(id:string):Promise<unknown>;enable(id:string,enabled:boolean):Promise<void>','remove(id:string):HostRequest<HostExtensionRemoval>;enable(id:string,enabled:boolean):HostRequest<null>');
types=types.replace(/agents:\{list\(\):Promise<Array<[^\n]*?>>;/,'agents:{list():HostRequest<HostAgent[]>;');
const commandCallStart='// BEGIN GENERATED COMMAND CALLS',commandCallEnd='// END GENERATED COMMAND CALLS';
const commandCalls=commandCallStart+`
 call(method:'commands.register',params:HostCommandDefinition & {expectedRevision?:string}):HostRequest<HostRegisteredCommand>;
 call(method:'commands.list',params?:Record<string,never>):HostRequest<HostRegisteredCommand[]>;
 call(method:'commands.remove',params:{name:string;expectedRevision:string}):HostRequest<null>;
 `+commandCallEnd;
if(types.includes(commandCallStart))types=types.replace(new RegExp(commandCallStart+'[\\s\\S]*?'+commandCallEnd),commandCalls);
else types=types.replace(" call(method:'settings.read'",' '+commandCalls+"\n call(method:'settings.read'");
if(types.includes(start))types=types.replace(new RegExp(start+'[\\s\\S]*?'+end),block);
else types=block+'\n'+types;
types=types.replace('call<T=unknown>(method:string,','call<T=unknown>(method:HostMethod,');
const toolTypeStart='// BEGIN GENERATED TOOL TYPES',toolTypeEnd='// END GENERATED TOOL TYPES';
const toolTypes=`export type HostJsonValue = null|boolean|number|string|HostJsonValue[]|{[key:string]:HostJsonValue};
export type HostToolListParams = Record<string,never>;
export interface HostToolCallParams {sessionId:string;name:string;input?:Record<string,unknown>}
export interface HostToolDefinition {name:string;description:string;input_schema:HostJsonValue;title?:string;output_schema?:HostJsonValue}
export interface HostToolsDescription {complete:boolean;discoveryState:'connected_catalog'|'on_demand_servers_not_discovered';servers:HostMcpServer[];listMethod:'tools.list';discoverMethod:'mcp.connect'}`;
const toolTypeBlock=toolTypeStart+'\n'+toolTypes+'\n'+toolTypeEnd;
if(types.includes(toolTypeStart))types=types.replace(new RegExp(toolTypeStart+'[\\s\\S]*?'+toolTypeEnd),toolTypeBlock);
else types=types.replace(/^export interface HostToolDefinition \{[^\n]*\}/m,toolTypeBlock);
const toolResultType=/^export interface HostToolResult \{[^\n]*\}/m;
if(!toolResultType.test(types))throw Error('SDK tool result declaration anchor changed');
types=types.replace(toolResultType,'export interface HostToolResult {structuredOutput:HostJsonValue;content:string;isError:boolean;toolUseId:string;requiresContextApplication:boolean;contextEffects:HostToolContextEffects}');
const mcpTypes=`export type HostMcpListParams = Record<string,never>;
export interface HostMcpServerParams {id:string}
export interface HostMcpResourceReadParams extends HostMcpServerParams {uri:string}
export interface HostMcpPromptGetParams extends HostMcpServerParams {name:string;arguments?:Record<string,string>}
export interface HostMcpResource {uri:string;name:string;mimeType:string|null;description:string|null}
export interface HostMcpResourceTemplate {uriTemplate:string;name:string;mimeType:string|null;description:string}
export interface HostMcpResourceContent {uri:string;mimeType:string|null;text:string|null;blob:string|null}
export interface HostMcpPromptDefinition {name:string;description:string;arguments:Array<{name:string;description:string;required:boolean}>}
export interface HostMcpServer {id:string;name:string;status:string;type:string;source_path:string|null;detail:null;command:null;url:null;disabled:boolean;tool_count:number|null;resource_count:number|null}`;
const mcpTypeStart='// BEGIN GENERATED MCP MANAGEMENT TYPES',mcpTypeEnd='// END GENERATED MCP MANAGEMENT TYPES';
if(types.includes(mcpTypeStart))types=types.replace(new RegExp(mcpTypeStart+'[\\s\\S]*?'+mcpTypeEnd),mcpTypeStart+'\n'+mcpTypes+'\n'+mcpTypeEnd);
else types=types.replace(/^export interface HostMcpServer \{[^\n]*\}/m,mcpTypeStart+'\n'+mcpTypes+'\n'+mcpTypeEnd);
const mcpCallStart='// BEGIN GENERATED MCP MANAGEMENT CALLS',mcpCallEnd='// END GENERATED MCP MANAGEMENT CALLS';
const mcpCalls=mcpCallStart+"\n call(method:'mcp.list',params?:HostMcpListParams):HostRequest<HostMcpServer[]>;\n"+
 ` call(method:${mcpMethods.filter(name=>name!=='list').map(name=>"'mcp."+name+"'").join('|')},params:HostMcpServerParams):HostRequest<HostMcpServer[]>;\n`+
 " call(method:'mcp.resources.list',params:HostMcpServerParams):HostRequest<HostMcpResource[]>;\n"+
 " call(method:'mcp.resources.templates',params:HostMcpServerParams):HostRequest<HostMcpResourceTemplate[]>;\n"+
 " call(method:'mcp.resources.read',params:HostMcpResourceReadParams):HostRequest<HostMcpResourceContent[]>;\n"+
 " call(method:'mcp.prompts.list',params:HostMcpServerParams):HostRequest<HostMcpPromptDefinition[]>;\n"+
 " call(method:'mcp.prompts.get',params:HostMcpPromptGetParams):HostRequest<HostMcpPromptResult>;\n "+mcpCallEnd;
if(types.includes(mcpCallStart))types=types.replace(new RegExp(mcpCallStart+'[\\s\\S]*?'+mcpCallEnd),mcpCalls);
else types=types.replace(" call(method:'settings.read'",' '+mcpCalls+"\n call(method:'settings.read'");
const storageTypeStart='// BEGIN GENERATED STORAGE TYPES',storageTypeEnd='// END GENERATED STORAGE TYPES';
const storageTypes=storageTypeStart+`
export interface HostStorageKeyParams {key:string}
export interface HostStorageSetParams extends HostStorageKeyParams {value:HostJsonValue}
export type HostStorageCasParams=HostStorageKeyParams & {expectedRevision:string} & ({remove:true;value?:never}|{value:HostJsonValue;remove?:false});
`+storageTypeEnd;
if(types.includes(storageTypeStart))types=types.replace(new RegExp(storageTypeStart+'[\\s\\S]*?'+storageTypeEnd),storageTypes);
else types+='\n'+storageTypes+'\n';
const storageCallStart='// BEGIN GENERATED STORAGE CALLS',storageCallEnd='// END GENERATED STORAGE CALLS';
const storageCalls=storageCallStart+"\n call(method:'storage.get',params:HostStorageKeyParams):HostRequest<HostJsonValue>;\n call(method:'storage.readVersioned',params:HostStorageKeyParams):HostRequest<HostVersionedValue<HostJsonValue>>;\n call(method:'storage.set',params:HostStorageSetParams):HostRequest<null>;\n call(method:'storage.remove',params:HostStorageKeyParams):HostRequest<null>;\n call(method:'storage.compareAndSet',params:HostStorageCasParams):HostRequest<HostCompareAndSetResult>;\n "+storageCallEnd;
if(types.includes(storageCallStart))types=types.replace(new RegExp(storageCallStart+'[\\s\\S]*?'+storageCallEnd),storageCalls);
else types=types.replace(" call(method:'settings.read'",' '+storageCalls+"\n call(method:'settings.read'");
const migrationStart='// BEGIN GENERATED MIGRATION CALLS',migrationEnd='// END GENERATED MIGRATION CALLS';
const migrationCalls=migrationStart+`
 call(method:'storage.migrations.status',params?:Record<string,never>):HostRequest<HostStorageMigrationStatus>;
 call(method:'storage.migrations.preview',params?:Record<string,never>):HostRequest<HostStorageMigrationPreview>;
 call(method:'storage.migrations.snapshot',params:{keys:string[]}):HostRequest<HostStorageMigrationSnapshot>;
 call(method:'storage.migrations.commit',params:HostStorageMigrationRequest):HostRequest<HostStorageMigrationStatus>;
 call(method:'storage.migrations.recover'|'storage.migrations.restoreBackup',params:HostStorageMigrationRecoveryParams):HostRequest<HostStorageMigrationStatus>;
 call(method:'storage.migrations.releaseBackup',params:HostStorageMigrationRecoveryParams):HostRequest<null>;
 `+migrationEnd;
if(types.includes(migrationStart))types=types.replace(new RegExp(migrationStart+'[\\s\\S]*?'+migrationEnd),migrationCalls);
else types=types.replace(" call(method:'settings.read'",' '+migrationCalls+"\n call(method:'settings.read'");
const migrationTypeStart='// BEGIN GENERATED MIGRATION TYPES',migrationTypeEnd='// END GENERATED MIGRATION TYPES';
const migrationTypes=migrationTypeStart+`
export interface HostStorageMigrationSnapshot {status:HostStorageMigrationStatus;values:Record<string,{exists:boolean;value:HostJsonValue;revision:string}>}
export interface HostStorageMigrationRecoveryParams {preview:Omit<HostStorageMigrationPreview,'journal_id'>&{journal_id?:string|null};confirm:true}
`+migrationTypeEnd;
if(types.includes(migrationTypeStart))types=types.replace(new RegExp(migrationTypeStart+'[\\s\\S]*?'+migrationTypeEnd),migrationTypes);
else types+='\n'+migrationTypes+'\n';
types=types.replace('status():Promise<HostStorageMigrationStatus>','status():HostRequest<HostStorageMigrationStatus>').replace('preview():Promise<HostStorageMigrationPreview>','preview():HostRequest<HostStorageMigrationPreview>');
types=types.replace(/snapshot\(keys:string\[\]\):Promise<[^\n]+;/,'snapshot(keys:string[]):HostRequest<HostStorageMigrationSnapshot>;').replace('releaseBackup(preview:HostStorageMigrationPreview,options:{confirm:true}):HostRequest<void>','releaseBackup(preview:HostStorageMigrationPreview,options:{confirm:true}):HostRequest<null>');
const pageTypeStart='// BEGIN GENERATED PAGE TYPES',pageTypeEnd='// END GENERATED PAGE TYPES';
const pageTypes=pageTypeStart+`
export interface HostPluginPageId {id:string}
export interface HostPluginPageSummary extends HostPluginPageId {title:string}
export interface HostPluginPageInput extends HostPluginPageSummary {html:string}
`+pageTypeEnd;
if(types.includes(pageTypeStart))types=types.replace(new RegExp(pageTypeStart+'[\\s\\S]*?'+pageTypeEnd),pageTypes);else types+='\n'+pageTypes+'\n';
const pageCallStart='// BEGIN GENERATED PAGE CALLS',pageCallEnd='// END GENERATED PAGE CALLS';
const pageCalls=pageCallStart+`
 call(method:'pages.list',params?:Record<string,never>):HostRequest<HostPluginPageSummary[]>;
 call(method:'pages.create',params:HostPluginPageInput):HostRequest<HostPluginPageSummary>;
 call(method:'pages.open',params:HostPluginPageId):HostRequest<HostPluginPageId>;
 call(method:'pages.remove',params:HostPluginPageId):HostRequest<null>;
 `+pageCallEnd;
if(types.includes(pageCallStart))types=types.replace(new RegExp(pageCallStart+'[\\s\\S]*?'+pageCallEnd),pageCalls);else types=types.replace(" call(method:'settings.read'",' '+pageCalls+"\n call(method:'settings.read'");
types=types.replace(/^ pages:\{.*\};$/m,' pages:{create(page:HostPluginPageInput):HostRequest<HostPluginPageSummary>;list():HostRequest<HostPluginPageSummary[]>;open(id:string):HostRequest<HostPluginPageId>;remove(id:string):HostRequest<null>};');
const toolCallStart='// BEGIN GENERATED TOOL CALLS',toolCallEnd='// END GENERATED TOOL CALLS';
const toolCalls=toolCallStart+"\n call(method:'tools.list',params?:HostToolListParams):HostRequest<HostToolDefinition[]>;\n call(method:'tools.describe',params?:HostToolListParams):HostRequest<HostToolsDescription>;\n call(method:'tools.list'|'tools.describe',params?:HostToolListParams):HostRequest<HostToolDefinition[]|HostToolsDescription>;\n call(method:'tools.call',params:HostToolCallParams):HostRequest<HostToolResult>;\n "+toolCallEnd;
if(types.includes(toolCallStart))types=types.replace(new RegExp(toolCallStart+'[\\s\\S]*?'+toolCallEnd),toolCalls);
else types=types.replace(" call(method:'settings.read'",' '+toolCalls+"\n call(method:'settings.read'");
types=types.replace(/call<T=unknown>\(method:Exclude<HostMethod,([^>]*)>/,()=>"call<T=unknown>(method:Exclude<HostMethod,"+Object.keys(contract.methodSchemas).sort().map(name=>"'"+name+"'").join('|')+'>');
types=types.replace(/^ tools:\{.*\};$/m," tools:{describe():HostRequest<HostToolsDescription>;list():HostRequest<HostToolDefinition[]>;call(sessionId:string,name:string,input?:Record<string,unknown>):HostRequest<HostToolResult>};");
types=types.replace(/^ mcp:\{.*\};$/m," mcp:{resources:{list(id:string):HostRequest<HostMcpResource[]>;templates(id:string):HostRequest<HostMcpResourceTemplate[]>;read(id:string,uri:string):HostRequest<HostMcpResourceContent[]>};prompts:{list(id:string):HostRequest<HostMcpPromptDefinition[]>;get(id:string,name:string,args?:Record<string,string>):HostRequest<HostMcpPromptResult>};authenticate(sessionId:string,id:string):Promise<HostToolResult>;list():HostRequest<HostMcpServer[]>;install(source:string,id?:string):HostRequest<HostInstallationResult>;remove(id:string):Promise<unknown>;enable(id:string,enabled:boolean):Promise<void>;connect(id:string):HostRequest<HostMcpServer[]>;disconnect(id:string):HostRequest<HostMcpServer[]>;reconnect(id:string):HostRequest<HostMcpServer[]>};");
types=types.replace('list():Promise<HostMcpServer[]>','list():HostRequest<HostMcpServer[]>');
if(!types.includes('pageLimits:'))types=types.replace('export interface HostDescription {','export interface HostDescription {pageLimits:{maxPages:number;maxHtmlUtf8Bytes:number;maxTitleCharacters:number;maxCombinedEncodedBytes:number;sharedWithPluginStorageQuota:true};');
types=types.replace(/^export (?:interface|type) HostStorageMigrationChange[^\n]*$/m,"export type HostStorageMigrationChange = {key:string} & ({remove:true;value?:never}|{value:HostJsonValue;remove?:false});");
const uiErrorsPath=path.join(root,'crates/poem-gui/ui/src/utils/pluginHostErrors.ts');
let uiErrors=fs.readFileSync(uiErrorsPath,'utf8').replace(/\r\n/g,'\n');
const uiType=/export type PluginHostErrorCode = [^\n]+;/,uiSet=/const codes=new Set<PluginHostErrorCode>\(\[[^\n]*?\]\);/;
if(!uiType.test(uiErrors)||!uiSet.test(uiErrors))throw Error('UI error registry anchors changed');
uiErrors=uiErrors.replace(uiType,'export type PluginHostErrorCode = '+errorCodes.map(JSON.stringify).join('|')+';').replace(uiSet,'const codes=new Set<PluginHostErrorCode>('+JSON.stringify(errorCodes)+');');
const pageSdkPath=path.join(root,'crates/poem-gui/ui/src/utils/pluginHost.ts');
let pageSdk=fs.readFileSync(pageSdkPath,'utf8').replace(/\r\n/g,'\n');
const sdkCodes=/const known=\[[^\]]*\]\.includes\(source\.code\);/;
if(!sdkCodes.test(pageSdk))throw Error('Page SDK error registry anchor changed');
pageSdk=pageSdk.replace(sdkCodes,'const known='+JSON.stringify(errorCodes)+'.includes(source.code);');
const outputs=[[contractPath,JSON.stringify(contract,null,2)+'\n'],[callSchemaPath,JSON.stringify(callSchema,null,2)+'\n'],[errorSchemaPath,JSON.stringify(errorSchema,null,2)+'\n'],[settingsSchemaPath,JSON.stringify(settingsSchema,null,2)+'\n'],[mcpSchemaPath,JSON.stringify(mcpSchema,null,2)+'\n'],[pageSchemaPath,JSON.stringify(pageSchema,null,2)+'\n'],[migrationSchemaPath,JSON.stringify(migrationSchema,null,2)+'\n'],[storageSchemaPath,JSON.stringify(storageSchema,null,2)+'\n'],[toolSchemaPath,JSON.stringify(toolSchema,null,2)+'\n'],[typePath,types],[uiErrorsPath,uiErrors],[pageSdkPath,pageSdk]];
outputs.push([commandSchemaPath,JSON.stringify(commandSchema,null,2)+'\n']);
outputs.push([workspaceResourceSchemaPath,JSON.stringify(workspaceResourceSchema,null,2)+'\n']);
outputs.push([extensionSchemaPath,JSON.stringify(extensionSchema,null,2)+'\n']);
outputs.push([chatSchemaPath,JSON.stringify(chatSchema,null,2)+'\n']);
outputs.push([contributionSchemaPath,JSON.stringify(contributionSchema,null,2)+'\n']);
for(const [file,expected] of outputs){
 if(process.argv.includes('--check')){if(!fs.existsSync(file)||fs.readFileSync(file,'utf8').replace(/\r\n/g,'\n')!==expected)throw Error('SDK contract drift: '+path.relative(root,file));}
 else fs.writeFileSync(file,expected);
}
console.log(`PASS: native SDK ${version}, ${methods.length} methods, ${scopes.length} scopes; generated contract ${process.argv.includes('--check')?'matches':'updated'}`);
