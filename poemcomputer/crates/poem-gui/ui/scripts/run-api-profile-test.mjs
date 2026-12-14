// Real composer + real config store, with local Tauri commands stubbed.
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const profile = mkdtempSync(join(tmpdir(), 'poem-profile-test-'));
const chrome = spawn(process.env.CHROME_PATH || 'C:/Program Files/Google/Chrome/Application/chrome.exe', ['--headless=new', '--remote-debugging-port=9366', `--user-data-dir=${profile}`, '--no-first-run', '--disable-gpu', 'about:blank'], { stdio: 'ignore', windowsHide: true });
const vite = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--port', '5226', '--strictPort'], { stdio: 'ignore', windowsHide: true });
const exits = [chrome, vite].map(child => new Promise(resolve => child.once('exit', resolve)));
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
let ws, checks = 0;
async function reachable(url) { for (let i = 0; i < 100; i++) { try { if ((await fetch(url)).ok) return; } catch {} await sleep(100); } throw Error(`Startup timeout: ${url}`); }
try {
  await Promise.all([reachable('http://localhost:5226/api-profile-regression.html'), reachable('http://localhost:9366/json/version')]);
  const pages = await (await fetch('http://localhost:9366/json')).json();
  ws = new WebSocket(pages.find(page => page.type === 'page').webSocketDebuggerUrl);
  await new Promise((resolve, reject) => { ws.addEventListener('open', resolve); ws.addEventListener('error', reject); });
  let sequence = 0;
  const pending = new Map(), exceptions = [];
  ws.addEventListener('message', ({ data }) => {
    const message = JSON.parse(data);
    if (pending.has(message.id)) { pending.get(message.id)(message); pending.delete(message.id); }
    if (message.method === 'Runtime.exceptionThrown') exceptions.push(message.params.exceptionDetails?.exception?.description || message.params.exceptionDetails?.text);
  });
  const send = (method, params = {}) => new Promise((resolve, reject) => {
    const id = ++sequence;
    const timer = setTimeout(() => { pending.delete(id); reject(Error(`CDP timeout: ${method}`)); }, 15000);
    pending.set(id, result => { clearTimeout(timer); resolve(result); });
    ws.send(JSON.stringify({ id, method, params }));
  });
  const evaluate = async expression => { const result = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }); if (result.error || result.result?.exceptionDetails) throw Error(JSON.stringify(result.error || result.result.exceptionDetails)); return result.result.result?.value; };
  const until = async expression => { for (let i = 0; i < 100; i++) { if (await evaluate(expression)) return; await sleep(80); } throw Error(`Condition timeout: ${expression}\n${await evaluate('document.body.innerText')}`); };
  const check = async (name, expression) => { if (!await evaluate(expression)) throw Error(`FAIL ${name}`); checks++; console.log(`PASS ${name}`); };
  const choose = async name => {
    await evaluate(`document.querySelector('.api-model-picker button').click()`);
    await until(`!!document.querySelector('[role=option]')`);
    await evaluate(`Array.from(document.querySelectorAll('[role=option]')).find(item=>item.textContent.includes(${JSON.stringify(name)})).click()`);
  };
  const type = async value => evaluate(`(()=>{const input=document.querySelector('textarea');Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype,'value').set.call(input,${JSON.stringify(value)});input.dispatchEvent(new Event('input',{bubbles:true}));})()`);
  const sendButton = `document.querySelector('.composer-submit-label').closest('button')`;
  await send('Runtime.enable'); await send('Page.enable');
  await send('Page.navigate', { url: 'http://localhost:5226/api-profile-regression.html' });
  await until('window.profileTest?.ready()');
  await type('profile regression draft');
  await check('multiple saved profiles do not arbitrarily activate one', `!profileTest.config().api_key && !profileTest.calls.some(item=>item.command==='activate_api_profile')`);
  await check('missing runtime key disables send', `${sendButton}?.disabled===true`);
  await evaluate('profileTest.hold()');
  await choose('Alpha fixture');
  await until('profileTest.held()');
  await check('switch blocks sending and both pickers until activation finishes', `${sendButton}.disabled && [...document.querySelectorAll('.api-model-picker > button')].every(button=>button.disabled)`);
  await evaluate(`document.querySelector('textarea').dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',code:'Enter',bubbles:true}))`);
  await check('Enter cannot submit with old credentials while switching', `profileTest.sent.length===0 && document.querySelector('textarea').value==='profile regression draft'`);
  await evaluate('profileTest.release()');
  await until(`profileTest.config().api_key==='fixture-alpha' && !document.querySelector('.api-model-picker > button').disabled`);
  await check('selection activates credentials endpoint and configured default model together', `profileTest.config().base_url==='https://alpha.invalid/v1' && profileTest.config().model==='alpha-default' && profileTest.config().max_tokens===1234 && profileTest.config().timeout_ms===19000`);
  await check('activation captures workspace and overrides its stale layered model', `profileTest.calls.find(item=>item.command==='activate_api_profile').workingDirectory==='D:/alpha' && profileTest.calls.find(item=>item.command==='activate_api_profile').scope==='workspace' && profileTest.state().workspaces['D:/alpha'].model==='alpha-default'`);
  await check('reload occurs after activation before send is enabled', `profileTest.calls.at(-1).command==='get_settings_config' && !${sendButton}.disabled && !document.querySelector('textarea').placeholder.includes('配置API')`);
  await evaluate(`${sendButton}.click()`);
  await until('profileTest.sent.length===1');
  await check('message uses explicitly selected profile and default model', `profileTest.sent[0][0]==='profile regression draft' && profileTest.sent[0][1]==='alpha' && profileTest.sent[0][2]==='alpha-default'`);

  await choose('Mirror fixture');
  await until(`profileTest.config().api_key==='fixture-mirror' && !document.querySelector('.api-model-picker > button').disabled`);
  await check('profiles sharing protocol and model still switch their endpoint and key', `profileTest.config().base_url==='https://mirror.invalid/v1' && profileTest.config().provider==='openai' && profileTest.config().model==='alpha-default'`);
  await evaluate('profileTest.remount()');
  await until(`document.querySelector('.api-model-picker > button')?.textContent.includes('Mirror')`);
  await type('after reload');
  await check('reopening composer restores the actual profile and keeps send usable', `!${sendButton}.disabled && profileTest.config().api_key==='fixture-mirror'`);
  await choose('Alpha fixture');
  await until(`profileTest.config().api_key==='fixture-alpha' && !document.querySelector('.api-model-picker > button').disabled`);

  await type('retain this draft');
  await evaluate('profileTest.draft();profileTest.failActivation()');
  await choose('Beta fixture');
  await until(`!document.querySelector('.api-model-picker > button').disabled`);
  await check('failed activation keeps previous selection credentials and input and shows error', `document.querySelector('.api-model-picker > button').textContent.includes('Alpha') && profileTest.config().api_key==='fixture-alpha' && document.querySelector('textarea').value==='retain this draft' && profileTest.state().toasts.some(item=>item.type==='error' && item.message.includes('fixture activation failed'))`);
  await choose('Beta fixture');
  await until(`profileTest.config().api_key==='fixture-beta' && !document.querySelector('.api-model-picker > button').disabled`);
  await check('retry applies new complete profile and clears obsolete API draft only', `profileTest.config().provider==='anthropic' && profileTest.config().base_url==='https://beta.invalid' && profileTest.config().model==='beta-default' && profileTest.config().theme==='light' && profileTest.state().dirty`);

  await evaluate('profileTest.failReload()');
  await choose('Alpha fixture');
  await until(`!document.querySelector('.api-model-picker > button').disabled`);
  await check('failed reload is not reported as a successful selection', `document.querySelector('.api-model-picker > button').textContent.includes('Beta') && profileTest.state().toasts.some(item=>item.type==='error' && item.message.includes('fixture reload failed'))`);
  await choose('Alpha fixture');
  await until(`profileTest.config().api_key==='fixture-alpha' && !document.querySelector('.api-model-picker > button').disabled`);

  await evaluate('profileTest.hold()');
  await choose('Beta fixture');
  await until('profileTest.held()');
  await evaluate('profileTest.switchWorkspace()');
  await evaluate('profileTest.release()');
  await until(`!document.querySelector('.api-model-picker > button').disabled`);
  await check('pending activation cannot publish its stale config into another workspace', `profileTest.state().workspace==='D:/beta' && profileTest.config().api_key==='fixture-alpha' && profileTest.calls.filter(item=>item.command==='activate_api_profile').every(item=>item.workingDirectory==='D:/alpha') && !profileTest.state().workspaces['D:/beta']`);
  await evaluate('profileTest.resetSingle()');
  await until(`profileTest.config().api_key==='fixture-alpha' && !document.querySelector('.api-model-picker > button').disabled`);
  await check('single saved profile still auto-activates and reloads after remount', `profileTest.calls.filter(item=>item.command==='activate_api_profile').at(-1).workingDirectory==='D:/single' && profileTest.config().model==='alpha-default'`);
  if (exceptions.length) throw Error(exceptions.join('\n'));
  console.log(`API profiles: ${checks} checks passed`);
} finally {
  ws?.close(); chrome.kill(); vite.kill();
  await Promise.all(exits);
  try { rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch {}
}
