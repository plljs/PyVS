// Browser regression of customized tool cards, native results and persisted envelopes.
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';

const port = 5214;
const debugPort = 9354;
const profileParent = resolve(tmpdir());
const profile = mkdtempSync(join(profileParent, 'poem-tool-cards-'));
const chromePath = process.env.CHROME_PATH || 'C:/Program Files/Google/Chrome/Application/chrome.exe';
const vite = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--port', String(port), '--strictPort'], { stdio: ['ignore', 'pipe', 'pipe'] });
let viteLog = '';
vite.stdout.on('data', data => { viteLog += data; });
vite.stderr.on('data', data => { viteLog += data; });
const chrome = spawn(chromePath, ['--headless=new', `--remote-debugging-port=${debugPort}`, `--user-data-dir=${profile}`, '--no-first-run', '--disable-gpu', 'about:blank'], { stdio: 'ignore' });
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
let ws;
let checks = 0;
const exits = [vite, chrome].map(process => new Promise(resolve => process.once('exit', resolve)));
async function reachable(url) {
  for (let attempt = 0; attempt < 120; attempt++) {
    try { if ((await fetch(url)).ok) return; } catch { /* retry startup */ }
    await sleep(250);
  }
  throw new Error(`Startup timeout: ${url}\n${viteLog.slice(-3000)}`);
}
try {
  await reachable(`http://localhost:${port}/tool-cards-regression.html`);
  await reachable(`http://localhost:${debugPort}/json/version`);
  const pages = await (await fetch(`http://localhost:${debugPort}/json`)).json();
  ws = new WebSocket(pages.find(page => page.type === 'page').webSocketDebuggerUrl);
  await new Promise((resolve, reject) => { ws.addEventListener('open', resolve); ws.addEventListener('error', reject); });
  let sequence = 0;
  const pending = new Map();
  const exceptions = [];
  ws.addEventListener('message', ({ data }) => {
    const message = JSON.parse(data);
    if (pending.has(message.id)) { pending.get(message.id)(message); pending.delete(message.id); }
    if (message.method === 'Runtime.exceptionThrown') exceptions.push(message.params.exceptionDetails?.exception?.description || message.params.exceptionDetails?.text);
  });
  const send = (method, params = {}) => new Promise((resolve, reject) => {
    const id = ++sequence;
    const timer = setTimeout(() => { pending.delete(id); reject(new Error(`CDP timeout: ${method}`)); }, 15000);
    pending.set(id, value => { clearTimeout(timer); resolve(value); });
    ws.send(JSON.stringify({ id, method, params }));
  });
  const evaluate = async expression => {
    const result = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    if (result.error || result.result?.exceptionDetails) throw new Error(JSON.stringify(result.error || result.result.exceptionDetails));
    return result.result.result?.value;
  };
  const until = async expression => {
    for (let attempt = 0; attempt < 120; attempt++) { if (await evaluate(expression)) return; await sleep(100); }
    throw new Error(`Condition timeout: ${expression}\n${await evaluate('document.body.innerText')}`);
  };
  const check = async (label, expression) => {
    if (!await evaluate(expression)) throw new Error(`FAIL ${label}`);
    checks++; console.log(`PASS ${label}`);
  };
  await send('Runtime.enable');
  await send('Page.enable');
  await send('Emulation.setDeviceMetricsOverride', {width:900,height:800,deviceScaleFactor:1,mobile:false});
  await send('Page.navigate', {url:`http://localhost:${port}/tool-cards-regression.html`});
  await until(`Boolean(window.cardsFixture) && document.querySelectorAll('.tool-activity-card').length === 26`);
  const card = key => `document.querySelector('[data-sample="${key}"]')`;
  const has = (key, text) => `${card(key)}.innerText.includes(${JSON.stringify(text)})`;
  await check('known tools have semantic families', `cardsFixture.customizedToolNames.length >= 68 && cardsFixture.customizedToolNames.every(name => cardsFixture.toolCardKind(name) !== 'extension')`);
  await check('generic argument headings removed', `!Array.from(document.querySelectorAll('.tool-detail-label')).some(row => /输入参数|执行结果/.test(row.innerText))`);
  for (const [key, text] of Object.entries({clock:'2026-12-05 15:46:23 UTC',sleep:'2500 ms',glob:'src/**/*.rs',grep:':42',tools:'阅读文件',skills:'design-review',tasks:'worker',todos:'核对页面',agent:'provider-1',agents:'reviewer',channels:'tester',events:'代码检查已完成',message:'请核对最终布局。',web:'Language documentation',fetch:'网页正文',cron:'每天 09:00',notebook:'print',lsp:'definition',resources:'测试结果',skill:'Review checklist',settings:'false',output:'null',question:'紧凑布局',shell:'Get-ChildItem',read:'fn main',write:'fn main'})) {
    await check(`${key} semantic content`, has(key,text));
  }
  await check('file links rendered', `${card('glob')}.querySelectorAll('a').length === 2`);
  await check('markdown rendered', `Boolean(${card('fetch')}.querySelector('h2'))`);
  await check('raw records lazily mounted', `Array.from(document.querySelectorAll('.tool-card-raw')).every(row => !row.open && !row.querySelector('.tool-code-card'))`);
  const shot = await send('Page.captureScreenshot', {format:'png',captureBeyondViewport:false});
  writeFileSync(join(tmpdir(),'poem-custom-tool-cards-ui.png'), Buffer.from(shot.result.data,'base64'));
  await evaluate(`${card('agent')}.querySelector('.tool-card-open').click(); true`);
  await check('agent navigation retained', `window.openedAgent?.parentSessionId === 'fixture-session' && window.openedAgent?.agent?.id === 'agent-1'`);
  const sample = async name => {await evaluate(`cardsFixture.sample(${JSON.stringify(name)}); true`); await until(name === 'all' ? `document.querySelectorAll('.tool-activity-card').length === 26` : `Boolean(${card(name)}?.querySelector('.tool-activity-card'))`);};
  await sample('wrapped'); await check('transport text unwrapped',has('wrapped','2026-12-05 15:46:23 UTC'));
  await sample('completedAgent'); await check('completed agent retains ID and Markdown', `document.body.innerText.includes('finished-agent') && document.querySelector('h2')?.innerText === '已完成审查'`);
  await sample('wrappedSearch'); await check('success envelope retains search results',has('wrappedSearch','match found'));
  await sample('markdownCell'); await check('notebook Markdown and outputs retained', `document.querySelector('h2')?.innerText === '笔记' && document.body.innerText.includes('输出已保留')`);
  await sample('definition'); await check('LSP location uses one-based lines and links', `Boolean(document.querySelector('a[href="src/main.rs"]')) && document.body.innerText.includes(':12') && !document.querySelector('.tool-card-body .tool-code-card')`);
  await sample('skillResult'); await check('native Skill result rendered', `document.querySelector('h2')?.innerText === '实际技能结果' && document.body.innerText.includes('review')`);
  await sample('mcp'); await check('MCP keeps custom title and typed body', `document.body.innerText.includes('docs / lookup') && document.body.innerText.includes('MCP 结构化结果') && document.querySelector('[data-card-kind="resource"]') !== null`);
  await sample('terminalError'); await check('failed command retains partial output', `document.body.innerText.includes('partial output') && document.body.innerText.includes('missing.txt does not exist') && document.body.innerText.includes('Get-Content missing.txt')`);
  await sample('actualTools'); await check('native discovery strings localized', `document.querySelector('.tool-card-body').innerText.includes('阅读文件') && document.querySelector('.tool-card-body').innerText.includes('搜索内容')`);
  await sample('truncated'); await check('partial search result is marked',has('truncated','当前显示部分结果'));
  await sample('answered'); await check('question highlights actual selected answer', `document.querySelector('[data-selected="true"]')?.innerText === '灰色' && document.querySelector('.tool-card-answer')?.innerText === '灰色'`);
  await sample('goal'); await check('goal objective retained',has('goal','完成页面验证'));
  await sample('historicalAnswer'); await check('history without question input retains answers', `document.body.innerText.includes('使用哪种布局') && document.querySelector('.tool-card-answer')?.innerText === '紧凑布局'`);
  await sample('embeddedResource'); await check('embedded MCP resource is linked', `Boolean(document.querySelector('a')) && document.body.innerText.includes('嵌套资源正文')`);
  await sample('failed'); await check('error alert', `document.querySelector('[role="alert"]').innerText.includes('Access denied')`);
  await sample('running'); await check('waiting and progress', `document.body.innerText.includes('等待工具返回') && document.body.innerText.includes('等待检索结果') && !document.querySelector('.tool-card-badge[data-state="complete"]')`);
  await sample('empty'); await check('empty result hint', `Boolean(document.querySelector('.tool-card-empty'))`);
  await sample('cancelled'); await check('cancelled tool is neutral and stops waiting', `document.querySelector('.tool-status-badge').dataset.status==='cancelled' && document.body.innerText.includes('查询已取消') && !document.body.innerText.includes('等待工具返回') && !document.querySelector('[role="alert"]')`);
  await sample('unknown'); await check('plugin fallback is safe', `!window.toolCardXSS && document.body.innerText.includes('false')`);
  await evaluate(`document.querySelector('.tool-card-raw').open=true; true`);
  await until(`Boolean(document.querySelector('.tool-card-raw .tool-code-card'))`);
  await evaluate(`document.querySelector('.tool-card-raw .tool-code-copy').click(); true`);
  await until(`Boolean(window.cardCopied)`);
  await check('raw copy is lossless', `(()=>{const raw=JSON.parse(cardCopied);return raw.input.original_input==='retained' && raw.result.zero===0 && raw.result.nothing===null;})()`);
  await sample('large'); await check('large list first page', `document.querySelectorAll('.tool-card-list-item').length === 30`);
  await evaluate(`document.querySelector('.tool-card-more').click(); true`);
  await until(`document.querySelectorAll('.tool-card-list-item').length === 60`);
  await evaluate(`document.querySelector('.tool-card-more').click(); true`);
  await until(`document.querySelectorAll('.tool-card-list-item').length === 65`);
  await check('large list fully accessible', `document.body.innerText.includes('worker-64') && !document.querySelector('.tool-card-more')`);
  await sample('all');
  await send('Emulation.setDeviceMetricsOverride', {width:360,height:800,deviceScaleFactor:1,mobile:false});
  await check('narrow viewport fits', `document.documentElement.scrollWidth <= 360`);
  await evaluate(`cardsFixture.theme('light'); true`);
  await until(`getComputedStyle(document.querySelector('.tool-activity-frame > .process-tool-heading')).backgroundColor === 'rgb(233, 234, 237)'`);
  await check('light card palette', `getComputedStyle(document.querySelector('.tool-activity-frame > .process-tool-heading')).backgroundColor === 'rgb(233, 234, 237)'`);
  await evaluate(`cardsFixture.language('en-US'); true`);
  await until(`document.querySelector('.tool-card-raw summary').innerText === 'View original record'`);
  await check('English tool heading',has('clock','Get current time'));
  if (exceptions.length) throw new Error(exceptions.join('\n'));
  console.log(`Tool cards: ${checks} checks passed`);
} finally {
  ws?.close(); chrome.kill(); vite.kill(); await Promise.all(exits);
  if(dirname(resolve(profile))===profileParent && basename(profile).startsWith('poem-tool-cards-')){
    try{rmSync(profile,{recursive:true,force:true,maxRetries:5,retryDelay:200});}catch{}
  }
}
