module.exports=function(nonblank,settingsTabs){
 const object=(properties,required=Object.keys(properties))=>({type:'object',additionalProperties:false,properties,required});
 const id={type:'string',minLength:1,maxLength:64,not:{pattern:'[^A-Za-z0-9_-]'}};
 const tab={enum:settingsTabs};
 const mode={enum:['workspace','external']};
 const url={type:'string',minLength:1,maxLength:4096,pattern:'^[Hh][Tt][Tt][Pp][Ss]?://','x-poem-maxUtf8Bytes':4096,description:'Native URL parsing, canonicalization and credential rejection remain authoritative.'};
 const targets=[object({type:{enum:['pdf','file']},path:nonblank}),object({type:{const:'url'},url,mode},['type','url']),object({type:{const:'chat'},sessionId:nonblank}),object({type:{const:'tool'},name:nonblank,input:{type:'object'}}),object({type:{const:'settings'},tab}),object({type:{const:'plugin'}})];
 const action={id,title:{...nonblank,maxLength:80},description:{type:'string',maxLength:300},target:{oneOf:targets}};
 const owned={...action,pluginId:{type:'string'},workspace:{type:'string'},revision:{type:'string'}};
 const preview={path:{type:'string'},kind:{enum:['pdf','image','markdown','html','code']},revision:{type:'string'},sessionId:{type:'string'}};
 const defs={actionRegister:object(action,['id','title','target']),actionList:object({}),actionRemove:object({id}),actionResolve:object({id,revision:nonblank}),action:object(owned),
 actionRegisterResult:object(owned),actionListResult:{type:'array',maxItems:32,items:{$ref:'#/$defs/action'}},actionRemoveResult:{type:'null'},actionResolveResult:{$ref:'#/$defs/action'},
 documentOpen:object({path:nonblank,kind:{enum:['pdf','file']},sessionId:{anyOf:[nonblank,{type:'null'}]}},['path']),documentOpenResult:object(preview),documentOpenNativeResult:object({...preview,content:{type:'string'},workspace:{type:'string'}}),
 navigationOpen:object({url,mode},['url']),navigationExternal:object({url,mode},['url']),navigationResult:object({url:{type:'string'},mode,workspace:{type:'string'}}),settingsOpen:object({tab}),settingsOpenResult:{type:'null'}};
 const methods={'workspace.actions.register':'actionRegister','workspace.actions.list':'actionList','workspace.actions.remove':'actionRemove','workspace.actions.resolve':'actionResolve','documents.open':'documentOpen','navigation.open':'navigationOpen','navigation.external':'navigationExternal','ui.settings':'settingsOpen'};
 for(const key of ['navigationOpen','navigationExternal'])defs[key+'Result']={$ref:'#/$defs/navigationResult'};
 return {methods,schema:{$schema:'https://json-schema.org/draft/2020-12/schema',title:'Poem workspace actions and resource UI contracts',description:'Public iframe business contracts. Native paths, HTTP(S) URL canonicalization and credential rejection, permission checks and byte/encoded limits remain authoritative. navigation.external forces external mode after validation; navigation.open with mode external is normalized to navigation.external before authorization. ui.settings is validated and dispatched by the native host through the settings event. Document native/task payload contains content; public result omits content and workspace. Action registration has a 64 KiB encoded limit, with 32 actions and 1 MiB combined storage. No permission is granted.',$defs:defs,oneOf:Object.entries(methods).map(([method,key])=>({type:'object',additionalProperties:false,required:method==='workspace.actions.list'?['method']:['method','params'],properties:{method:{const:method},params:{$ref:'#/$defs/'+key}}}))}};
};
