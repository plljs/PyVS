// Browser regression of tool batches, commentary boundaries and current activity.
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';

const port = 5213;
const debugPort = 9353;
const profileParent = resolve(tmpdir());
const profile = mkdtempSync(join(profileParent, 'poem-tool-group-'));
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
  await reachable(`http://localhost:${port}/tool-group-regression.html`);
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
  await send('Emulation.setDeviceMetricsOverride',{width:900,height:700,deviceScaleFactor:1,mobile:false});
  await send('Page.navigate',{url:`http://localhost:${port}/tool-group-regression.html`});
  await until(`Boolean(window.groupFixture && document.querySelector('.process-tool-group'))`);
  await check('仅文字分段、数量不限、空白、顺序和不修改原数据',`groupFixture.assertions.length===12`);
  await check('解释文字将9个工具分为5、2、2项',`[...document.querySelectorAll('.process-tool-group-heading')].every((el,index)=>el.textContent.includes([5,2,2][index]+' 项')) && document.querySelectorAll('.process-tool-group').length===3`);
  await check('早期分组默认折叠，仅最近分组展开',`[...document.querySelectorAll('.process-tool-group-heading')].map(el=>el.getAttribute('aria-expanded')).join(',')==='false,false,true'`);
  await check('解释文字始终保留在分组之间',`(()=>{const children=[...document.querySelector('.process-activity-list').children];return children.length===6 && children[0].textContent.includes('我会先检查') && children[2].textContent.includes('检查步骤 1') && children[4].textContent.includes('检查步骤 3') && !document.querySelector('.process-tool-group .thinking-text-block');})()`);
  await evaluate(`groupFixture.search()`);
  await until(`document.querySelectorAll('.process-tool-row').length===9 && document.querySelectorAll('.tool-code-card').length===18`);
  await check('搜索跳转展开所有分组和内部工具',`[...document.querySelectorAll('.process-tool-group-heading, .process-tool-heading')].every(el=>el.getAttribute('aria-expanded')==='true')`);
  await check('保留所有工具的原始顺序',`[...document.querySelectorAll('.process-tool-row')].every((el,index)=>el.textContent.includes('rg --files example-'+index) && el.textContent.includes('result-'+index))`);
  await evaluate(`window.firstGroup=document.querySelector('.process-tool-group'); window.firstToolRow=document.querySelector('.process-tool-row'); true`);
  await evaluate(`document.querySelector('.process-tool-group-heading').click()`);
  await until(`document.querySelectorAll('.process-tool-group-list').length===2`);
  await check('各组可以独立折叠且不隐藏解释文字',`document.querySelector('.process-tool-group-heading').getAttribute('aria-expanded')==='false' && document.body.innerText.includes('检查步骤 1') && document.querySelectorAll('.process-tool-group-heading[aria-expanded="true"]').length===2`);
  await evaluate(`document.querySelector('.process-tool-group-heading').click()`);
  await until(`document.querySelectorAll('.process-tool-row').length===9`);
  await evaluate(`window.firstToolRow=document.querySelector('.process-tool-row'); true`);
  await evaluate(`groupFixture.comment()`);
  await until(`document.body.innerText.includes('已经完成检查，接下来修复问题。')`);
  await check('追加说明不会重挂载或收起已有分组',`firstGroup===document.querySelector('.process-tool-group') && firstToolRow===document.querySelector('.process-tool-row') && document.querySelector('.process-tool-heading').getAttribute('aria-expanded')==='true'`);
  await evaluate(`groupFixture.tool()`);
  await until(`document.querySelectorAll('.process-tool-group').length===4`);
  await check('说明后的工具创建独立新分组',`document.querySelectorAll('.process-tool-group-heading')[3].textContent.includes('1 项') && firstGroup===document.querySelector('.process-tool-group')`);
  await evaluate(`groupFixture.tool()`);
  await until(`document.querySelectorAll('.process-tool-group-heading')[3].textContent.includes('2 项')`);
  await check('流式追加只更新当前分组数量',`document.querySelectorAll('.process-tool-group').length===4 && document.querySelectorAll('.process-tool-group-heading')[0].textContent.includes('5 项')`);
  await evaluate(`document.querySelectorAll('.process-tool-group-heading')[3].click()`);
  await until(`document.querySelectorAll('.process-tool-group-heading')[3].getAttribute('aria-expanded')==='false'`);
  await evaluate(`groupFixture.tool()`);
  await until(`document.querySelectorAll('.process-tool-group-heading')[3].textContent.includes('3 项')`);
  await check('手动折叠后流式追加保持折叠',`document.querySelectorAll('.process-tool-group-heading')[3].getAttribute('aria-expanded')==='false'`);
  await evaluate(`groupFixture.diagnostic()`);
  await until(`document.querySelectorAll('.process-tool-group').length===5`);
  await check('错误工具独立计数，警告错误保留在组外',`document.querySelector('.process-tool-group-errors').textContent==='1 项失败' && document.querySelectorAll('.process-activity-warning').length===1 && document.querySelectorAll('.process-activity-error').length===1 && !document.querySelector('.process-tool-group .process-activity-error, .process-tool-group .process-activity-warning')`);
  await evaluate(`[...document.querySelectorAll('.process-tool-group-heading[aria-expanded="true"]')].forEach(button=>button.click())`);
  await until(`!document.querySelector('.process-tool-group-list')`);
  await check('全部工具组折叠仍显示说明和诊断',`document.body.innerText.includes('已经完成检查') && document.body.innerText.includes('provider retry warning') && document.body.innerText.includes('provider final error')`);
  const screenshot=await send('Page.captureScreenshot',{format:'png'});
  const screenshotPath=join(tmpdir(),'poem-sectioned-tool-groups-ui.png');
  writeFileSync(screenshotPath,Buffer.from(screenshot.result.data,'base64'));
  console.log(`SCREENSHOT ${screenshotPath}`);
  await evaluate(`groupFixture.finish()`);
  await until(`!document.querySelector('.reply-thinking-indicator')`);
  await check('回复完成只折叠工具，解释文字仍显示',`document.querySelector('.process-activity-heading').getAttribute('aria-expanded')==='true' && !document.querySelector('.process-tool-group-list') && document.body.innerText.includes('检查步骤 1')`);
  await evaluate(`groupFixture.persist()`);
  const previousPage=await evaluate(`groupFixture.pageId`);
  await send('Page.reload',{ignoreCache:true});
  await until(`Boolean(window.groupFixture && groupFixture.pageId!==${JSON.stringify(previousPage)} && document.querySelector('.process-activity-heading'))`);
  await check('重启恢复历史记录保留五个折叠分组和解释文字',`document.querySelectorAll('.process-tool-group').length===5 && !document.querySelector('.process-tool-group-list') && document.body.innerText.includes('已经完成检查') && document.querySelector('.process-activity-heading').getAttribute('aria-expanded')==='true'`);
  await evaluate(`groupFixture.search()`);
  await until(`document.querySelectorAll('.process-tool-row').length===13`);
  await check('历史记录搜索展开全部分组',`document.querySelectorAll('.process-tool-group-list').length===5`);
  await evaluate(`groupFixture.legacy()`);
  await until(`document.querySelectorAll('.process-tool-group').length===1`);
  await check('旧tool_uses记录仍按连续工具分组',`document.querySelector('.process-tool-group-heading').textContent.includes('9 项')`);
  await evaluate(`groupFixture.legacyBatch()`);
  await until(`document.querySelector('.process-tool-group-heading').textContent.includes('23 项')`);
  await check('旧版23项连续工具仍保留在同一组',`document.querySelectorAll('.process-tool-group').length===1`);
  await evaluate(`groupFixture.textOnly()`);
  await until(`document.body.innerText.includes('只有说明，没有工具调用。')`);
  await check('仅文字回复不创建空工具组',`document.querySelectorAll('.process-tool-group').length===0`);
  await evaluate(`groupFixture.batch(10)`);
  await until(`document.querySelectorAll('.process-tool-group').length===1`);
  await evaluate(`groupFixture.search()`);
  await until(`document.querySelectorAll('.process-tool-row').length===10`);
  await check('单组内部滚动范围有限',`(()=>{const el=document.querySelector('.process-tool-group-list');return el.clientHeight<=360 && el.scrollHeight>el.clientHeight;})()`);
  await evaluate(`window.tenToolGroup=document.querySelector('.process-tool-group'); document.querySelector('.process-tool-group-heading').click(); true`);
  await until(`!document.querySelector('.process-tool-group-list')`);
  await evaluate(`groupFixture.tool()`);
  await until(`document.querySelector('.process-tool-group-heading').textContent.includes('11 项')`);
  await check('第11项保留在同一组，组件和折叠状态不变',`document.querySelectorAll('.process-tool-group').length===1 && tenToolGroup===document.querySelector('.process-tool-group') && document.querySelector('.process-tool-group-heading').getAttribute('aria-expanded')==='false'`);
  await evaluate(`groupFixture.reset(); groupFixture.twoReplies()`);
  await until(`document.querySelectorAll('.process-tool-group').length===6`);
  await check('不同用户轮次各自保留分段分组',`document.querySelectorAll('[data-message-id="group-test"] .process-tool-group').length===3 && document.querySelectorAll('[data-message-id="next-assistant"] .process-tool-group').length===3`);
  await send('Emulation.setDeviceMetricsOverride',{width:360,height:640,deviceScaleFactor:1,mobile:false});
  await check('窄窗口分组不撑宽页面',`document.documentElement.scrollWidth<=360`);
  await evaluate(`groupFixture.reset(); groupFixture.activity()`);
  await until(`document.querySelectorAll('.process-tool-row').length===5`);
  await check('只为最下方仍在执行的工具标题扫光',`document.querySelectorAll('.process-tool-heading .activity-text-shimmer').length===1 && document.querySelector('.process-tool-heading .activity-text-shimmer').textContent==='阅读文件'`);
  await check('文字渐变扫光动画生效',`getComputedStyle(document.querySelector('.process-tool-heading .activity-text-shimmer')).animationName==='activity-text-sweep' && getComputedStyle(document.querySelector('.process-tool-heading .activity-text-shimmer')).backgroundImage.includes('linear-gradient')`);
  await check('底部显示单个思考提示和三个动态圆点',`document.querySelectorAll('.reply-thinking-indicator').length===1 && document.querySelector('.reply-thinking-indicator').textContent==='正在思考' && document.querySelectorAll('.reply-thinking-dots > span').length===3 && getComputedStyle(document.querySelector('.reply-thinking-dots > span')).animationName==='reply-thinking-dot'`);
  await evaluate(`groupFixture.answer()`);
  await until(`Boolean(document.querySelector('[data-search-source="answer"]'))`);
  await check('思考提示位于流式正文之后',`Boolean(document.querySelector('[data-search-source="answer"]').compareDocumentPosition(document.querySelector('.reply-thinking-indicator')) & Node.DOCUMENT_POSITION_FOLLOWING)`);
  await evaluate(`document.querySelector('.process-tool-group-heading').click()`);
  await until(`!document.querySelector('.process-tool-group-list')`);
  await check('折叠时仅总标题扫光',`document.querySelectorAll('.process-tool-group .activity-text-shimmer').length===1 && Boolean(document.querySelector('.process-tool-group-heading .activity-text-shimmer'))`);
  await evaluate(`document.querySelector('.process-tool-group-heading').click(); groupFixture.completeTool('active-read')`);
  await until(`document.querySelector('.process-tool-heading .activity-text-shimmer')?.textContent==='执行命令'`);
  await check('工具完成后扫光转移到仍在执行的工具',`document.querySelectorAll('.process-tool-heading .activity-text-shimmer').length===1`);
  await evaluate(`groupFixture.completeTool('active-shell')`);
  await until(`!document.querySelector('.process-tool-heading .activity-text-shimmer')`);
  await check('工具全部完成后仅保留底部思考动画',`!document.querySelector('.process-tool-group .activity-text-shimmer') && Boolean(document.querySelector('.reply-thinking-indicator'))`);
  await evaluate(`groupFixture.activity(); groupFixture.waitingPermission()`);
  await until(`Boolean(document.querySelector('.tool-status-badge[data-status="permission_requested"]'))`);
  await check('等待权限时不显示执行扫光',`!document.querySelector('.process-tool-heading .activity-text-shimmer')`);
  await evaluate(`groupFixture.activity()`);
  await until(`Boolean(document.querySelector('.process-tool-heading .activity-text-shimmer'))`);
  await send('Emulation.setEmulatedMedia',{features:[{name:'prefers-reduced-motion',value:'reduce'}]});
  await check('减少动态效果设置停用动画且文字保持可见',`[...document.querySelectorAll('.activity-text-shimmer, .reply-thinking-dots > span')].every(el=>getComputedStyle(el).animationName==='none') && getComputedStyle(document.querySelector('.activity-text-shimmer')).webkitTextFillColor!=='rgba(0, 0, 0, 0)'`);
  await send('Emulation.setEmulatedMedia',{features:[]});
  await check('窄窗口动态提示不撑宽页面',`document.documentElement.scrollWidth<=360`);
  await send('Emulation.setDeviceMetricsOverride',{width:900,height:700,deviceScaleFactor:1,mobile:false});
  await evaluate(`[...document.querySelectorAll('.process-tool-heading[aria-expanded="true"]')].forEach(button=>button.click())`);
  await until(`!document.querySelector('.process-tool-heading[aria-expanded="true"]')`);
  const activityScreenshot=await send('Page.captureScreenshot',{format:'png'});
  const activityScreenshotPath=join(tmpdir(),'poem-current-tool-activity-ui.png');
  writeFileSync(activityScreenshotPath,Buffer.from(activityScreenshot.result.data,'base64'));
  console.log(`SCREENSHOT ${activityScreenshotPath}`);
  await evaluate(`groupFixture.splitActivity(); groupFixture.search()`);
  await until(`document.querySelectorAll('.process-tool-group').length===2 && document.querySelectorAll('.process-tool-row').length===5`);
  await check('多个分组同时执行只为最下方工具扫光',`document.querySelectorAll('.process-tool-group .activity-text-shimmer').length===1 && document.querySelector('.process-tool-heading .activity-text-shimmer').textContent==='阅读文件'`);
  await evaluate(`document.querySelectorAll('.process-tool-group-heading')[1].click()`);
  await until(`document.querySelectorAll('.process-tool-group-heading')[1].getAttribute('aria-expanded')==='false'`);
  await check('折叠当前分组仅该组标题扫光',`document.querySelectorAll('.process-tool-group .activity-text-shimmer').length===1 && Boolean(document.querySelectorAll('.process-tool-group-heading')[1].querySelector('.activity-text-shimmer')) && document.body.innerText.includes('继续读取文件并核对运行结果。')`);
  await evaluate(`groupFixture.completeTool('active-read')`);
  await until(`document.querySelector('.process-tool-heading .activity-text-shimmer')?.textContent==='执行命令'`);
  await check('扫光跨分组转移，其他组折叠状态保持',`document.querySelectorAll('.process-tool-group .activity-text-shimmer').length===1 && document.querySelectorAll('.process-tool-group-heading')[1].getAttribute('aria-expanded')==='false'`);
  await evaluate(`groupFixture.batch(23); groupFixture.search()`);
  await until(`document.querySelectorAll('.process-tool-row').length===23`);
  await check('流式23项连续工具保持一组且无丢失',`document.querySelectorAll('.process-tool-group').length===1 && document.querySelector('.process-tool-group-heading').textContent.includes('23 项')`);
  await evaluate(`groupFixture.comment(); groupFixture.tool()`);
  await until(`document.querySelectorAll('.process-tool-group').length===2`);
  await check('超过十项后仍仅按解释文字分割',`document.querySelectorAll('.process-tool-group-heading')[0].textContent.includes('23 项') && document.querySelectorAll('.process-tool-group-heading')[1].textContent.includes('1 项') && document.body.innerText.includes('已经完成检查，接下来修复问题。')`);
  for(const status of ['complete','cancelled','error','interrupted']) {
    await evaluate(`groupFixture.activity(); groupFixture.setStatus(${JSON.stringify(status)})`);
    await until(`!document.querySelector('.reply-thinking-indicator')`);
    await evaluate(`groupFixture.search()`);
    await until(`document.querySelectorAll('.process-tool-row').length===5`);
    await check(`${status}状态停用所有活动动画，即使历史工具仍为running`,`!document.querySelector('.activity-text-shimmer, .reply-thinking-dots')`);
  }
  await evaluate(`groupFixture.pending()`);
  await until(`Boolean(document.querySelector('.reply-thinking-indicator'))`);
  await check('等待首个响应时只显示一个思考提示',`document.querySelectorAll('.reply-thinking-indicator').length===1 && !document.querySelector('.process-activity')`);
  await evaluate(`groupFixture.labels(); groupFixture.search()`);
  await until(`document.querySelectorAll('.process-tool-row').length===14`);
  await check('常用工具名称映射为中文动作',`[['CurrentTime','获取当前时间'],['TodoWrite','更新待办'],['Glob','查找文件'],['Write','写入文件'],['Read','阅读文件'],['NotebookEdit','编辑笔记本'],['Grep','搜索内容'],['ToolSearch','搜索工具'],['WebSearch','搜索网页'],['ReadAgentConversation','读取智能体对话'],['ListAgentChannels','查看智能体频道'],['PowerShell','执行 PowerShell 命令']].every(([name,label])=>document.querySelector('[data-tool-name="'+name+'"] .process-tool-heading').textContent.includes(label))`);
  await check('映射标题保留原始工具名提示和文件路径',`document.querySelector('[data-tool-name="Read"] .process-tool-name').title==='Read' && document.querySelector('[data-tool-name="Read"] .process-file-path').textContent==='notes/hello.txt' && document.querySelector('[data-tool-name="Glob"] .process-tool-name').title==='Glob'`);
  await check('未知及插件工具名称不被误映射',`document.querySelector('[data-tool-name="CustomTool"] .process-tool-name').textContent==='CustomTool' && document.querySelector('[data-tool-name="Read / custom_read"] .process-tool-name').textContent==='Read / custom_read' && groupFixture.label('constructor')==='constructor' && groupFixture.label('__proto__')==='__proto__'`);
  await evaluate(`[...document.querySelectorAll('.process-tool-heading[aria-expanded="true"]')].forEach(button=>button.click())`);
  await until(`!document.querySelector('.process-tool-heading[aria-expanded="true"]')`);
  const labelScreenshot=await send('Page.captureScreenshot',{format:'png'});
  const labelScreenshotPath=join(tmpdir(),'poem-tool-action-labels-ui.png');
  writeFileSync(labelScreenshotPath,Buffer.from(labelScreenshot.result.data,'base64'));
  console.log(`SCREENSHOT ${labelScreenshotPath}`);
  await evaluate(`groupFixture.language('en-US')`);
  await until(`document.querySelector('[data-tool-name="Read"] .process-tool-name').textContent==='Read file'`);
  await check('切换语言即时更新工具标题',`document.querySelector('[data-tool-name="Glob"] .process-tool-heading').textContent.includes('Find files') && document.querySelector('[data-tool-name="ToolSearch"] .process-tool-name').textContent==='Search tools' && document.querySelector('[data-tool-name="CustomTool"] .process-tool-name').textContent==='CustomTool'`);
  await evaluate(`groupFixture.language('zh-CN'); groupFixture.activity(); groupFixture.search()`);
  await until(`Boolean(document.querySelector('[data-tool-name="Read"] .activity-text-shimmer'))`);
  await check('运行中工具映射后仍保留状态和扫光',`document.querySelector('[data-tool-name="Read"] .activity-text-shimmer').textContent==='阅读文件' && Boolean(document.querySelector('[data-tool-name="Read"] [data-status="running"]'))`);
  await evaluate(`groupFixture.labels(); groupFixture.diagnostic(); groupFixture.search()`);
  await until(`Boolean(document.querySelector('[data-tool-name="Shell"] [data-status="error"]')) && document.body.innerText.includes('command failed')`);
  await check('失败工具保留错误状态和中文动作标题',`document.querySelector('[data-tool-name="Shell"] .process-tool-heading').textContent.includes('执行命令') && document.body.innerText.includes('command failed')`);
  if(exceptions.length)throw new Error(exceptions.join('\n'));
  console.log(`Sectioned tool groups: ${checks} checks passed`);
} finally {
  ws?.close();chrome.kill();vite.kill();await Promise.all(exits);
  if(dirname(resolve(profile))===profileParent && basename(profile).startsWith('poem-tool-group-')){
    try{rmSync(profile,{recursive:true,force:true,maxRetries:5,retryDelay:200});}catch{/* Chrome may still release profile. */}
  }
}
