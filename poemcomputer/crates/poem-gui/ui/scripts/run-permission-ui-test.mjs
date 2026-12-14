// 在真实 Chrome 里驱动权限页：vite dev server + Chrome DevTools 协议（只用 Node 自带的 WebSocket，不装依赖）。
// 用法：node scripts/run-permission-ui-test.mjs
import { spawn } from 'node:child_process';
import { mkdtempSync, mkdirSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const CHROME = process.env.CHROME_PATH || 'C:/Program Files/Google/Chrome/Application/chrome.exe';
const PORT = 5199;
const DEBUG_PORT = 9333;
const results = [];
const shots = join(tmpdir(), 'poem-ui-shots');
mkdirSync(shots, { recursive: true });

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const check = (name, pass, detail = '') => { results.push({ name, pass, detail }); console.log(`${pass ? 'PASS' : 'FAIL'}  ${name}${detail ? '  — ' + detail : ''}`); };

async function waitFor(url, tries = 80) {
  for (let i = 0; i < tries; i++) { try { const r = await fetch(url); if (r.ok) return; } catch {} await sleep(250); }
  throw new Error('timeout waiting for ' + url);
}

const vite = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--port', String(PORT), '--strictPort'], { cwd: process.cwd(), stdio: ['ignore', 'pipe', 'pipe'] });
let viteLog = '';
vite.stdout.on('data', d => { viteLog += d; }); vite.stderr.on('data', d => { viteLog += d; });
const profile = mkdtempSync(join(tmpdir(), 'poem-chrome-'));
const chrome = spawn(CHROME, ['--headless=new', `--remote-debugging-port=${DEBUG_PORT}`, `--user-data-dir=${profile}`, '--window-size=1100,1400', '--no-first-run', '--disable-gpu', 'about:blank'], { stdio: 'ignore' });
const cleanup = () => { try { chrome.kill(); } catch {} try { vite.kill(); } catch {} };
process.on('exit', cleanup);

try {
  await waitFor(`http://localhost:${PORT}/permission-ui-regression.html`);
  await waitFor(`http://localhost:${DEBUG_PORT}/json/version`);
  const targets = await (await fetch(`http://localhost:${DEBUG_PORT}/json`)).json();
  const page = targets.find(t => t.type === 'page');
  const ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise(resolve => ws.addEventListener('open', resolve));
  let id = 0; const pending = new Map(); const consoleErrors = [];
  ws.addEventListener('message', event => {
    const msg = JSON.parse(event.data);
    if (msg.id && pending.has(msg.id)) { pending.get(msg.id)(msg); pending.delete(msg.id); }
    if (msg.method === 'Runtime.exceptionThrown') consoleErrors.push(msg.params.exceptionDetails?.exception?.description || msg.params.exceptionDetails?.text);
    if (msg.method === 'Runtime.consoleAPICalled' && msg.params.type === 'error') consoleErrors.push(msg.params.args.map(a => a.value ?? a.description).join(' '));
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
  // 在页面里做“找元素+点击/输入”的小工具
  await send('Runtime.enable'); await send('Page.enable');
  await send('Page.navigate', { url: `http://localhost:${PORT}/permission-ui-regression.html` });
  await sleep(2500);
  await evaluate(`window.$ = (sel, root = document) => root.querySelector(sel);
    window.$$ = (sel, root = document) => [...root.querySelectorAll(sel)];
    window.byText = (text, tag = 'button', root = document) => [...root.querySelectorAll(tag)].find(el => el.textContent.trim().includes(text));
    window.click = el => { if (!el) throw new Error('element not found'); el.click(); };
    window.type = (el, value) => { const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype; Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, value); el.dispatchEvent(new Event('input', { bubbles: true })); };
    window.wait = ms => new Promise(r => setTimeout(r, ms));
    window.key = (k, target = document) => target.dispatchEvent(new KeyboardEvent('keydown', { key: k, bubbles: true, cancelable: true }));
    true`);

  // ---------- 1. 页面外观 ----------
  const text = await evaluate('document.body.innerText');
  check('页面只有预设区、超时、终端规则', text.includes('请求批准') && text.includes('终端命令规则'), '');
  check('页面没有长说明文字', !text.includes('保存后重新评估待批准请求') && !text.includes('权限工作区'), '');
  check('页面上没有"工具权限"区块', !(await evaluate(`document.querySelector('#test-root').innerText.includes('工具权限')`)));
  const cards = await evaluate(`$$('[aria-label^="编辑 "]').length`);
  check('三张内置预设卡片都有"编辑"', cards === 3, `cards=${cards}`);
  const builtinDelete = await evaluate(`$$('[aria-label^="删除预设 "]').length`);
  check('内置预设没有删除按钮', builtinDelete === 0, `delete buttons=${builtinDelete}`);
  await shot('01-settings-page');

  // ---------- 2. 切换预设 ----------
  await evaluate(`uiTest.reset(); click($$('button[aria-pressed]').find(b => b.textContent.includes('帮我批准')))`);
  await sleep(500);
  check('点击卡片会写入个人默认(set_permission_preset)', (await evaluate(`uiTest.calls().some(c => c.command === 'set_permission_preset' && c.args.preset === 'risk_only')`)));
  check('切换预设带上当前工作区(仅用于清理本地旧档位)', await evaluate(`uiTest.calls().filter(c => c.command === 'set_permission_preset').every(c => typeof c.args.workingDirectory === 'string')`));

  // ---------- 3. 复制 / 重命名 / 删除 ----------
  await evaluate(`uiTest.reset(); click($('[aria-label^="复制为新预设 "]'))`);
  await sleep(500);
  let st = await evaluate('uiTest.state()');
  check('复制后立即保存，多出一个自定义预设', st.presets.length === 4 && st.presets[3].builtin === false, `presets=${st.presets.length}`);
  const copyId = st.presets[3].id;
  await evaluate(`click($('[aria-label^="重命名 "][aria-label$="副本"]'))`);
  await sleep(200);
  await evaluate(`type($('input[aria-label="预设名称"]'), '我的预设'); $('input[aria-label="预设名称"]').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))`);
  await sleep(500);
  st = await evaluate('uiTest.state()');
  check('重命名后保存新名称', st.presets.find(p => p.id === copyId)?.name === '我的预设', JSON.stringify(st.presets.find(p => p.id === copyId)));
  await shot('02-after-rename');
  await evaluate(`uiTest.reset(); click($('[aria-label="删除预设 我的预设"]'))`);
  await sleep(500);
  st = await evaluate('uiTest.state()');
  check('删除前弹出确认', (await evaluate('uiTest.prompts().length')) === 1);
  check('确认后删除', st.presets.length === 3, `presets=${st.presets.length}`);

  // ---------- 4. 新增 ----------
  await evaluate(`uiTest.reset(); click($('[aria-label="添加预设"]'))`);
  await sleep(500);
  st = await evaluate('uiTest.state()');
  check('新增立即保存并进入重命名输入框', st.presets.length === 4 && (await evaluate(`!!$('input[aria-label="预设名称"]')`)), '');
  await evaluate(`$('input[aria-label="预设名称"]').dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))`);
  await sleep(200);

  // ---------- 5. 预设详情页（全屏）与嵌套 ----------
  await evaluate(`click($('[aria-label^="编辑 新预设"]') || $('[aria-label^="编辑 "]'))`);
  await sleep(500);
  const dialog = await evaluate(`(() => { const d = $('[role="dialog"]'); if (!d) return null; const r = d.getBoundingClientRect(); return { w: r.width, h: r.height, vw: innerWidth, vh: innerHeight, z: getComputedStyle(d).zIndex, pos: getComputedStyle(d).position }; })()`);
  check('详情页是全屏弹窗', !!dialog && dialog.w >= dialog.vw - 1 && dialog.h >= dialog.vh - 1 && dialog.pos === 'fixed', JSON.stringify(dialog));
  const detailText = await evaluate(`$('[role="dialog"]').innerText`);
  check('详情页有"工具权限"入口，没有"终端命令规则"', detailText.includes('工具权限') && !detailText.includes('终端命令规则'), '');
  await shot('03-preset-detail');
  await evaluate(`click($$('button', $('[role="dialog"]')).filter(b => b.textContent.trim() === '编辑').pop())`);
  await sleep(800);
  check('工具权限在第二层全屏弹窗里', (await evaluate(`$$('[role="dialog"]').length`)) === 2);
  await shot('04-tool-permissions');
  await evaluate(`key('Escape')`);
  await sleep(300);
  check('Esc 只关最上面一层', (await evaluate(`$$('[role="dialog"]').length`)) === 1);
  await evaluate(`key('Escape')`);
  await sleep(300);
  check('再按 Esc 关闭详情页', (await evaluate(`$$('[role="dialog"]').length`)) === 0);

  // ---------- 6. ? 气泡 ----------
  await evaluate(`click($('button[aria-label="说明"]'))`);
  await sleep(200);
  check('点击 ? 展开说明', (await evaluate(`!!$('[role="note"]')`)));
  await evaluate(`key('Escape')`);
  await sleep(200);
  check('Esc 收起说明', !(await evaluate(`!!$('[role="note"]')`)));

  // ---------- 7. 终端命令规则按项目 ----------
  const projectsText = await evaluate(`byText('终端命令规则', 'section')?.innerText || ''`);
  check('终端命令规则区块列出项目路径', projectsText.includes('proj-a') && projectsText.includes('proj-b'), '');
  check('当前项目带"当前"标记', projectsText.includes('当前'), '');
  const missing = await evaluate(`(() => { const b = $$('button').find(x => x.textContent.includes('gone')); return b ? { disabled: b.disabled } : null; })()`);
  check('不存在的路径显示但不可点', !!missing && missing.disabled === true, JSON.stringify(missing));
  await shot('05-projects');
  await evaluate(`uiTest.reset(); click($$('button').find(x => x.textContent.includes('proj-b')))`);
  await sleep(600);
  await evaluate(`click(byText('添加示例'))`);
  await sleep(200);
  await evaluate(`click($$('button', $('[role="dialog"]')).find(b => b.textContent.trim() === '保存'))`);
  await sleep(600);
  st = await evaluate('uiTest.state()');
  check('规则只写入所选项目(proj-b)', st.projectRules['D:/proj-b'].length === 7 && st.projectRules['D:/proj-a'].length === 0, `a=${st.projectRules['D:/proj-a'].length} b=${st.projectRules['D:/proj-b'].length}`);
  check('保存终端规则不碰个人默认的工具规则', st.globalToolRules.length === 0);
  await shot('06-project-rules');
  await evaluate(`click($('[aria-label="关闭"]'))`);
  await sleep(400);
  const countText = await evaluate(`byText('终端命令规则', 'section')?.innerText || ''`);
  check('关闭后列表里 proj-b 显示 7 条规则', countText.includes('7 条规则'), countText.replace(/\s+/g, ' ').slice(0, 120));

  // ---------- 8. 添加项目路径 ----------
  await evaluate(`click($('[aria-label="添加项目路径"]'))`);
  await sleep(200);
  await evaluate(`type($('input[aria-label="添加项目路径"]'), 'D:/nope'); $('input[aria-label="添加项目路径"]').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))`);
  await sleep(500);
  check('不存在的路径被拒绝，没有进入编辑页', (await evaluate(`$$('[role="dialog"]').length`)) === 0);
  await evaluate(`type($('input[aria-label="添加项目路径"]'), 'D:/proj-new'); $('input[aria-label="添加项目路径"]').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))`);
  await sleep(700);
  check('存在的路径直接进入该项目的编辑页', (await evaluate(`$$('[role="dialog"]').length`)) === 1 && (await evaluate(`$('[role="dialog"]').innerText.includes('proj-new')`)));
  await evaluate(`key('Escape')`);
  await sleep(300);

  // ---------- 9. 逐项目信任 / 取消信任 ----------
  await evaluate(`uiTest.reset()`);
  const btn = (label, path) => `document.querySelector('button[aria-label="${label} ${path}"]')`;
  const trustCalls = () => evaluate(`uiTest.calls().filter(c => c.command === 'trust_project' || c.command === 'untrust_project').map(c => c.command + ':' + c.args.project)`);
  const statusOf = path => evaluate(`(() => { const b = ${btn('取消信任', path)} || ${btn('信任此项目', path)}; return b ? b.parentElement.querySelector('[data-testid=trust-status]').innerText : null; })()`);
  check('每个存在的项目都有信任状态行', (await statusOf('D:/proj-a')) !== null && (await statusOf('D:/proj-b')) !== null);
  check('不存在的项目没有信任按钮', (await evaluate(`!${btn('信任此项目', 'D:/gone')} && !${btn('取消信任', 'D:/gone')}`)));
  const bBefore = await statusOf('D:/proj-b');
  check('proj-b 已信任：显示"已信任"和"取消信任"', /已信任/.test(bBefore || '') && (await evaluate(`!!${btn('取消信任', 'D:/proj-b')}`)), bBefore);
  const aTrustedBefore = await evaluate(`!!${btn('取消信任', 'D:/proj-a')}`);

  // 信任 proj-a：只调用一次、只针对 proj-a
  if (!aTrustedBefore) {
    await evaluate(`click(${btn('信任此项目', 'D:/proj-a')})`);
    await sleep(600);
    check('信任只作用于被点击的项目', JSON.stringify(await trustCalls()) === JSON.stringify(['trust_project:D:/proj-a']), JSON.stringify(await trustCalls()));
    check('信任前先二次确认', (await evaluate('uiTest.prompts().length')) === 1);
    check('信任 proj-a 后 proj-b 状态不变', (await statusOf('D:/proj-b')) === bBefore);
  }
  check('proj-a 现在显示"取消信任"', await evaluate(`!!${btn('取消信任', 'D:/proj-a')}`));

  // 取消信任 proj-a：只影响 proj-a，proj-b 仍是已信任
  await evaluate(`uiTest.reset()`);
  await evaluate(`click(${btn('取消信任', 'D:/proj-a')})`);
  await sleep(600);
  check('取消信任只调用一次 untrust_project 且只针对 proj-a', JSON.stringify(await trustCalls()) === JSON.stringify(['untrust_project:D:/proj-a']), JSON.stringify(await trustCalls()));
  check('取消信任前先二次确认，并说明只影响这一个项目', (await evaluate('uiTest.prompts().length')) === 1 && (await evaluate(`uiTest.prompts()[0].includes('只影响这一个项目')`)));
  check('proj-a 变为未信任，出现"信任此项目"', await evaluate(`!!${btn('信任此项目', 'D:/proj-a')} && !${btn('取消信任', 'D:/proj-a')}`));
  check('取消 proj-a 后 proj-b 仍然已信任', (await statusOf('D:/proj-b')) === bBefore && (await evaluate(`!!${btn('取消信任', 'D:/proj-b')}`)));
  await shot('07-trust-per-project');

  // 取消后可以再次信任
  await evaluate(`uiTest.reset()`);
  await evaluate(`click(${btn('信任此项目', 'D:/proj-a')})`);
  await sleep(600);
  check('取消后可以重新信任', await evaluate(`!!${btn('取消信任', 'D:/proj-a')}`));

  check('页面没有未捕获的前端错误', consoleErrors.filter(e => !/favicon|Failed to load resource/.test(e || '')).length === 0, consoleErrors.slice(0, 3).join(' | '));
  ws.close();
} catch (error) {
  check('测试流程没有异常中断', false, String(error.message || error));
} finally {
  cleanup();
}
const failed = results.filter(r => !r.pass);
console.log(`\n${results.length - failed.length}/${results.length} passed. 截图目录: ${shots}`);
if (failed.length) { console.log('FAILED:\n' + failed.map(f => '  - ' + f.name + (f.detail ? ' (' + f.detail + ')' : '')).join('\n')); console.log('\nvite 日志末尾:\n' + viteLog.split('\n').slice(-8).join('\n')); }
process.exit(failed.length ? 1 : 0);
