const { chromium } = require('C:/Users/ljs/.cache/codex-runtimes/codex-primary-runtime/dependencies/node/node_modules/playwright');
const assert = require('node:assert/strict');
(async () => {
  const browser = await chromium.launch({executablePath:'C:/Program Files/Google/Chrome/Application/chrome.exe',headless:true});
  try {
    const page = await browser.newPage();
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.goto(`${process.env.PERMISSION_REGRESSION_BASE_URL || 'http://127.0.0.1:1439'}/permission-events-regression.html`);
    await page.waitForFunction(() => window.permissionEventsTest?.ready());
    await page.evaluate(() => {
      const test = window.permissionEventsTest;
      test.pending([{id:'unrelated',requestId:'unrelated',toolName:'Bash',parameters:{},reason:'unrelated'}]);
      for (let i=0;i<100;i++) {
        test.emit('query-event', {type:'permission_evaluation',requiresInteraction:false,toolUseId:`auto-${i}`});
        test.emit('permission-request', {requiresInteraction:false,toolUseId:`auto-${i}`});
        test.emit('query-event', {type:'permission_response',toolUseId:`auto-${i}`,behavior:'allow'});
      }
    });
    // Cross rendering turns: asserting only the final hidden state would miss a flash.
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    assert.deepEqual(await page.evaluate(() => window.permissionEventsTest.stats()), {pendingReads:0,dialogMounts:0,queued:0});
    assert.equal(await page.getByRole('dialog').count(),0);
    await page.evaluate(() => {
      const test = window.permissionEventsTest;
      test.pending([{id:'manual',requestId:'manual',toolName:'Bash',parameters:{command:'echo test'},reason:'manual approval',supportedDecisions:['allow','deny']}]);
      test.emit('permission-request',{requestId:'manual',toolName:'Bash',requiresInteraction:true});
    });
    await page.getByRole('dialog').waitFor({state:'visible'});
    await page.getByRole('button',{name:/^(允许|Allow)$/}).click();
    await page.getByRole('dialog').waitFor({state:'hidden'});
    assert.deepEqual(errors,[]);
    console.log('PASS 100 automatic approvals: zero pending reads, zero dialog mounts, zero flashes; genuine interactive request still displays and resolves.');
  } finally { await browser.close(); }
})().catch(error => {console.error(error);process.exitCode=1;});
