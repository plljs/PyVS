// Public iframe metadata and trusted native page bodies are different stages.
module.exports=function(nonblank,maxTitle,maxHtml,maxPages){
 const object=(properties,required=Object.keys(properties))=>({type:'object',additionalProperties:false,properties,required});
 const id={type:'string',minLength:1,maxLength:80,not:{pattern:'[^A-Za-z0-9_-]'}};
 const title={...nonblank,maxLength:maxTitle};delete title['x-poem-maxUtf8Bytes'];
 const html={...nonblank,maxLength:maxHtml,'x-poem-maxUtf8Bytes':maxHtml};
 const page=object({id,title,html}),summary=object({id,title}),identity=object({id});
 const defs={list:object({}),create:page,open:identity,remove:identity,
 listResult:{type:'array',maxItems:maxPages,items:summary},createResult:summary,openResult:identity,removeResult:{type:'null'},
 listNativeResult:{type:'array',maxItems:maxPages,items:page},createNativeResult:page,openNativeResult:page,removeNativeResult:page};
 return {$schema:'https://json-schema.org/draft/2020-12/schema',title:'Poem plugin page requests and result stages',description:'Public results are projected after trusted rendering/UI application. Native results and retained task payloads may contain HTML. Native UTF-8/combined encoded storage budgets, current revision and permissions remain authoritative. No access is granted.',$defs:defs,
 oneOf:['list','create','open','remove'].map(name=>({type:'object',additionalProperties:false,required:name==='list'?['method']:['method','params'],properties:{method:{const:'pages.'+name},params:{$ref:'#/$defs/'+name}}}))};
};
