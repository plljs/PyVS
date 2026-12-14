// Shapes of the native plugin tool envelope. Tool-specific input and schema
// semantics are still enforced by the execution registry, not this envelope.
module.exports=function(text,server){
 const object=(properties,required=Object.keys(properties))=>({type:'object',additionalProperties:false,properties,required});
 const string={type:'string'},strings={type:'array',items:string};
 const binding=object({schema_version:{type:'integer',minimum:0,maximum:4294967295},name:string,catalog_revision:string,expanded_content_revision:{type:['string','null']}});
 const message=object({role:{enum:['user','assistant','system']},content:{type:'array',items:{type:'object',required:['type'],properties:{type:string}}},isMeta:{type:'boolean'},skillContext:{type:'array',items:binding}});
 const defs={
  server,
  list:object({}),describe:object({}),
  call:object({sessionId:text,name:text,input:{type:'object'}},['sessionId','name']),
  listResult:{type:'array',items:object({name:string,description:string,input_schema:{},title:string,output_schema:{}},['name','description','input_schema'])},
  describeResult:object({complete:{type:'boolean'},discoveryState:{enum:['connected_catalog','on_demand_servers_not_discovered']},servers:{type:'array',items:{$ref:'#/$defs/server'}},listMethod:{const:'tools.list'},discoverMethod:{const:'mcp.connect'}}),
  callResult:object({structuredOutput:{},content:string,isError:{type:'boolean'},toolUseId:string,requiresContextApplication:{type:'boolean'},contextEffects:object({applied:{const:false},modelMessages:{type:'array',items:message},allowedTools:strings,model:{type:['string','null']},effort:{type:['string','integer','null']}})}),
 };
 return {$schema:'https://json-schema.org/draft/2020-12/schema',title:'Poem plugin tool request and result envelopes',description:'No permission is granted. Tool input and advertised input/output schemas are opaque JSON supplied by the registered tool. structuredOutput is arbitrary JSON, including scalars, arrays and null. Context effects have not been applied. Native UTF-8 and global request budgets remain authoritative.',$defs:defs,
  oneOf:['list','describe','call'].map(name=>({type:'object',additionalProperties:false,required:name==='call'?['method','params']:['method'],properties:{method:{const:'tools.'+name},params:{$ref:'#/$defs/'+name}}}))};
};
