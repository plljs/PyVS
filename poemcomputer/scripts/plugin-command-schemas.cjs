// Business envelopes; native byte limits, leases and CAS remain authoritative.
module.exports = function () {
 const object=(properties,required=Object.keys(properties))=>({type:'object',additionalProperties:false,properties,required});
 const name={type:'string',minLength:1,maxLength:64,pattern:'^[A-Za-z0-9_.@-]+(?::[A-Za-z0-9_.@-]+)*$',not:{pattern:'[^A-Za-z0-9_.@:-]'}};
 const revision={type:'string',minLength:36,maxLength:36,pattern:'^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$',not:{pattern:'[^0-9a-fA-F-]'}};
 const properties={name,content:{type:'string',minLength:1,maxLength:65536,'x-poem-maxUtf8Bytes':65536,description:'Native validation rejects whitespace-only content and enforces 64 KiB UTF-8.'},description:{type:'string',maxLength:500},activateMcp:{type:'array',maxItems:16,uniqueItems:true,items:{type:'string',minLength:1,maxLength:128,pattern:'^[A-Za-z0-9_.-]+$',not:{pattern:'[^A-Za-z0-9_.-]'}},description:'Plugin-local server names; native validation also rejects case-insensitive duplicates.'}};
 const definition=object(properties,['name','content','description','activateMcp']);
 const entry=object({definition:{$ref:'#/$defs/definition'},revision});
 const envelope=method=>object({method:{const:'commands.'+method},params:{$ref:'#/$defs/'+method}},method==='list'?['method']:['method','params']);
 return {$schema:'https://json-schema.org/draft/2020-12/schema',title:'Poem dynamic workflow command contracts',description:'No permission is granted. Native authorization, package freshness, name collisions, workspace isolation, encoded registry quota, CAS and activation validation remain authoritative. Transport _requestId is excluded.',$defs:{definition,register:object({...properties,expectedRevision:revision},['name','content']),list:object({}),remove:object({name,expectedRevision:revision}),registerResult:entry,listResult:{type:'array',maxItems:64,items:entry},removeResult:{type:'null'}},oneOf:['register','list','remove'].map(envelope)};
};

