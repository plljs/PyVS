// Browser regression of the actual Edit renderer and persisted tool result shapes.
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';

const port = 5211;
const debugPort = 9351;
const profileParent = resolve(tmpdir());
const profile = mkdtempSync(join(profileParent, 'poem-edit-diff-'));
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
  await reachable(`http://localhost:${port}/edit-diff-regression.html`);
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
  await send('Emulation.setDeviceMetricsOverride', {width: 900, height: 600, deviceScaleFactor: 1, mobile: false});
  await send('Page.navigate', { url: `http://localhost:${port}/edit-diff-regression.html` });
  await until(`Boolean(window.editTest && document.querySelector('.edit-diff-card'))`);
  await check('数据回归通过：行号、上下文、替换、删除、MultiEdit、历史包装、旧字段、无数据', `editTest.assertions.length === 9`);
  await check('默认显示编辑卡片和精确增删数', `document.querySelector('.edit-diff-heading').textContent === '已编辑的文件' && document.querySelector('.edit-diff-counts').textContent === '+48-0'`);
  await check('文件名简洁且完整路径保留在提示中', `document.querySelector('.edit-diff-filename').textContent === 'agent_runtime.rs' && document.querySelector('.edit-diff-filename').title.includes('Users/plone')`);
  await check('正文不重复输入参数和原始字段', `!document.body.innerText.includes('输入参数') && !document.body.innerText.includes('oldString') && !document.body.innerText.includes('执行结果')`);
  await until(`document.querySelector('.edit-diff-scroll .token.keyword') !== null`);
  await check('真实行号和代码语法高亮', `document.querySelector('[data-new-line="5271"]').innerText.includes('fn agent_model_selection') && document.querySelector('[data-new-line="5271"] .token.keyword').textContent === 'fn'`);
  await check('圆角与灰色表头', `getComputedStyle(document.querySelector('.edit-diff-panel')).borderRadius === '14px' && getComputedStyle(document.querySelector('.edit-diff-toolbar')).backgroundColor === 'rgb(38, 40, 44)'`);
  await check('绿色新增行和行号槽', `getComputedStyle(document.querySelector('.review-diff-add')).backgroundColor === 'rgb(30, 51, 37)' && getComputedStyle(document.querySelector('.review-diff-add .review-line-number')).color === 'rgb(63, 198, 117)'`);
  await check('代码在卡片内部纵向横向滚动', `(() => {const el=document.querySelector('.edit-diff-scroll'); return el.clientHeight <= 280 && el.scrollHeight > el.clientHeight && getComputedStyle(el).overflowX === 'auto';})()`);
  const screenshot = await send('Page.captureScreenshot', {format:'png'});
  const screenshotPath = join(tmpdir(), 'poem-edit-diff-ui.png');
  writeFileSync(screenshotPath, Buffer.from(screenshot.result.data, 'base64'));
  console.log(`SCREENSHOT ${screenshotPath}`);
  await evaluate(`document.querySelector('.edit-diff-copy').click()`);
  await until(`Boolean(window.copiedDiff)`);
  await check('复制差异包含路径与代码，按钮反馈成功', `copiedDiff.includes('+++ C:/Users/plone') && copiedDiff.includes('+fn agent_model_selection') && document.querySelector('.edit-diff-copy').title === '已复制到剪贴板'`);
  await evaluate(`document.querySelector('.edit-diff-heading').click()`);
  await until(`!document.querySelector('.edit-diff-panel')`);
  await check('可以折叠', `document.querySelector('.edit-diff-heading').getAttribute('aria-expanded') === 'false'`);
  await evaluate(`editTest.expand()`);
  await until(`Boolean(document.querySelector('.edit-diff-panel'))`);
  await check('全局展开信号恢复卡片', `document.querySelector('.edit-diff-heading').getAttribute('aria-expanded') === 'true'`);
  const sample = async (name, status='complete') => { await evaluate(`editTest.sample(${JSON.stringify(name)}, ${JSON.stringify(status)})`); await sleep(150); };
  await sample('replacement');
  await check('替换显示红色删除和绿色新增', `document.querySelector('.edit-diff-counts').textContent === '+2-1' && document.querySelector('.review-diff-remove').textContent.includes('beta') && document.querySelector('.review-diff-add').textContent.includes('BETTER')`);
  await sample('deletion');
  await check('删除内容为空时仍展示删除行', `Boolean(document.querySelector('.review-diff-remove')) && document.querySelector('.edit-diff-counts').textContent.includes('-1')`);
  await sample('multi');
  await check('MultiEdit 显示最终差异且保留工具名', `document.querySelector('.edit-diff-card').dataset.toolName === 'MultiEdit' && document.querySelector('.review-diff-add').textContent.includes('final')`);
  await sample('hunks');
  await until(`document.querySelector('[data-new-line="9000"] .token.keyword') !== null`);
  await check('缺少完整文件的历史 hunk 高亮与真实行号一致', `document.querySelectorAll('.edit-diff-scroll .review-code').length === 2 && document.querySelector('[data-new-line="9000"]').textContent.includes('let next')`);
  await sample('large');
  await until(`document.querySelector('[data-new-line=\"9000\"] .token.keyword') !== null`);
  await check('大文件尾部代码保留高亮', `document.querySelector('[data-new-line=\"9000\"] .token.keyword').textContent === 'let'`);
  await sample('excerpt');
  await check('缺少行号的历史片段不伪造行号', `[...document.querySelectorAll('.review-line-number')].every(el => !el.textContent)`);
  await evaluate(`editTest.light()`);
  await check('浅色主题使用浅灰配色', `getComputedStyle(document.querySelector('.edit-diff-toolbar')).backgroundColor === 'rgb(233, 234, 237)' && getComputedStyle(document.querySelector('.review-diff-add')).backgroundColor === 'rgb(226, 241, 229)'`);
  await send('Emulation.setDeviceMetricsOverride', {width: 360, height: 640, deviceScaleFactor: 1, mobile: false});
  await sample('insertion');
  await check('窄页面保持卡片宽度和内部滚动', `document.documentElement.scrollWidth <= 360 && document.querySelector('.edit-diff-panel').getBoundingClientRect().right <= 360 && document.querySelector('.edit-diff-scroll').scrollWidth > document.querySelector('.edit-diff-scroll').clientWidth`);
  await sample('failure', 'error');
  await check('失败保留错误，不显示成功差异卡片', `!document.querySelector('.edit-diff-card') && document.body.innerText.includes('permission denied') && document.querySelector('[data-status="error"]') !== null`);
  await sample('insertion', 'running');
  await check('运行中不冒充已编辑完成', `!document.querySelector('.edit-diff-card') && document.querySelector('[data-status="running"]') !== null`);
  await sample('malformed');
  await check('不可重建的结果保留通用工具视图', `!document.querySelector('.edit-diff-card') && document.querySelector('.process-tool-row') !== null`);
  await send('Page.reload', {ignoreCache: true});
  await until(`Boolean(window.editTest && document.querySelector('.edit-diff-card'))`);
  await check('重新载入历史结果仍显示差异卡片', `document.querySelector('.edit-diff-counts').textContent === '+48-0'`);
  if (exceptions.length) throw new Error(exceptions.join('\n'));
  console.log(`Edit diff: ${checks} checks passed`);
} finally {
  ws?.close();
  chrome.kill(); vite.kill();
  await Promise.all(exits);
  if (dirname(resolve(profile)) === profileParent && basename(profile).startsWith('poem-edit-diff-')) {
    try { rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch { /* Chrome may still release its profile. */ }
  }
}