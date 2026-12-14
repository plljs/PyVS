// Browser regression of the actual Edit renderer and persisted tool result shapes.
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';

const port = 5212;
const debugPort = 9352;
const profileParent = resolve(tmpdir());
const profile = mkdtempSync(join(profileParent, 'poem-tool-code-'));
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
  await reachable(`http://localhost:${port}/tool-result-code-regression.html`);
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
  await send('Page.navigate', {url:`http://localhost:${port}/tool-result-code-regression.html`});
  await until(`Boolean(window.toolCodeTest && document.querySelector('[data-result-kind="agent-conversation"]'))`);
  await check('完整JSON、双重编码、围栏及原文保留', `toolCodeTest.assertions.length === 8`);
  await check('会话返回按记录卡片呈现', `document.querySelectorAll('.agent-conversation-entry').length === 7 && document.querySelector('.agent-conversation-entry[data-entry-index="20"] strong').textContent === '等待'`);
  await until(`Boolean(document.querySelector('.tool-code-card .token.property'))`);
  await check('工具参数格式化为带行号JSON', `document.querySelector('[data-entry-index="20"] .tool-code-card').dataset.language === 'json' && document.querySelectorAll('[data-entry-index="20"] .linenumber').length === 3 && document.querySelector('[data-entry-index="20"] .token.number').textContent === '1000'`);
  await check('工具结果通过调用ID恢复名称', `document.querySelector('[data-entry-index="21"] strong').textContent === '等待'`);
  await check('历史内部工具标题映射且保留原名提示', `document.querySelector('[data-entry-index="21"] strong').title === 'Sleep' && document.querySelector('[data-entry-index="22"] strong').textContent === '编辑文件' && document.querySelector('[data-entry-index="22"] .tool-code-title').textContent.includes('编辑文件')`);
  await check('历史中的Edit复用行号及差异渲染', `document.querySelectorAll('.agent-conversation-result .edit-diff-card').length === 1 && document.querySelector('[data-entry-index="23"] .review-diff-add').textContent.includes('new_name')`);
  await check('失败Edit标记错误并保留原文', `document.querySelector('[data-entry-index="24"]').dataset.error === 'true' && !document.querySelector('[data-entry-index="24"] .edit-diff-card') && document.querySelector('[data-entry-index="24"]').textContent.includes('Permission denied')`);
  await check('截断片段保留原文及偏移，不渲染成功差异', `document.querySelector('[data-entry-index="25"] .tool-entry-partial').textContent.includes('120') && document.querySelector('[data-entry-index="25"] .tool-code-card').dataset.language === 'text' && !document.querySelector('[data-entry-index="25"] .edit-diff-card')`);
  await check('脚本按文本显示', `document.querySelector('[data-entry-index="26"]').textContent.includes('<script>alert(1)</script>') && document.querySelector('[data-entry-index="26"] script') === null`);
  await check('分页游标与总数显示', `document.body.innerText.includes('57') && document.body.innerText.includes('下一游标 27')`);
  await check('灰色圆角和语法配色', `getComputedStyle(document.querySelector('.tool-code-card')).borderRadius === '12px' && getComputedStyle(document.querySelector('.tool-code-toolbar')).backgroundColor === 'rgb(38, 40, 44)' && getComputedStyle(document.querySelector('.token.number')).color === 'rgb(97, 200, 223)'`);
  const screenshot = await send('Page.captureScreenshot', {format:'png'});
  const screenshotPath = join(tmpdir(),'poem-tool-result-code-ui.png');
  writeFileSync(screenshotPath,Buffer.from(screenshot.result.data,'base64'));
  console.log(`SCREENSHOT ${screenshotPath}`);
  await evaluate(`document.querySelector('[data-entry-index="20"] .tool-code-copy').click()`);
  await until(`Boolean(window.copiedCode)`);
  await check('复制无行号且完整保留代码', `JSON.parse(copiedCode).duration_ms === 1000 && copiedCode.split(String.fromCharCode(10)).length === 3`);
  await evaluate(`document.querySelector('.agent-conversation-result > details').open=true`);
  await until(`Boolean(document.querySelector('.agent-conversation-result > details .tool-code-card'))`);
  await evaluate(`document.querySelector('.agent-conversation-result > details .tool-code-copy').click()`);
  await until(`copiedCode === toolCodeTest.raw`);
  await check('完整原始字段可以查看及复制', `copiedCode.includes('snapshot-1') && copiedCode.includes('retained original metadata')`);
  const sample = async name => {await evaluate(`toolCodeTest.sample(${JSON.stringify(name)})`); await sleep(150);};
  await sample('envelope');
  await check('传输包装中恢复同样的记录', `document.querySelectorAll('.agent-conversation-entry').length === 7`);
  await sample('empty');
  await check('空会话给出明确提示', `document.body.innerText.includes('没有可显示的会话记录') && !document.querySelector('.agent-conversation-entry')`);
  await sample('json');
  await until(`Boolean(document.querySelector('.token.boolean'))`);
  await check('未知工具JSON格式化且保留false、null、0和空字符串', `document.querySelectorAll('.linenumber').length === 7 && document.querySelector('.token.boolean').textContent === 'false' && document.querySelector('.tool-numbered-code').textContent.includes('null')`);
  await sample('read');
  await until(`Boolean(document.querySelector('.token.keyword'))`);
  await check('Read显示实际起始行号和Rust高亮', `document.querySelector('.linenumber').textContent.trim() === '5270' && document.querySelector('.token.keyword').textContent === 'fn' && document.querySelector('.tool-code-title').textContent === 'main.rs'`);
  await sample('shell');
  await check('Shell命令和JSON输出均有行号', `document.querySelectorAll('.tool-code-card').length === 2 && [...document.querySelectorAll('.tool-code-card')].every(el=>el.querySelector('.linenumber')) && document.querySelector('[data-language="json"]') !== null`);
  await sample('write');
  await check('Write代码使用编号高亮卡片', `document.querySelector('.tool-code-card .linenumber') !== null && document.querySelector('[data-language="rust"]') !== null`);
  await sample('long');
  await check('大输出初次只挂载500行', `document.querySelectorAll('.linenumber').length === 500 && document.querySelector('.tool-code-more').textContent.includes('700')`);
  await evaluate(`document.querySelector('.tool-code-copy').click()`);
  await until(`copiedCode === toolCodeTest.longOutput`);
  await check('大输出复制完整内容', `copiedCode.includes('line 1200')`);
  await evaluate(`document.querySelector('.tool-code-more').click()`);
  await until(`document.querySelectorAll('.linenumber').length === 1000`);
  await check('大输出可以继续展开', `document.querySelector('.tool-code-more').textContent.includes('200')`);
  await evaluate(`document.querySelector('.tool-code-more').click()`);
  await until(`document.querySelectorAll('.linenumber').length === 1200`);
  await check('所有行都可访问', `document.querySelector('.tool-code-more') === null`);
  await send('Emulation.setDeviceMetricsOverride', {width:360,height:640,deviceScaleFactor:1,mobile:false});
  await check('窄窗口内部滚动，不撑宽页面', `document.documentElement.scrollWidth <= 360 && document.querySelector('.tool-numbered-code').scrollWidth > document.querySelector('.tool-numbered-code').clientWidth`);
  await evaluate(`document.querySelector('.tool-numbered-code').scrollLeft=150`);
  await check('横向滚动时行号固定', `Math.abs(document.querySelector('.linenumber').getBoundingClientRect().left-document.querySelector('.tool-numbered-code').getBoundingClientRect().left)<2`);
  await evaluate(`toolCodeTest.theme('light')`);
  await check('浅色主题灰色表头', `getComputedStyle(document.querySelector('.tool-code-toolbar')).backgroundColor === 'rgb(233, 234, 237)'`);
  await evaluate(`toolCodeTest.language('en-US')`);
  await until(`document.querySelector('.tool-code-copy').getAttribute('aria-label') === 'Copy'`);
  await check('英文切换即时更新', `document.querySelector('.tool-code-title').textContent === 'Text'`);
  await sample('failed');
  await check('服务错误仍可见', `document.body.innerText.includes('Service unavailable') && document.querySelector('[data-status="error"]') !== null`);
  await sample('edit');
  await check('现有Edit差异样式保持', `document.querySelector('.edit-diff-card') !== null && document.querySelector('.review-line-number') !== null`);
  await send('Page.reload',{ignoreCache:true});
  await until(`Boolean(window.toolCodeTest && document.querySelector('[data-entry-index="20"] .linenumber'))`);
  await check('重新载入持久化内容仍正确渲染', `document.querySelectorAll('.agent-conversation-entry').length === 7`);
  if(exceptions.length) throw new Error(exceptions.join('\n'));
  console.log(`Tool result code: ${checks} checks passed`);
} finally {
  ws?.close(); chrome.kill(); vite.kill(); await Promise.all(exits);
  if (dirname(resolve(profile))===profileParent && basename(profile).startsWith('poem-tool-code-')) {
    try {rmSync(profile,{recursive:true,force:true,maxRetries:5,retryDelay:200});} catch { /* Chrome may still release profile. */ }
  }
}
