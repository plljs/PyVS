/** One public page result shape across workbench and chat frames.
 * Native page bodies remain available to trusted renderers before this projection.
 */
export function publicPluginPageResult(method:string,result:unknown):unknown {
 const page=(value:unknown,withTitle:boolean)=>{
  if(!value||typeof value!=='object'||!('id' in value)||typeof value.id!=='string')throw new Error('Invalid host page result');
  if(!withTitle)return {id:value.id};
  if(!('title' in value)||typeof value.title!=='string')throw new Error('Invalid host page title');
  return {id:value.id,title:value.title};
 };
 switch(method){
  case 'pages.list':if(!Array.isArray(result))throw new Error('Invalid host page list');return result.map(value=>page(value,true));
  case 'pages.create':return page(result,true);
  case 'pages.open':return page(result,false);
  case 'pages.remove':return null;
  default:return result;
 }
}
