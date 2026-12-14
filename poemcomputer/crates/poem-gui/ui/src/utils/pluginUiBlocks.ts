export type PluginUiBlock={type:'heading'|'text'|'stat'|'link'|'action';text?:string;label?:string;value?:string;url?:string;action?:'open-settings'|'refresh-catalog'|'open-route';route?:string};
/** Treat manifest UI declarations as untrusted data, including legacy packages. */
export function pluginUiBlocks(value:unknown):PluginUiBlock[]{
 if(!Array.isArray(value))return [];
 return value.slice(0,100).flatMap(item=>{
  if(!item||typeof item!=='object'||!['heading','text','stat','link','action'].includes(item.type))return [];
  const block:PluginUiBlock={type:item.type};
  for(const key of ['text','label','value','url','route'] as const)if(typeof item[key]==='string')block[key]=item[key].slice(0,10000);
  if(block.type==='link'){try{if(!['https:','http:'].includes(new URL(block.url||'').protocol))return [];}catch{return [];}}
  if(block.type==='action'){if(!['open-settings','refresh-catalog','open-route'].includes(item.action))return [];block.action=item.action;}
  return [block];
 });
}
