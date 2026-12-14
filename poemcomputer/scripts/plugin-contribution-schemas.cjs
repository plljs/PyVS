// Session-owned cards and sidebar panels. Opening a panel projects native HTML away.
module.exports=function(nonblank,maxSession,maxHtml){
 const object=(properties,required=Object.keys(properties))=>({type:'object',additionalProperties:false,properties,required});
 const id={type:'string',minLength:1,maxLength:80,not:{pattern:'[^A-Za-z0-9_-]'}};
 const sessionId={...nonblank,maxLength:maxSession,'x-poem-maxUtf8Bytes':maxSession};
 const title={...nonblank,maxLength:100},html={...nonblank,maxLength:maxHtml,'x-poem-maxUtf8Bytes':maxHtml};
 const body={...nonblank,maxLength:65536,'x-poem-maxUtf8Bytes':65536};
 const nullableHtml={type:['string','null'],maxLength:65536,'x-poem-maxUtf8Bytes':65536};
 const nullableId={anyOf:[id,{type:'null'}]};
 const panel={id,title,html},card={id,title,body,html:nullableHtml,panelId:nullableId};
 const ownership={pluginId:{type:'string'},sessionId:{type:'string'},workspace:{type:'string'},revision:{type:'string'}};
 const defs={panel:object(panel),card:object(card),ownedPanel:object({...panel,...ownership}),ownedCard:object({...card,...ownership})};
 const methods={};
 for(const [prefix,names] of [['workspace.panels',['create','list','open','rename','remove']],['chat.cards',['upsert','list','remove']]])for(const name of names){
  const panels=prefix==='workspace.panels',key=(panels?'panel':'card')+name[0].toUpperCase()+name.slice(1);
  let props={sessionId};
  if(name!=='list')props.id=id;
  if(name==='create')props={sessionId,...panel};
  if(name==='upsert')props={sessionId,...card};
  if(name==='rename')props.title=title;
  defs[key]=object(props,name==='upsert'?['sessionId','id','title','body']:Object.keys(props));
  const native=name==='list'?{type:'array',maxItems:panels?16:64,items:{$ref:'#/$defs/'+(panels?'panel':'card')}}:{$ref:'#/$defs/'+(panels?'ownedPanel':'ownedCard')};
  defs[key+'NativeResult']=native;
  defs[key+'Result']=panels&&name==='open'?object({id,title,sessionId}):native;
  methods[prefix+'.'+name]=key;
 }
 return {methods,schema:{$schema:'https://json-schema.org/draft/2020-12/schema',title:'Poem session plugin panel and card contracts',description:'Business parameters only. Native UTF-8 byte budgets, 1 MiB combined encoded storage, session ownership, permissions and revision checks remain authoritative. Lists return unowned stored entries. Mutations return native ownership metadata; opening a panel projects to id/title/sessionId after UI application. No permission is granted.',$defs:defs,oneOf:Object.entries(methods).map(([method,key])=>({type:'object',additionalProperties:false,required:['method','params'],properties:{method:{const:method},params:{$ref:'#/$defs/'+key}}}))}};
};
