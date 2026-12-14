// Native migration wire contracts; permissions and transaction state stay native.
module.exports=function(key,text){
 const object=(properties,required=Object.keys(properties))=>({type:'object',additionalProperties:false,properties,required});
 const integer={type:'integer',minimum:0,maximum:1000000},string={type:'string'},boolean={type:'boolean'};
 const keys={type:'array',maxItems:64,uniqueItems:true,items:key};
 const preview=object({revision:string,pending:boolean,backup_available:boolean,keys,from_version:integer,to_version:integer,journal_id:{type:['string','null']}},['revision','pending','backup_available','keys','from_version','to_version']);
 const previewResult={...preview,required:Object.keys(preview.properties)};
 const status=object({current_version:integer,target_version:integer,revision:string,pending:boolean,backup_available:boolean,migration_required:boolean});
 const change={oneOf:[object({key,value:{},remove:{const:false}},['key','value']),object({key,remove:{const:true}})]};
 const defs={status,approvedPreview:preview,
 statusParams:object({}),previewParams:object({}),snapshotParams:object({keys}),
 commitParams:object({expectedRevision:text,fromVersion:integer,toVersion:integer,changes:{type:'array',maxItems:64,items:change,description:'Native admission additionally rejects repeated key values across different change objects.'}}),
 recoveryParams:object({preview:{$ref:'#/$defs/approvedPreview'},confirm:{const:true}}),
 statusResult:status,previewResult,
 snapshotResult:object({status:{$ref:'#/$defs/status'},values:{type:'object',additionalProperties:object({exists:boolean,value:{},revision:string})}}),
 commitResult:status,recoverResult:status,restoreBackupResult:status,releaseBackupResult:{type:'null'}};
 const methods={status:'statusParams',preview:'previewParams',snapshot:'snapshotParams',commit:'commitParams',recover:'recoveryParams',restoreBackup:'recoveryParams',releaseBackup:'recoveryParams'};
 return {methods,schema:{$schema:'https://json-schema.org/draft/2020-12/schema',title:'Poem plugin storage migration contracts',description:'Explicit data-only migration. Native UTF-8/encoded byte budgets, unique change keys, current preview/revision comparison, manifest schema and permissions remain authoritative. Validation grants no access.',$defs:defs,
 oneOf:Object.entries(methods).map(([name,params])=>({type:'object',additionalProperties:false,required:['status','preview'].includes(name)?['method']:['method','params'],properties:{method:{const:'storage.migrations.'+name},params:{$ref:'#/$defs/'+params}}}))}};
};
