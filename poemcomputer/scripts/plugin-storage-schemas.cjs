// Public storage envelopes. Native revision parsing, JSON byte budgets and
// workspace/principal isolation remain authoritative.
module.exports=function(){
 const object=(properties,required=Object.keys(properties))=>({type:'object',additionalProperties:false,properties,required});
 const key={type:'string',minLength:1,maxLength:100,not:{anyOf:[{pattern:'[^A-Za-z0-9_.-]'}, {pattern:'^__host_'}]}};
 const revision={type:'string',minLength:1,maxLength:45,description:'initial or a UUID accepted by the native revision parser; exact token comparison remains authoritative.'};
 const read=object({key}),set=object({key,value:{}});
 const cas=object({key,expectedRevision:revision,value:{},remove:{type:'boolean'}},['key','expectedRevision']);
 cas.oneOf=[{required:['remove'],properties:{remove:{const:true}},not:{required:['value']}},{required:['value'],properties:{remove:{const:false}}}];
 const defs={get:read,readVersioned:read,remove:read,set,compareAndSet:cas,
 getResult:{},setResult:{type:'null'},removeResult:{type:'null'},
 readVersionedResult:object({value:{},exists:{type:'boolean'},revision}),
 compareAndSetResult:object({applied:{type:'boolean'},exists:{type:'boolean'},revision})};
 return {$schema:'https://json-schema.org/draft/2020-12/schema',title:'Poem public plugin storage envelopes',description:'Exact ASCII public keys, no reserved __host_ namespace. Missing value differs from JSON null. Native JSON encoding enforces the 1 MiB value budget. Migration methods are separate. No permission is granted.',$defs:defs,
 oneOf:['get','readVersioned','set','remove','compareAndSet'].map(name=>({type:'object',additionalProperties:false,required:['method','params'],properties:{method:{const:'storage.'+name},params:{$ref:'#/$defs/'+name}}}))};
};
