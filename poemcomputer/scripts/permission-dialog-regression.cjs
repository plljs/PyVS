const { chromium } = require('C:/Users/ljs/.cache/codex-runtimes/codex-primary-runtime/dependencies/node/node_modules/playwright');
const assert = require('node:assert/strict');
const fs = require('node:fs');
(async () => {
  const browser = await chromium.launch({ executablePath: 'C:/Program Files/Google/Chrome/Application/chrome.exe', headless: true });
  try {
    const page = await browser.newPage();
    for (const viewport of [{width: 900, height: 700}, {width: 600, height: 400}, {width: 360, height: 640}]) {
      await page.setViewportSize(viewport);
      await page.goto(`${process.env.PERMISSION_REGRESSION_BASE_URL || 'http://127.0.0.1:1437'}/permission-regression.html`);
      const deny = page.getByRole('button', {name: /^(拒绝|permission\.deny)$/});
      const always = page.getByRole('button', {name: /^(始终允许|permission\.alwaysAllow)$/});
      await deny.waitFor();
      for (const locator of [deny, always]) {
        const bounds = await locator.boundingBox();
        assert(bounds && bounds.y >= 0 && bounds.y + bounds.height <= viewport.height, JSON.stringify({viewport,bounds}));
        await locator.click({trial: true});
      }
      await deny.click();
      await page.waitForFunction(() => window.permissionTest.state().requests.length === 1);
      assert.equal(await page.evaluate(() => window.permissionTest.calls[0].decision), 'deny');
      await page.evaluate(() => window.permissionTest.replay({id: 'late-event', requestId: window.permissionTest.calls[0].requestId, toolName: 'Bash', parameters: {}, reason: 'late'}));
      assert.equal(await page.evaluate(() => window.permissionTest.state().requests.length), 1);
      await always.click();
      await page.waitForFunction(() => window.permissionTest.state().requests.length === 0);
      assert.equal(await page.evaluate(() => window.permissionTest.calls[1].decision), 'always_allow');
      console.log('PASS actual pointer clicks and queue progression', viewport);
    }
    await page.evaluate(() => { window.permissionTest.setup(); window.permissionTest.fail(); });
    await page.getByRole('button', {name: /^(始终允许|permission\.alwaysAllow)$/}).click();
    await page.getByRole('alert').waitFor();
    assert.equal(await page.evaluate(() => window.permissionTest.state().requests.length), 2);
    await page.getByRole('button', {name: /^(拒绝|permission\.deny)$/}).click({trial: true});
    await page.screenshot({path: 'artifacts/permission-dialog-error.png'});
    console.log('PASS persistence failure remains visible and buttons are re-enabled');
  } finally { await browser.close(); }
})().catch(error => {console.error(error); process.exitCode=1;});

