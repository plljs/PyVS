import { translateCurrent } from "../i18n";
import { parseToolValue } from './toolValues';
export interface ChatMedia {src:string; title:string; kind:'image'|'audio'}
export function mediaSource(src:string):boolean {
  return /^(https?:\/\/|data:(image\/(png|jpeg|gif|webp|bmp)|audio\/(wav|mpeg|mp3|mp4|ogg|webm|flac));base64,)/i.test(src) || (!/^[a-z][a-z\d+.-]*:/i.test(src) || /^[a-z]:[\\/]/i.test(src) || /^file:/i.test(src)) && /\.(png|jpe?g|gif|webp|bmp|svg)(?:[?#].*)?$/i.test(src);
}
export function markdownMedia(text:string):{text:string;media:ChatMedia[]} {
  const media:ChatMedia[]=[];let output='',cursor=0,search=0;
  const fences:Array<[number,number]>=[];let opened=-1;let fence='';
  for(const match of text.matchAll(/^[ \t]{0,3}(`{3,}|~{3,})[^\n]*$/gm)){if(opened<0){opened=match.index!;fence=match[1][0];}else if(match[1][0]===fence){fences.push([opened,match.index!+match[0].length]);opened=-1;}}
  if(opened>=0)fences.push([opened,text.length]);
  for(const match of text.matchAll(/(`+)[^\n]*?\1/g))fences.push([match.index!,match.index!+match[0].length]);
  while(search<text.length){const start=text.indexOf('![',search);if(start<0)break;search=start+2;
    if(fences.some(([a,b])=>start>=a&&start<b))continue;
    const labelEnd=text.indexOf('](',search);if(labelEnd<0||text.slice(search,labelEnd).includes('\n'))continue;
    let end=labelEnd+2,depth=1;
    for(;end<text.length;end++){if(text[end]==='\\'&&['(',')'].includes(text[end+1])){end++;continue;}if(text[end]==='(')depth++;if(text[end]===')'&&!--depth)break;}
    if(depth)continue;
    let src=text.slice(labelEnd+2,end).trim().replace(/\s+["'][^"']*["']$/,'');if(src.startsWith('<')&&src.endsWith('>'))src=src.slice(1,-1);
    search=end+1;if(!mediaSource(src))continue;
    media.push({src,title:text.slice(start+2,labelEnd)||translateCurrent("ui.text.08491f93c0e2"),kind:src.startsWith('data:audio/')?'audio':'image'});
    output+=text.slice(cursor,start);cursor=end+1;
  }
  for(const match of text.matchAll(/(?<!!)\[([^\]\n]*)\]\(([^)\n]+)\)/g)){if(fences.some(([a,b])=>match.index!>=a&&match.index!<b))continue;const src=match[2].trim().replace(/^<|>$/g,'');if(/\.(png|jpe?g|gif|webp|bmp|svg)(?:[?#].*)?$/i.test(src)&&mediaSource(src))media.push({src,title:match[1]||translateCurrent("ui.text.dab8a74fd0e0"),kind:'image'});}
  return {text:output+text.slice(cursor),media};
}
export function toolMedia(value:unknown,depth=0):ChatMedia[]{
  if(depth>7)return [];
  const parsed=parseToolValue(value);
  if(typeof parsed==='string'){const media=markdownMedia(parsed).media;for(const match of parsed.matchAll(/https?:\/\/[^\s<>"']+\.(?:png|jpe?g|gif|webp|bmp)(?:\?[^\s<>"']*)?/gi))media.push({src:match[0],title:translateCurrent("ui.text.58b00ebcdee2"),kind:'image'});const path=parsed.trim().replace(/^["']|["']$/g,'');if(/^(?:[a-z]:[\\/]|\/|file:)/i.test(path)&&/\.(png|jpe?g|gif|webp|bmp|svg)$/i.test(path))media.push({src:path,title:path.split(/[\\/]/).pop()||translateCurrent("ui.text.8894375c4014"),kind:'image'});return media;}
  if(Array.isArray(parsed))return parsed.slice(0,100).flatMap(v=>toolMedia(v,depth+1));
  if(!parsed||typeof parsed!=='object')return [];
  const r=parsed as Record<string,unknown>;const result:ChatMedia[]=[];
  const mime=String(r.mediaType||r.media_type||(r.source as Record<string,unknown>)?.media_type||'image/png');
  const bytes=r.base64||r.b64_json||(r.source as Record<string,unknown>)?.data;
  if(r.type==='audio'&&typeof bytes==='string'&&/^audio\/(wav|mpeg|mp3|mp4|ogg|webm|flac)$/.test(mime))result.push({src:`data:${mime};base64,${bytes}`,title:translateCurrent("ui.text.bff9f75e3a04"),kind:'audio'});
  if((r.type==='image'||r.b64_json)&&typeof bytes==='string'&&/^image\/(png|jpeg|gif|webp|bmp)$/.test(mime))result.push({src:`data:${mime};base64,${bytes}`,title:translateCurrent("ui.text.add776c736c8"),kind:'image'});
  for(const key of ['filePath','file_path','image_url','url','download_path','output_file','path','thumbnail','original','image']){
    const raw=r[key];const src=typeof raw==='string'?raw:raw&&typeof raw==='object'?String((raw as Record<string,unknown>).url||''):'';
    if(src&&mediaSource(src)&&(/\.(png|jpe?g|gif|webp|bmp|svg)(?:[?#].*)?$/i.test(src)||r.type==='image'||['image_url','thumbnail','original','image'].includes(key)))result.push({src,title:String(r.title||r.name||src.split(/[\\/]/).pop()||translateCurrent("ui.text.add776c736c8")),kind:'image'});
  }
  for(const key of ['content','result','output','data','images','results','items'])if(r[key])result.push(...toolMedia(r[key],depth+1));
  return result.slice(0,64);
}
export function uniqueMedia(items:ChatMedia[]):ChatMedia[]{const seen=new Set<string>();return items.filter(item=>{if(seen.has(item.src))return false;seen.add(item.src);return true;}).slice(0,64);}
