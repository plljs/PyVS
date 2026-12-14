const {chromium}=require('C:/Users/ljs/.cache/codex-runtimes/codex-primary-runtime/dependencies/node/node_modules/playwright');
const assert=require('node:assert/strict');
(async()=>{const browser=await chromium.launch({executablePath:'C:/Program Files/Google/Chrome/Application/chrome.exe',headless:true});try{
 const page=await browser.newPage();const errors=[];page.on('pageerror',error=>errors.push(error.message));
 await page.goto('http://127.0.0.1:1440/settings-parity-repair-regression.html');
 await page.getByRole('button',{name:'重置',exact:true}).click();
 await page.waitForFunction(()=>window.settingsTest.saved().sandbox.enabled===true);
 assert.deepEqual(await page.evaluate(()=>window.settingsTest.saved().sandbox),{enabled:true});
 await page.evaluate(()=>window.settingsTest.reload());
 assert.deepEqual(await page.evaluate(()=>window.settingsTest.store.getState().config.sandbox),{enabled:true});
 await page.getByRole('combobox',{name:'运行环境',exact:true}).selectOption('wsl');
 await page.getByRole('button',{name:'浅色',exact:true}).click();
 await page.waitForFunction(()=>window.settingsTest.saved().theme==='light');
 assert.equal(await page.evaluate(()=>window.settingsTest.saved().runtime_preferences.environment),'native');
 assert.equal(await page.evaluate(()=>window.settingsTest.store.getState().config.runtime_preferences.environment),'wsl');
 assert(!await page.evaluate(()=>window.settingsTest.calls.some(call=>call.command==='get_sandbox_settings')));
 assert.deepEqual(errors,[]);console.log('PASS real Security/General components: reset replaces old policy, reload keeps reset, theme autosave excludes runtime draft, security uses captured settings snapshot.');
}finally{await browser.close();}})().catch(error=>{console.error(error);process.exitCode=1;});
