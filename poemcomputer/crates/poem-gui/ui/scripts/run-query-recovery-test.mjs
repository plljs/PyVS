// Browser integration: settings races, cancellation, and sites that deny framing.
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { readFileSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const csp = JSON.parse(readFileSync('../tauri.conf.json', 'utf8')).app.security.csp;
const profile = mkdtempSync(join(tmpdir(), 'poem-query-recovery-'));
const chrome = spawn(process.env.CHROME_PATH || 'C:/Program Files/Google/Chrome/Application/chrome.exe', ['--headless=new', '--remote-debugging-port=9358', `--user-data-dir=${profile}`, '--no-first-run', '--disable-gpu', 'about:blank'], { stdio: 'ignore' });
const vite = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--port', '5218', '--strictPort'], { stdio: ['ignore', 'pipe', 'pipe'] });
let viteLog = ''; vite.stdout.on('data', data => { viteLog += data; }); vite.stderr.on('data', data => { viteLog += data; });
const exits = [chrome, vite].map(child => new Promise(resolve => child.once('exit', resolve)));
const external = createServer((req, res) => {
  if(req.url==='/slow')return;
  res.setHeader('Content-Type', 'text/html');
  if (req.url === '/deny') res.setHeader('X-Frame-Options', 'DENY');
  if (req.url === '/sameorigin') res.setHeader('X-Frame-Options', 'SAMEORIGIN');
  if (req.url === '/ancestors') res.setHeader('Content-Security-Policy', "frame-ancestors 'none'");
  res.end(`<h1>Example Domain fixture</h1><script>window.fixtureLoaded=true;let isolated=false;try{void parent.__TAURI_INTERNALS__}catch{isolated=true}parent.postMessage({fixture:'example-loaded',isolated},'*');</script>`);
});
const host = createServer((req, res) => {
  if (req.url === '/probe.js') { res.setHeader('Content-Type', 'text/javascript'); res.end(`window.__TAURI_INTERNALS__={secret:true};window.violations=[];addEventListener('securitypolicyviolation',e=>violations.push(e.effectiveDirective));addEventListener('message',e=>{if(e.source===document.querySelector('iframe').contentWindow)window.probe=e.data;});`); return; }
  res.setHeader('Content-Type', 'text/html');
  res.setHeader('Content-Security-Policy', req.url === '/blocked' ? csp.replace(/frame-src[^;]+/, "frame-src 'self'") : csp);
  const route = ['/deny', '/sameorigin', '/ancestors'].includes(req.url) ? req.url : '/example';
  res.end(`<script src="/probe.js"></script><iframe title="external page" sandbox="allow-scripts allow-forms allow-popups" src="http://localhost:5219${route}"></iframe>`);
});
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
let ws, checks = 0;
async function reachable(url) { for (let i = 0; i < 120; i++) { try { if ((await fetch(url)).ok) return; } catch {} await sleep(250); } throw Error(`Startup timeout ${url}\n${viteLog.slice(-3000)}`); }
try {
  await Promise.all([new Promise(resolve => external.listen(5219, resolve)), new Promise(resolve => host.listen(5220, resolve))]);
  await Promise.all([reachable('http://localhost:5218/query-recovery-regression.html'), reachable('http://localhost:9358/json/version')]);
  const pages = await (await fetch('http://localhost:9358/json')).json();
  ws = new WebSocket(pages.find(page => page.type === 'page').webSocketDebuggerUrl);
  await new Promise((resolve, reject) => { ws.addEventListener('open', resolve); ws.addEventListener('error', reject); });
  let sequence = 0; const pending = new Map(), exceptions = [], browserLogs = [];
  ws.addEventListener('message', ({ data }) => {
    const message = JSON.parse(data);
    if (pending.has(message.id)) { pending.get(message.id)(message); pending.delete(message.id); }
    if (message.method === 'Runtime.exceptionThrown') exceptions.push(message.params.exceptionDetails?.exception?.description || message.params.exceptionDetails?.text);
    if (message.method === 'Log.entryAdded') browserLogs.push(message.params.entry.text);
    if (message.method === 'Target.attachedToTarget') {
      const session = message.params.sessionId;
      void (async()=>{await send('Log.enable',{},session);await send('Runtime.runIfWaitingForDebugger',{},session);})().catch(error=>exceptions.push(String(error)));
    }
  });
  const send = (method, params = {}, sessionId) => new Promise((resolve, reject) => { const id = ++sequence; const timer = setTimeout(() => { pending.delete(id); reject(Error(`CDP timeout ${method}`)); }, 15000); pending.set(id, result => { clearTimeout(timer); resolve(result); }); ws.send(JSON.stringify({ id, method, params, sessionId })); });
  const evaluate = async expression => { const result = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }); if (result.error || result.result?.exceptionDetails) throw Error(JSON.stringify(result.error || result.result.exceptionDetails)); return result.result.result?.value; };
  const until = async expression => { for (let i = 0; i < 120; i++) { if (await evaluate(expression)) return; await sleep(100); } throw Error(`Condition timeout: ${expression}\n${await evaluate('document.body.innerText')}`); };
  const check = async (label, expression) => { if (!await evaluate(expression)) throw Error(`FAIL ${label}`); checks++; console.log(`PASS ${label}`); };
  await send('Runtime.enable'); await send('Page.enable');
  await send('Log.enable');
  await send('Target.setAutoAttach',{autoAttach:true,waitForDebuggerOnStart:true,flatten:true});
  await send('Page.navigate', { url: 'http://localhost:5220/blocked' });
  await until(`window.violations?.includes('frame-src')`);
  await check('self-only CSP reproduces the original framing failure', `!window.probe`);
  await send('Page.navigate', { url: 'http://localhost:5220/allowed' });
  await until(`window.probe?.fixture==='example-loaded'`);
  await check('production CSP permits sandboxed external frames', `probe.isolated && !violations.includes('frame-src')`);
  for (const route of ['/deny', '/sameorigin', '/ancestors']) {
    browserLogs.length=0;
    await send('Page.navigate', { url: `http://localhost:5220${route}` });
    for(let i=0;i<100&&!browserLogs.some(text=>/X-Frame-Options|frame-ancestors/i.test(text));i++)await sleep(100);
    if(!browserLogs.some(text=>/X-Frame-Options|frame-ancestors/i.test(text)))throw Error(`Missing frame rejection: ${JSON.stringify(browserLogs)}`);
    await check(`application CSP cannot override website ${route} policy`, `!window.probe && !violations.includes('frame-src')`);
  }
  await send('Page.navigate', { url: 'http://localhost:5218/query-recovery-regression.html' });
  await until(`window.recovery?.ready()`);
  await evaluate('(async()=>{window.configResult=await recovery.configRace()})()');
  await check('provider and model are saved in separate scopes', `configResult.writes.length===2 && configResult.writes[0].scope==='user' && configResult.writes[0].updates.provider==='anthropic' && configResult.writes[1].scope==='workspace' && configResult.writes[1].updates.model==='selected-model'`);
  await check('session switch cannot redirect the pending model save', `configResult.writes.every(w=>w.workingDirectory==='D:/alpha') && configResult.alpha.model==='selected-model' && !configResult.beta && configResult.workspace==='D:/beta' && configResult.model!=='selected-model'`);
  await evaluate('(async()=>{window.explicitResult=await recovery.explicitSave()})()');
  await check('explicit workspace also splits user-only settings', `explicitResult.length===2 && explicitResult.every(w=>w.workingDirectory==='D:/explicit') && explicitResult[0].scope==='user' && explicitResult[1].scope==='workspace'`);
  await check('failed provider save rejects and stops the model write', `recovery.failedSave()`);
  await check('cancellation uses metadata and does not swallow ordinary failures', `recovery.isQueryCancellation({code:'gui.query.cancelled'}) && recovery.isQueryCancellation({errorType:'cancelled'}) && !recovery.isQueryCancellation({code:'gui.query.failed',detail:'tool output says Query cancelled'}) && !recovery.isQueryCancellation({errorType:'timed_out'})`);
  await check('historical cancellation codes are recognized without matching quoted output', `recovery.isQueryCancellation({message:'[0xP0003041] CLI 配置错误：[0xP0011004] Query cancelled'}) && recovery.isQueryCancellation('[0xP0003021] Query cancelled') && !recovery.isQueryCancellation({message:'Tool output: [0xP0011004] Query cancelled'}) && !recovery.isQueryCancellation({errorType:'timed_out',message:'[0xP0011004] Query cancelled'})`);
  await evaluate(`recovery.emit('started');recovery.emit('content_delta','active',{delta:'保留取消瞬间的文字'});recovery.emit('error','active',{errorType:'cancelled',message:'请求已取消'});recovery.emit('finished');`);
  await check('panel cancellation preserves buffered content and terminal status', `recovery.state().messages[0].content==='保留取消瞬间的文字' && recovery.state().messages[0].status==='cancelled' && !recovery.state().messages[0].process_items?.some(i=>i.type==='error') && !recovery.state().querying`);
  await evaluate(`recovery.prepare();recovery.emit('started','background');recovery.emit('content_delta','background',{delta:'后台部分结果'});recovery.emit('cancelled','background');recovery.emit('finished','background');`);
  await check('background cancellation leaves active session running', `recovery.state().querying && recovery.state().messages[0].status==='pending' && recovery.state().panels.find(p=>p.id==='background').messages[0].status==='cancelled' && recovery.state().panels.find(p=>p.id==='background').messages[0].content==='后台部分结果'`);
  await evaluate(`recovery.emit('started');recovery.emit('error','active',{errorType:'timed_out',message:'真实超时'});recovery.emit('finished');`);
  await check('timeout remains a visible error', `recovery.state().messages[0].status==='error' && recovery.state().messages[0].process_items.some(i=>i.type==='error')`);
  await evaluate(`window.child=recovery.subagentMessages('child',[{type:'round_started',roundId:'one',prompt:'work',timestamp:1},{type:'content_delta',roundId:'one',delta:'子 Agent 部分结果'},{type:'tool_call',roundId:'one',toolCall:{id:'read',name:'Read',input:{path:'a.rs'}}},{type:'cancelled',roundId:'one',message:'请求已取消',timestamp:2},{type:'round_cancelled',roundId:'one',code:'0xP0003021',timestamp:3},{type:'round_finished',roundId:'one',timestamp:4}]);`);
  await check('child history retains work and cancellation through replay', `child.filter(m=>m.role==='assistant').length===1 && child.at(-1).status==='cancelled' && child.at(-1).tool_uses[0].status==='cancelled' && (child.at(-1).content+child.at(-1).thinking).includes('子 Agent 部分结果') && !child.at(-1).process_items.some(i=>i.type==='error')`);
  await evaluate(`window.failedChild=recovery.subagentMessages('child',[{type:'round_started',prompt:'work'},{type:'round_failed',errorType:'timed_out',message:'超时'}]);`);
  await check('child timeout is not normalized to cancellation', `failedChild.at(-1).status==='error' && failedChild.at(-1).process_items.some(i=>i.type==='error')`);
  await evaluate(`(async()=>{window.rejected=await recovery.rejectedQuery('cancelled')})()`);
  await check('invoke rejection preserves cancellation and partial response', `rejected.at(-1).status==='cancelled' && rejected.at(-1).content==='invoke partial result' && !rejected.at(-1).process_items?.some(i=>i.type==='error')`);
  await evaluate(`(async()=>{window.rejected=await recovery.rejectedQuery('failure')})()`);
  await check('genuine invoke failure after cancellation stays visible', `rejected.at(-1).status==='error' && rejected.at(-1).process_items.some(i=>i.type==='error' && i.text.includes('fixture persistence failure'))`);
  await evaluate(`recovery.mode('legacy')`); await sleep(200); await until('recovery.ready()');
  await evaluate(`recovery.prepare();recovery.emit('started');recovery.emit('content_delta','active',{delta:'legacy final queued tokens'});recovery.emit('error','active',{errorType:'cancelled',message:'请求已取消'});recovery.emit('finished');`);
  await check('legacy streaming drains queued tokens on cancellation', `recovery.state().messages[0].status==='cancelled' && recovery.state().messages[0].content==='legacy final queued tokens' && !recovery.state().querying`);
  await evaluate(`window.previewLoads=0;addEventListener('message',e=>{if(e.source===document.querySelector('iframe')?.contentWindow&&e.data.fixture==='example-loaded'){window.previewLoads++;window.previewIsolated=e.data.isolated;}});recovery.csp(${JSON.stringify(csp)});recovery.mode('web');`);
  await until('window.previewLoads===1');
  await check('web content loads inside the panel without opening any windows', `previewIsolated && recovery.previews.length===0 && recovery.opened.length===0 && document.querySelector('iframe').src==='http://localhost:5219/example'`);
  await check('remote frame remains sandboxed without app access', `document.querySelector('iframe').sandbox.value==='allow-scripts allow-forms allow-popups' && document.querySelector('iframe').referrerPolicy==='no-referrer'`);
  await check('frame load is described as request completion instead of render success', `document.querySelector('[role=status]').textContent.includes('请求已结束') && document.body.innerText.includes('X-Frame-Options')`);
  await evaluate(`document.querySelector('.resource-toolbar button').click()`);
  await until('window.previewLoads===2');
  await check('reload remounts the embedded frame without a standalone webview', 'previewLoads===2 && recovery.previews.length===0');
  await evaluate(`recovery.failBrowser();Array.from(document.querySelectorAll('button')).find(b=>b.innerText.includes('默认浏览器')).click()`);
  await until(`document.querySelector('[role=alert]')?.textContent.includes('fixture browser failed')`);
  await check('browser launch errors do not remove the embedded page', `!!document.querySelector('iframe') && recovery.opened.length===0`);
  await evaluate(`Array.from(document.querySelectorAll('button')).find(b=>b.innerText.includes('默认浏览器')).click()`);
  await until('recovery.opened.length===1');
  await check('browser fallback uses the validated native command', `recovery.opened.at(-1)==='http://localhost:5219/example'`);
  await check('manual browser retry clears its error and keeps the frame', `!document.querySelector('[role=alert]') && !!document.querySelector('iframe') && document.body.innerText.includes('已交给默认浏览器打开')`);
  for(const route of ['deny','sameorigin','ancestors']){
    browserLogs.length=0;
    await evaluate(`recovery.mode('web-${route}')`);
    for(let i=0;i<100&&!browserLogs.some(text=>/X-Frame-Options|frame-ancestors/i.test(text));i++)await sleep(100);
    if(!browserLogs.some(text=>/X-Frame-Options|frame-ancestors/i.test(text)))throw Error(`Missing UI frame rejection for ${route}`);
    await check(`${route} policy keeps in-panel frame with honest help and manual fallback`, `document.querySelector('iframe')?.src==='http://localhost:5219/${route}' && document.body.innerText.includes('禁止嵌入') && !document.body.innerText.includes('加载成功') && recovery.previews.length===0 && recovery.opened.length===1`);
  }
  await evaluate(`document.querySelector('iframe').dispatchEvent(new Event('error',{bubbles:true}))`);
  await until(`document.querySelector('[role=status]').textContent.includes('未能显示')`);
  await check('frame errors stay visible inside the current panel', `document.querySelector('[role=status]').textContent.includes('未能显示') && !!document.querySelector('iframe')`);
  await evaluate(`document.querySelector('iframe').dispatchEvent(new Event('load'))`);
  await check('a later load event cannot erase an existing frame error', `document.querySelector('[role=status]').textContent.includes('未能显示')`);
  await evaluate(`recovery.mode('web-slow')`);
  await until(`document.querySelector('[role=status]')?.textContent.includes('正在请求')`);
  for(let i=0;i<180&&!await evaluate(`document.querySelector('[role=status]')?.textContent.includes('仍未响应')`);i++)await sleep(100);
  await check('slow frame shows waiting state while keeping in-panel retry and no auto windows', `document.querySelector('[role=status]').textContent.includes('仍未响应') && !!document.querySelector('iframe') && recovery.previews.length===0 && recovery.opened.length===1`);
  if (exceptions.length) throw Error(exceptions.join('\n'));
  console.log(`Query recovery: ${checks} checks passed`);
} finally {
  ws?.close(); chrome.kill(); vite.kill(); await Promise.all(exits);
  external.closeAllConnections();host.closeAllConnections();
  await Promise.all([new Promise(resolve=>external.close(resolve)),new Promise(resolve=>host.close(resolve))]);
  try { rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch {}
}
