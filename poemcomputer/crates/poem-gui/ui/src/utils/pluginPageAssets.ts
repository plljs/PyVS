import {parse} from 'es-module-lexer/js';
export interface PluginPageBundle {html:string;assets:Record<string,string>}
const base='https://poem-plugin.invalid/';
const moduleUrl=(key:string)=>base+key.split('/').map(encodeURIComponent).join('/');
export function assetPath(reference:string,from='index.html'):string{
 const url=new URL(reference,new URL(from,base));
 if(url.origin!==new URL(base).origin)throw new Error(`Remote plugin resource is unsupported: ${reference}. Include it in the built web directory.`);
 return decodeURIComponent(url.pathname.slice(1));
}
const decode=(uri:string)=>new TextDecoder().decode(Uint8Array.from(atob(uri.slice(uri.indexOf(',')+1)),c=>c.charCodeAt(0)));
const encode=(text:string,mime:string)=>`data:${mime};base64,${btoa(Array.from(new TextEncoder().encode(text),b=>String.fromCharCode(b)).join(''))}`;
/** Resolve ES module graphs through an import map; cyclic graphs remain valid. */
export async function preparePluginPage(bundle:PluginPageBundle):Promise<string>{
 const assets=bundle.assets;
 const resolve=(ref:string,from:string)=>{if(ref.startsWith('data:')||ref.startsWith('#'))return ref;const key=assetPath(ref,from);if(!assets[key])throw new Error(`Missing plugin resource: ${key}`);return assets[key]+(ref.includes('#')?ref.slice(ref.indexOf('#')):'');};
 const moduleName=(ref:string,from:string)=>{const key=assetPath(ref,from);if(!assets[key])throw new Error(`Missing plugin module: ${key}`);return moduleUrl(key);};
 const js=(source:string,file:string)=>{
  const edits:Array<{start:number;end:number;text:string}>=[];
  for(const item of parse(source)[0]){
   if(item.d===-2){if(source.slice(item.e,item.e+4)==='.url')edits.push({start:item.s,end:item.e+4,text:JSON.stringify(base+file)});continue;}
   if(item.n!==undefined){const value=moduleName(item.n,file);edits.push({start:item.d>=0?item.s:item.s-1,end:item.d>=0?item.e:item.e+1,text:JSON.stringify(value)});}
   else if(item.d>=0){edits.push({start:item.s,end:item.e,text:`window.__poemResolveModule((${source.slice(item.s,item.e)}),${JSON.stringify(file)})`});}
  }
  for(const edit of edits.sort((a,b)=>b.start-a.start))source=source.slice(0,edit.start)+edit.text+source.slice(edit.end);
  return source;
 };
 const css=(source:string,file:string,seen=new Set<string>()):string=>{
  if(seen.has(file))throw new Error(`Circular CSS import: ${file}`);seen=new Set([...seen,file]);
  source=source.replace(/@import\s+(?:url\(\s*)?["']([^"']+)["']\s*\)?\s*([^;]*);/g,(_,ref:string,media:string)=>{const key=assetPath(ref,file);if(!assets[key])throw new Error(`Missing plugin stylesheet: ${key}`);const result=css(decode(assets[key]),key,seen);return media.trim()?`@media ${media}{${result}}`:result;});
  return source.replace(/url\(\s*(["']?)([^"')]+)\1\s*\)/g,(_,_quote:string,ref:string)=>`url("${resolve(ref.trim(),file)}")`);
 };
 const imports:Record<string,string>={};
 const publicAssets={...assets};
 for(const [name,uri] of Object.entries(assets))if(/\.css$/i.test(name))publicAssets[name]=encode(css(decode(uri),name),'text/css');
 for(const [name,uri] of Object.entries(assets))imports[moduleUrl(name)]=/\.(m?js)$/i.test(name)?encode(js(decode(uri),name),'text/javascript'):publicAssets[name];
 const doc=new DOMParser().parseFromString(bundle.html,'text/html');
 doc.querySelectorAll('base,meta[http-equiv="Content-Security-Policy"],link[rel="modulepreload"]').forEach(el=>el.remove());
 for(const link of doc.querySelectorAll<HTMLLinkElement>('link[rel="stylesheet"]')){const key=assetPath(link.getAttribute('href')||'');if(!assets[key])throw new Error(`Missing plugin stylesheet: ${key}`);const style=doc.createElement('style');style.textContent=css(decode(assets[key]),key);link.replaceWith(style);}
 for(const style of doc.querySelectorAll('style'))style.textContent=css(style.textContent||'','index.html');
 for(const script of doc.querySelectorAll<HTMLScriptElement>('script')){
  if(script.type==='importmap')throw new Error('Bundle dependencies into the plugin web build instead of supplying a second import map.');
  if(script.src){const key=assetPath(script.getAttribute('src')||'');if(!assets[key])throw new Error(`Missing plugin script: ${key}`);script.src=imports[moduleUrl(key)]||assets[key];script.removeAttribute('integrity');script.removeAttribute('crossorigin');}
  else if(script.type==='module')script.textContent=js(script.textContent||'','index.html');
 }
 for(const element of doc.querySelectorAll<HTMLElement>('[src],[poster],[style],[srcset]')){
  if(element.tagName!=='SCRIPT')for(const attr of ['src','poster']){const ref=element.getAttribute(attr);if(ref)element.setAttribute(attr,resolve(ref,'index.html'));}
  if(element.hasAttribute('srcset'))throw new Error('Use src for packaged plugin images; srcset is not yet supported.');
  if(element.hasAttribute('style'))element.setAttribute('style',css(element.getAttribute('style')||'','index.html'));
 }
 const map=doc.createElement('script');map.type='importmap';map.textContent=JSON.stringify({imports}).replace(/</g,'\u003c');doc.head.prepend(map);
 const helper=doc.createElement('script');helper.textContent=`(()=>{
 const base=${JSON.stringify(base)},assets=${JSON.stringify(publicAssets).replace(/</g,'\\u003c')};
 const lookup=(ref,from='index.html')=>{if(String(ref).startsWith('#')||/^(data|blob):/.test(String(ref)))return undefined;const url=new URL(String(ref),new URL(from,base));if(url.origin!==new URL(base).origin)return undefined;return assets[decodeURIComponent(url.pathname.slice(1))];};
 window.__poemResolveModule=(ref,from)=>{const url=new URL(String(ref),new URL(from,base));if(!lookup(url.href))throw new Error('Missing or external plugin module: '+ref);return url.href;};
 window.__poemAssetUrl=ref=>{const value=lookup(ref);if(!value)throw new Error('Missing plugin asset: '+ref);return value;};
 const original=Element.prototype.setAttribute;
 Element.prototype.setAttribute=function(name,value){if(['src','href','poster'].includes(name.toLowerCase()))value=lookup(value)||value;return original.call(this,name,value);};
 for(const [type,key] of [[HTMLImageElement,'src'],[HTMLScriptElement,'src'],[HTMLLinkElement,'href'],[HTMLMediaElement,'src'],[HTMLSourceElement,'src']]){const d=Object.getOwnPropertyDescriptor(type.prototype,key);if(d?.set)Object.defineProperty(type.prototype,key,{...d,set(value){d.set.call(this,lookup(value)||value);}});}
 const fetchOriginal=window.fetch.bind(window);window.fetch=(input,options)=>{const value=lookup(typeof input==='string'||input instanceof URL?input:input.url);if(!value)return fetchOriginal(input,options);if(options?.method&&options.method!=='GET')return Promise.reject(new Error('Plugin assets are read-only'));const [header,data]=value.split(',');return Promise.resolve(new Response(Uint8Array.from(atob(data),c=>c.charCodeAt(0)),{headers:{'Content-Type':header.slice(5).split(';')[0]}}));};
 })();`;doc.head.prepend(helper);
 return '<!doctype html>'+doc.documentElement.outerHTML;
}
