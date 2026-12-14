// Extension business shapes; native ownership, filesystem and permissions remain authoritative.
module.exports=function(nonblank){
 const object=(properties,required=Object.keys(properties))=>({type:'object',additionalProperties:false,properties,required});
 const nullableString={type:['string','null']},strings={type:'array',items:{type:'string'}},kind={enum:['plugin','skill','mcp']};
 const defs={
 preflightCheck:object({code:{type:'string'},status:{type:'string'},message:{type:'string'},remediation:nullableString}),
 preflightReport:object({ready:{type:'boolean'},checks:{type:'array',items:{$ref:'#/$defs/preflightCheck'}}}),
 skill:object({id:{type:'string'},name:{type:'string'},description:{type:'string'},enabled:{type:'boolean'},source:nullableString,source_file:nullableString}),
 agent:object({id:{type:'string'},name:{type:'string'},model:{type:'string'},system_prompt:{type:'string'},enabled:{type:'boolean'}}),
 hostPermissionSummary:object({declaredScopes:{type:'integer',minimum:0},blanketGrants:{type:'integer',minimum:0},customRules:{type:'integer',minimum:0}}),
 extension:object({preflight:{anyOf:[{$ref:'#/$defs/preflightReport'},{type:'null'}]},hostPermissions:{anyOf:[{$ref:'#/$defs/hostPermissionSummary'},{type:'null'}]},readiness:{type:'string'},id:{type:'string'},name:{type:'string'},description:{type:'string'},kind,origin:{type:'string'},version:nullableString,enabled:{type:'boolean'},toggleSupported:{type:'boolean'},manageSupported:{type:'boolean'},runtimeId:{type:'string'},source:nullableString,detail:nullableString,tags:strings,categories:strings,status:{type:'string'},children:{type:'array',items:{$ref:'#/$defs/extension'}},capabilities:strings,ui:{},iconUrl:nullableString,iconCustomized:{type:'boolean'}}),
 extensionList:object({}),skillList:object({}),agentList:object({}),skillLoad:object({id:nonblank}),
 extensionInstall:object({source:nonblank,kind,id:{type:'string'}},['source']),
 extensionRemove:object({kind,id:nonblank}),extensionEnable:object({kind,id:nonblank,enabled:{type:'boolean'}}),
 aliasInstall:object({source:nonblank,id:{type:'string'}},['source']),aliasRemove:object({id:nonblank}),aliasEnable:object({id:nonblank,enabled:{type:'boolean'}}),
 extensionListResult:object({items:{type:'array',items:{$ref:'#/$defs/extension'}},diagnostics:strings}),
 skillListResult:{type:'array',items:{$ref:'#/$defs/skill'}},agentListResult:{type:'array',items:{$ref:'#/$defs/agent'}},
 skillLoadResult:object({id:{type:'string'},content:{type:'string'},source:nullableString}),
 extensionInstallResult:object({result:{type:'string'},packageId:nullableString,ownerPackageId:nullableString,package:{anyOf:[{$ref:'#/$defs/extension'},{type:'null'}]},applyBoundary:{const:'next_query'}}),
 extensionRemoveResult:{oneOf:[object({result:{type:'string'}}),object({removed:{type:'string'},backup:{type:'string'}})]},extensionEnableResult:{type:'null'},
 };
 const methods={'extensions.list':['extensionList','extensionListResult'],'skills.list':['skillList','skillListResult'],'skills.load':['skillLoad','skillLoadResult'],'agents.list':['agentList','agentListResult']};
 for(const op of ['install','remove','enable']){
  const title=op[0].toUpperCase()+op.slice(1);
  methods['extensions.'+op]=['extension'+title,'extension'+title+'Result'];
  for(const prefix of ['skills','mcp'])methods[prefix+'.'+op]=['alias'+title,'extension'+title+'Result'];
 }
 return {methods,schema:{$schema:'https://json-schema.org/draft/2020-12/schema',title:'Poem extension, skill and agent contracts',description:'Supported SDK inputs and actual native serialized results; Frame does not project these results. Native admission rejects unknown fields and malformed optional kind/id values. Skill/MCP aliases inject a fixed kind and reject caller-supplied kind. File imports require a 1–100 ASCII alphanumeric/underscore/hyphen id, while plugin/Skill-directory imports may omit it. Native filesystem type, ownership, permissions, enabled state and encoded limits remain authoritative. No permission or startup is granted.',$defs:defs,oneOf:Object.entries(methods).map(([method,[key]])=>({type:'object',additionalProperties:false,required:method.endsWith('.list')?['method']:['method','params'],properties:{method:{const:method},params:{$ref:'#/$defs/'+key}}}))}};
};

