module.exports=function(maxBytes){
 const object=(properties,required=Object.keys(properties))=>({type:'object',additionalProperties:false,properties,required});
 const string={type:'string'},nullableString={type:['string','null']};
 const text={type:'string',minLength:1,maxLength:maxBytes,'x-poem-maxUtf8Bytes':maxBytes,description:'Native validation rejects whitespace-only text and enforces UTF-8 bytes; exact input is preserved.'};
 const title={type:'string',minLength:1,maxLength:200,description:'Native validation additionally rejects whitespace-only titles.'};
 const session=object({id:string,title:string,created_at:string,updated_at:string,agent:nullableString,status:string,message_count:{type:'integer',minimum:0},working_directory:nullableString});
 const tool=object({tool_use_id:nullableString,tool_name:string,result:{},success:{type:'boolean'},error:nullableString,status:nullableString,input:{},progress:{type:'array',items:string},images:{type:'array',items:string}});
 const ref=name=>({$ref:'#/$defs/'+name});
 const message=object({id:string,role:string,content:string,timestamp:{type:'integer'},status:string,thinking:nullableString,process_items:{type:'array',items:{oneOf:[object({type:{const:'text'},text:string}),object({type:{const:'tool'},tool:ref('tool')})]}},tool_use:{anyOf:[{type:'null'},ref('tool')]},tool_uses:{type:'array',items:ref('tool')},source:string},['id','role','content','timestamp','status','thinking','process_items','tool_use','tool_uses']);
 const defs={session,tool,message,list:object({}),create:object({title:{anyOf:[title,{type:'null'}]}},[]),rename:object({sessionId:text,title}),send:object({sessionId:text,prompt:text,apiProfileId:text,model:text},['sessionId','prompt']),current:object({}),open:object({sessionId:text}),listResult:{type:'array',items:ref('session')},createResult:ref('session'),getResult:ref('session'),messagesResult:{type:'array',items:ref('message')},sendResult:object({content:string,sessionId:string,status:{const:'completed'}}),currentResult:object({directory:string,sessionId:nullableString}),openResult:object({id:string})};
 for(const method of ['get','messages','cancel','delete','copy','exportMarkdown'])defs[method]=object({sessionId:text});
 for(const method of ['rename','cancel','delete'])defs[method+'Result']={type:'null'};
 for(const method of ['copy','exportMarkdown'])defs[method+'Result']=object({markdown:string});
 const methods=['list','create','get','rename','messages','send','cancel','delete','copy','exportMarkdown'].map(name=>['chat.'+name,name]).concat([['workspace.current','current'],['workspace.open','open']]);
 return {$schema:'https://json-schema.org/draft/2020-12/schema',title:'Poem chat management contracts',description:'Business wire shapes only. Native workspace ownership, authority, UTF-8 limits and whitespace checks remain authoritative. Tool input/result JSON is dynamic; timestamps are native i64 and may exceed JavaScript safe integer precision. No permission is granted.',$defs:defs,oneOf:methods.map(([method,name])=>object({method:{const:method},params:ref(name)},['list','create','current'].includes(name)?['method']:['method','params']))};
};
