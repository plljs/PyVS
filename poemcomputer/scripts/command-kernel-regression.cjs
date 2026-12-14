const {chromium}=require('C:/Users/ljs/.cache/codex-runtimes/codex-primary-runtime/dependencies/node/node_modules/playwright');
const assert=require('node:assert/strict');
(async()=>{ const browser=await chromium.launch({executablePath:'C:/Program Files/Google/Chrome/Application/chrome.exe',headless:true});
try {const page=await browser.newPage(); page.on('pageerror',e=>console.error(e.message)); await page.goto('http://127.0.0.1:1437/command-regression.html');
await page.waitForFunction(()=>window.commandTest.calls.some(c=>c.command==='list_gui_slash_commands'));
const input=page.locator('textarea');
async function submit(value){await input.fill(value);await input.press('Enter');await page.waitForFunction(()=>document.querySelector('textarea').value==='');}
for(const value of ['/config get model','/model new-model','/sandbox on','/mcp reconnect kicad','/tasks list']) await submit(value);
const host=await page.evaluate(()=>window.commandTest.calls.filter(c=>c.command==='execute_gui_slash_command').map(c=>[c.args.command,c.args.args]));
assert.deepEqual(host,[['config','get model'],['model','new-model'],['sandbox','on'],['mcp','reconnect kicad'],['tasks','list']]);
await submit('/continue restored'); await page.waitForFunction(()=>window.commandTest.current()==='restored');
await submit('/goal start verify'); await page.waitForFunction(()=>window.commandTest.prompts.includes('execute actual goal'));
await page.evaluate(()=>window.commandTest.querying(true)); await submit('/goal pause');
const last=await page.evaluate(()=>window.commandTest.calls.filter(c=>c.command==='execute_gui_slash_command').at(-1)); assert.equal(last.args.args,'pause');
await page.evaluate(()=>window.commandTest.querying(false)); await page.evaluate(()=>window.commandTest.noApi()); await submit('/goal status'); await input.fill('/nonexistent-command');await input.press('Enter');
assert.equal(await page.evaluate(()=>window.commandTest.prompts.length),1);
await page.screenshot({path:'artifacts/command-kernel-regression.png'});
console.log('PASS actual InputComposer argument routing, alias resume switching, goal execution, pause while busy and unknown-command rejection');
} finally {await browser.close();}})().catch(e=>{console.error(e);process.exitCode=1;});
