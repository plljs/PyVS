const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const ui=path.resolve(__dirname,'../crates/poem-gui/ui'),ts=require(path.join(ui,'node_modules/typescript'));
const states=[];let cursor=0;const element=(type,props)=>({type,props});const config={agents:[],language:'zh'};
class Reader {readAsDataURL(file){file.arrayBuffer().then(bytes=>{this.result=`data:${file.type};base64,${Buffer.from(bytes).toString('base64')}`;this.onload();}).catch(()=>this.onerror());}}
const deps={react:{useState:initial=>{const i=cursor++;if(!(i in states))states[i]=initial;return [states[i],v=>states[i]=typeof v==='function'?v(states[i]):v]},useRef:()=>({current:null}),useMemo:f=>f(),useEffect(){}},'react/jsx-runtime':{jsx:element,jsxs:element,Fragment:'fragment'},'../../stores/useConfigStore':{useConfigStore:Object.assign(()=>({config}),{getState:()=>({config})})},'../../stores/useMessageStore':{useMessageStore:Object.assign(()=>({sendMessage:async()=>{},cancelQuery(){},isQuerying:false}),{getState:()=>({})})},'../../stores/useSessionStore':{useSessionStore:()=>({currentSession:{id:'media-session'}})},'../../stores/useUIStore':{useUIStore:selector=>selector({addToast(){}})},'../../i18n':{useI18n:()=>({t:k=>k}),translate:(_l,k)=>k},'../../utils/agentCatalog':{buildAgentCatalog:()=>[]},'../../commands/slashCommands':{matchSlashCommands:()=>[],resolveSlashCommand:()=>null},'@tauri-apps/api/core':{invoke:async()=>[]},'../../utils/errors':{formatInvokeError:String}};
const moduleObject={exports:{}};let source=fs.readFileSync(path.join(ui,'src/components/input/InputComposer.tsx'),'utf8')+'\nexport {buildMessageContent};';
vm.runInNewContext(ts.transpileModule(source,{compilerOptions:{module:ts.ModuleKind.CommonJS,jsx:ts.JsxEmit.ReactJSX,target:ts.ScriptTarget.ES2022}}).outputText,{module:moduleObject,exports:moduleObject.exports,require:n=>deps[n]||{},console,setTimeout,clearTimeout,Blob,FileReader:Reader});
function find(node,test){if(!node||typeof node!=='object')return;if(test(node))return node;for(const child of [node.props?.children].flat(Infinity)){const found=find(child,test);if(found)return found;}}
function render(){cursor=0;return moduleObject.exports.InputComposer({});}
(async()=>{
 const file={name:'声音.wav',type:'audio/wav',size:9,arrayBuffer:async()=>Buffer.from('RIFFaudio')};let prevented=false;
 find(render(),n=>n.type==='textarea').props.onPaste({preventDefault(){prevented=true},clipboardData:{files:[file],getData:()=>''}});
 await new Promise(setImmediate);assert.equal(prevented,true);assert.equal(states[1][0].kind,'audio');assert.equal(states[1][0].content,'data:audio/wav;base64,UklGRmF1ZGlv');
 assert.ok(find(render(),n=>n.type==='audio'&&n.props.controls));
 const message=moduleObject.exports.buildMessageContent('请转写',states[1]);assert.ok(message.includes('![声音.wav](data:audio/wav;base64,UklGRmF1ZGlv)'));
 const dropped={name:'scene.png',type:'image/png',size:5,arrayBuffer:async()=>Buffer.from('image')};let drop=false;
 find(render(),n=>String(n.props?.className).includes('composer-card')).props.onDrop({preventDefault(){drop=true},dataTransfer:{files:[dropped]}});
 await new Promise(setImmediate);assert.equal(drop,true);assert.equal(states[1][1].kind,'image');assert.ok(find(render(),n=>n.type==='img'&&n.props.src==='data:image/png;base64,aW1hZ2U='));
 const links={exports:{}};vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(ui,'src/utils/resourceLinks.ts'),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS}}).outputText,{module:links,exports:links.exports,URL});
 assert.equal(links.exports.resourceUrlTransform('data:audio/wav;base64,UklGRmF1ZGlv'),'data:audio/wav;base64,UklGRmF1ZGlv');assert.equal(links.exports.resourceUrlTransform('javascript:alert(1)'),'');
 console.log('PASS: clipboard audio file, audio playback, canonical media marker, image drag/drop preview, media URL allowlist');
})().catch(error=>{console.error(error);process.exitCode=1;});
