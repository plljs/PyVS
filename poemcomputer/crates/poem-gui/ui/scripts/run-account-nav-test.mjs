// 在真实 Chrome 里驱动账号面板的多级目录：vite dev server + Chrome DevTools 协议（只用 Node 自带的 WebSocket）。
// 用法：node scripts/run-account-nav-test.mjs
import { spawn } from 'node:child_process';
import { mkdtempSync, mkdirSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const CHROME = process.env.CHROME_PATH || 'C:/Program Files/Google/Chrome/Application/chrome.exe';
const PORT = 5198;
const DEBUG_PORT = 9334;
const shots = join(tmpdir(), 'poem-account-nav-shots');
mkdirSync(shots, { recursive: true });
const results = [];
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const check = (name, pass, detail = '') => { results.push(pass); console.log(`${pass ? 'PASS' : 'FAIL'}  ${name}${detail ? '  — ' + detail : ''}`); };

async function waitFor(url, tries = 80) {
  for (let i = 0; i < tries; i++) { try { const r = await fetch(url); if (r.ok) return; } catch {} await sleep(250); }
  throw new Error('timeout waiting for ' + url);
}

const vite = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--port', String(PORT), '--strictPort'], { cwd: process.cwd(), stdio: 'ignore' });
const profile = mkdtempSync(join(tmpdir(), 'poem-chrome-'));
const chrome = spawn(CHROME, ['--headless=new', `--remote-debugging-port=${DEBUG_PORT}`, `--user-data-dir=${profile}`, '--window-size=1100,900', '--no-first-run', '--disable-gpu', 'about:blank'], { stdio: 'ignore' });
const cleanup = () => { try { chrome.kill(); } catch {} try { vite.kill(); } catch {} };
process.on('exit', cleanup);

try {
  await waitFor(`http://localhost:${PORT}/account-nav-regression.html`);
  await waitFor(`http://localhost:${DEBUG_PORT}/json/version`);
  const targets = await (await fetch(`http://localhost:${DEBUG_PORT}/json`)).json();
  const page = targets.find(t => t.type === 'page');
  const ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise(resolve => ws.addEventListener('open', resolve));
  let id = 0; const pending = new Map(); const errors = [];
  ws.addEventListener('message', event => {
    const msg = JSON.parse(event.data);
    if (msg.id && pending.has(msg.id)) { pending.get(msg.id)(msg); pending.delete(msg.id); }
    if (msg.method === 'Runtime.exceptionThrown') errors.push(msg.params.exceptionDetails?.exception?.description || msg.params.exceptionDetails?.text);
  });
  const send = (method, params = {}) => new Promise(resolve => { const i = ++id; pending.set(i, resolve); ws.send(JSON.stringify({ id: i, method, params })); });
  const evaluate = async expression => {
    const r = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    if (r.result?.exceptionDetails) throw new Error(r.result.exceptionDetails.exception?.description || r.result.exceptionDetails.text);
    return r.result?.result?.value;
  };
  const shot = async name => {
    const r = await send('Page.captureScreenshot', { format: 'png' });
    writeFileSync(join(shots, name + '.png'), Buffer.from(r.result.data, 'base64'));
  };
  const text = () => evaluate('document.querySelector(".account-workspace-body")?.innerText || ""');
  const clickRow = label => evaluate(`(() => { const b = [...document.querySelectorAll('.account-nav-row')].find(x => x.innerText.includes(${JSON.stringify(label)})); if (!b) return false; b.click(); return true; })()`);
  const clickBack = () => evaluate(`(() => { const b = document.querySelector('.account-page-bar .account-back'); if (!b) return false; b.click(); return true; })()`);
  const pressEsc = () => send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 }).then(() => send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 }));

  await send('Runtime.enable'); await send('Page.enable');
  await send('Page.navigate', { url: `http://localhost:${PORT}/account-nav-regression.html` });
  await sleep(3000);

  let t = await text();
  check('首页：显示中文，而不是翻译键', t.includes('用户信息') && t.includes('账号安全') && !t.includes('mobile.account.'), t.slice(0, 60).replace(/\n/g, ' | '));
  check('首页：不再一次性铺开表单（没有旧密码等字段）', !t.includes('旧密码') && !t.includes('新密码') && t.includes('退出登录'), t.replace(/\n/g, ' | ').slice(0, 120));
  check('首页：没有任何输入框', (await evaluate('document.querySelectorAll(".account-workspace-body input").length')) === 0);
  await shot('1-home');

  await clickRow('账号安全'); await sleep(300);
  t = await text();
  check('账号安全：列出 邮箱 / 修改密码 / 两步验证', t.includes('邮箱') && t.includes('修改密码') && t.includes('两步验证'));
  check('账号安全：没有展开任何表单', (await evaluate('document.querySelectorAll(".account-workspace-body input").length')) === 0);
  await shot('2-security');

  await clickRow('修改密码'); await sleep(300);
  check('修改密码：显示三个密码输入框', (await evaluate('document.querySelectorAll(".account-workspace-body input[type=password]").length')) === 3);
  await evaluate(`(() => { const i = document.querySelector('.account-workspace-body input[type=password]'); const set = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value').set; set.call(i, 'secret-old'); i.dispatchEvent(new Event('input', { bubbles: true })); })()`);
  await shot('3-password');

  await pressEsc(); await sleep(300);
  t = await text();
  check('Esc：从子页回到上一级（账号安全），不会直接关掉窗口', t.includes('邮箱') && (await evaluate('window.dialogClosed')) === 0);
  await clickRow('修改密码'); await sleep(300);
  check('再进修改密码：之前输入的旧密码已被清掉', (await evaluate('document.querySelector(".account-workspace-body input[type=password]").value')) === '');

  await clickBack(); await sleep(300);
  await clickBack(); await sleep(300);
  t = await text();
  check('点两次返回回到首页', t.includes('用户信息') && t.includes('退出登录'));
  await clickRow('用户信息'); await sleep(300);
  t = await text();
  check('用户信息：昵称 / 手机号表单', t.includes('昵称') && t.includes('手机'));
  await shot('4-profile');
  await clickBack(); await sleep(200);
  await clickRow('登录设备'); await sleep(300);
  t = await text();
  check('登录设备：显示本机', t.includes('WIN-PC'));
  await shot('5-devices');
  await pressEsc(); await sleep(200);
  await pressEsc(); await sleep(300);
  check('首页再按 Esc：交给外层，关闭窗口', (await evaluate('window.dialogClosed')) >= 1);

  check('没有未捕获的页面异常', errors.length === 0, errors.join(' | ').slice(0, 200));
  console.log('screenshots:', shots);
} catch (error) {
  console.log('FAIL  script error —', error.message);
  results.push(false);
} finally {
  cleanup();
}
process.exit(results.every(Boolean) ? 0 : 1);
