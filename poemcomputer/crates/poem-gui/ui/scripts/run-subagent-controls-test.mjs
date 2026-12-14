// Browser regression of the actual workspace component; native behavior has Rust integration tests.
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';

const port = 5207;
const debugPort = 9347;
const profileParent = resolve(tmpdir());
const profile = mkdtempSync(join(profileParent, 'poem-subagent-controls-'));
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
  await reachable(`http://localhost:${port}/subagent-controls-regression.html`);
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
  await send('Page.navigate', { url: `http://localhost:${port}/subagent-controls-regression.html` });
  await until(`Boolean(window.subagentTest && document.querySelector('textarea'))`);
  await evaluate(`window.button = text => [...document.querySelectorAll('button')].find(b => b.textContent.trim() === text || b.getAttribute('aria-label') === text);
    window.typeDraft = value => {const el = document.querySelector('textarea'); Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(el, value); el.dispatchEvent(new Event('input', {bubbles:true}));};
    window.enter = () => document.querySelector('textarea').dispatchEvent(new KeyboardEvent('keydown', {key:'Enter',bubbles:true,cancelable:true}));
    window.operationCalls = () => subagentTest.calls().filter(c => ['interrupt_agent_worker','resume_agent_worker','continue_agent_worker','stop_agent_worker'].includes(c.command)); true`);
  const render = async (status, background = true) => {
    await evaluate(`subagentTest.render(${JSON.stringify(status)}, ${background})`);
    await until(`document.querySelector('textarea') && document.body.innerText.includes('RETAINED_RESULT')`);
    await sleep(100);
  };
  await check('后台运行 Agent 显示暂停按钮', `Boolean(button('暂停此子 Agent'))`);
  await evaluate(`subagentTest.hold('interrupt_agent_worker'); button('暂停此子 Agent').click(); button('暂停此子 Agent').click()`);
  await until(`operationCalls().length === 1`);
  await check('双击暂停只调用一次且禁用停止', `operationCalls()[0].command === 'interrupt_agent_worker' && button('停止').disabled`);
  await evaluate(`subagentTest.settle()`);
  await until(`Boolean(button('恢复此子 Agent'))`);
  await check('暂停保留结果和续聊输入', `document.body.innerText.includes('RETAINED_RESULT') && !document.querySelector('textarea').disabled`);
  await evaluate(`typeDraft('暂停期间的新消息')`);
  await evaluate(`enter()`);
  await until(`operationCalls().some(c => c.command === 'continue_agent_worker') && !document.querySelector('textarea').value`);
  await check('暂停时发送仅排队，不隐式恢复', `subagentTest.state().status === 'waiting' && !operationCalls().some(c => c.command === 'resume_agent_worker')`);
  await evaluate(`button('恢复此子 Agent').click()`);
  await until(`Boolean(button('暂停此子 Agent'))`);
  await check('控制与发送均绑定当前父会话和子 Agent', `operationCalls().every(c => c.args.parentSessionId === 'parent-a' && c.args.workerId === 'reviewer')`);

  await render('completed');
  await check('完成后可以续聊，停止与暂停隐藏', `!document.querySelector('textarea').disabled && !button('暂停此子 Agent') && !button('停止')`);
  await evaluate(`typeDraft('完成后的下一轮')`);
  await evaluate(`enter()`);
  await until(`subagentTest.state().status === 'running' && Boolean(button('暂停此子 Agent'))`);
  await check('完成后续聊走生产续聊命令', `operationCalls().length === 1 && operationCalls()[0].command === 'continue_agent_worker'`);

  for (const status of ['waiting_for_message', 'waiting', 'interrupted']) {
    await render(status);
    await check(`${status} 可恢复、发送和停止`, `Boolean(button('恢复此子 Agent')) && Boolean(button('停止')) && !document.querySelector('textarea').disabled`);
  }
  for (const status of ['stopped', 'failed', 'cancelled', 'killed']) {
    await render(status);
    await check(`${status} 禁止续聊和恢复`, `document.querySelector('textarea').disabled && !button('恢复此子 Agent') && !button('暂停此子 Agent') && !button('停止')`);
  }
  await render('running', false);
  await check('前台 Agent 不显示不支持的暂停按钮', `!button('暂停此子 Agent') && Boolean(button('停止'))`);
  await render('waiting');
  await evaluate(`subagentTest.fail('resume_agent_worker', 'worker still stopping'); button('恢复此子 Agent').click()`);
  await until(`document.body.innerText.includes('worker still stopping') && !button('恢复此子 Agent').disabled`);
  await check('恢复失败显示原因且可重试', `subagentTest.state().status === 'waiting'`);
  await evaluate(`button('恢复此子 Agent').click()`);
  await until(`Boolean(button('暂停此子 Agent'))`);
  await check('重试恢复成功', `operationCalls().filter(c => c.command === 'resume_agent_worker').length === 2`);

  await render('running');
  await evaluate(`typeDraft('第一条')`);
  await evaluate(`subagentTest.hold('continue_agent_worker'); enter(); enter()`);
  await until(`operationCalls().length === 1`);
  await check('发送在途互斥暂停与停止', `button('暂停此子 Agent').disabled && button('停止').disabled`);
  await evaluate(`typeDraft('请求期间编辑的下一条'); subagentTest.settle()`);
  await until(`!button('暂停此子 Agent').disabled`);
  await check('发送完成不会覆盖新草稿', `document.querySelector('textarea').value === '请求期间编辑的下一条' && operationCalls().length === 1`);
  await evaluate(`typeDraft('失败时保留的草稿')`);
  await evaluate(`subagentTest.fail('continue_agent_worker', 'queue unavailable'); enter()`);
  await until(`document.body.innerText.includes('queue unavailable') && !button('暂停此子 Agent').disabled`);
  await check('发送失败保留草稿', `document.querySelector('textarea').value === '失败时保留的草稿'`);

  await render('running');
  await evaluate(`typeDraft('中'.repeat(10923))`);
  await evaluate(`enter()`);
  await until(`document.body.innerText.includes('消息超过 32 KiB')`);
  await check('UTF-8 超限不发送且保留草稿', `operationCalls().length === 0 && document.querySelector('textarea').value.length === 10923`);
  await check('无未捕获的前端异常', `${JSON.stringify(exceptions)}.length === 0`);
  console.log(`Subagent workspace: ${checks} checks passed`);
} finally {
  ws?.close();
  chrome.kill(); vite.kill();
  await Promise.all(exits);
  if (dirname(resolve(profile)) === profileParent && basename(profile).startsWith('poem-subagent-controls-')) {
    try { rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch { /* Chrome child may still release its profile. */ }
  }
}
