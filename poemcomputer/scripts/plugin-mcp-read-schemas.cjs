// Wire shapes used by the native plugin bridge, including intentional extension
// fields on structured prompts. This is not a permission or transport policy.
module.exports=function(text,nullableString,maxArguments,maxKeyBytes,maxValueBytes){
 const object=(properties,required=Object.keys(properties),additionalProperties=false)=>({type:'object',properties,required,additionalProperties});
 const array=items=>({type:'array',items});
 const string={type:'string'},boolean={type:'boolean'};
 const ref=name=>({$ref:'#/$defs/'+name});
 const requestText={...text,description:'Exact nonblank URI or prompt name, preserved without trimming. Native validation enforces the UTF-8 byte limit.'};
 const resourceBody={type:'object',required:['uri'],properties:{uri:string,text:string,blob:string,mimeType:string},anyOf:[{required:['text']},{required:['blob']}]};
 const content={type:'object',required:['type'],properties:{type:{type:'string',minLength:1},_meta:{type:'object'}},allOf:[
  {if:{properties:{type:{const:'text'}}},then:{required:['text'],properties:{text:string}}},
  {if:{properties:{type:{enum:['image','audio']}}},then:{required:['data','mimeType'],properties:{data:string,mimeType:string}}},
  {if:{properties:{type:{const:'resource_link'}}},then:{required:['uri','name'],properties:{uri:string,name:string,description:string,mimeType:string,title:string}}},
  {if:{properties:{type:{const:'resource'}}},then:{if:{required:['resource']},then:{properties:{resource:resourceBody}},else:resourceBody}},
 ]};
 const defs={
  resourcesList:object({id:ref('serverId')}),
  resourceTemplates:object({id:ref('serverId')}),
  resourcesRead:object({id:ref('serverId'),uri:requestText}),
  promptsList:object({id:ref('serverId')}),
  promptsGet:object({id:ref('serverId'),name:requestText,arguments:{type:'object',maxProperties:maxArguments,propertyNames:{maxLength:maxKeyBytes,'x-poem-maxUtf8Bytes':maxKeyBytes},additionalProperties:{type:'string',maxLength:maxValueBytes,'x-poem-maxUtf8Bytes':maxValueBytes}}},['id','name']),
  resourcesListResult:array(object({uri:string,name:string,mimeType:nullableString,description:nullableString})),
  resourceTemplatesResult:array(object({uriTemplate:string,name:string,mimeType:nullableString,description:string})),
  resourcesReadResult:array(object({uri:string,mimeType:nullableString,text:nullableString,blob:nullableString})),
  promptsListResult:array(object({name:string,description:string,arguments:array(object({name:string,description:string,required:boolean}))})),
  promptsGetResult:object({description:string,_meta:{type:'object'},messages:array(object({role:{enum:['user','assistant']},content},['role','content'],true))},['messages'],true),
 };
 const methods={
  'resources.list':'resourcesList','resources.templates':'resourceTemplates',
  'resources.read':'resourcesRead','prompts.list':'promptsList','prompts.get':'promptsGet',
 };
 return {defs,methods};
};
