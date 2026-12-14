const assert = require('node:assert/strict');
const { chromium } = require('C:/Users/ljs/.cache/codex-runtimes/codex-primary-runtime/dependencies/node/node_modules/playwright');
(async () => {
  const browser = await chromium.launch({executablePath:'C:/Program Files/Google/Chrome/Application/chrome.exe',headless:true});
  try {
    const page = await browser.newPage({viewport:{width:1100,height:850}});
    const errors = []; page.on('pageerror', e => errors.push(e.message));
    await page.goto('http://127.0.0.1:1440/settings-help-regression.html');
    let total = 0;
    for (const tab of ['general','security','appearance','memory','language','api','cache','directory','plugins']) {
      await page.evaluate(tab=>window.settingsTest.navigate(tab),tab);
      const panel = page.getByTestId('settings-panel');
      if (tab === 'api') await panel.getByRole('button',{name:'添加供应商'}).click();
      await page.waitForTimeout(150);
      const triggers = page.locator('[data-setting-help]:visible');
      const count = await triggers.count();
      assert(count > 0, `No help on ${tab}`);
      const checked = await panel.locator('input[type=checkbox]').evaluateAll(inputs=>inputs.map(input=>input.checked));
      const saved = await page.evaluate(()=>JSON.stringify(window.settingsTest.saved()));
      for (let index = 0; index < count; index++) {
        const trigger = triggers.nth(index);
        await trigger.click();
        const dialog = page.locator('dialog.settings-help-dialog');
        await dialog.waitFor({state:'visible'});
        assert((await dialog.locator('h3').innerText()).length > 0);
        assert((await dialog.locator('.settings-help-copy').innerText()).length > 30);
        const detail = await trigger.getAttribute('data-setting-help-detail');
        if (detail?.startsWith('appearance.numeric.')) assert((await dialog.innerText()).includes('可选范围'), 'numeric field fell back to generic help');
        if (detail === 'memory.scheduler.retrieval_interval') assert((await dialog.innerText()).includes('0 表示关闭定时检索'));
        if (tab === 'general' && index === 0) {
          for (const theme of ['light','dark']) {
            await page.evaluate(theme=>document.documentElement.setAttribute('data-theme',theme),theme);
            const contrast = await dialog.evaluate(element=>{
              const css=getComputedStyle(element);
              const light=color=>{ const values=color.match(/[\d.]+/g).slice(0,3).map(Number).map(value=>{value/=255;return value<=0.04045?value/12.92:((value+0.055)/1.055)**2.4;});return values[0]*0.2126+values[1]*0.7152+values[2]*0.0722; };
              const a=light(css.color),b=light(css.backgroundColor);return (Math.max(a,b)+0.05)/(Math.min(a,b)+0.05);
            });
            assert(contrast >= 4.5, `${theme} dialog text has poor contrast`);
            await page.screenshot({path:`artifacts/settings-help-dialog-${theme}-20261020.png`});
          }
          await page.evaluate(()=>document.documentElement.removeAttribute('data-theme'));
        }
        if (index % 2 === 0) await page.keyboard.press('Escape');
        else await dialog.getByRole('button',{name:'知道了',exact:true}).click();
        await dialog.waitFor({state:'detached'});
        assert(await trigger.evaluate(element=>document.activeElement === element), 'focus must return to trigger');
        total++;
      }
      assert.deepEqual(await panel.locator('input[type=checkbox]').evaluateAll(inputs=>inputs.map(input=>input.checked)), checked, 'help changed checkbox state');
      assert.equal(await page.evaluate(()=>JSON.stringify(window.settingsTest.saved())), saved, 'help persisted settings');
    }
    const keyboardTrigger=page.locator('[data-setting-help]:visible').first();
    await keyboardTrigger.focus();await page.keyboard.press('Enter');
    await page.locator('dialog.settings-help-dialog').waitFor({state:'visible'});
    await page.setViewportSize({width:390,height:700});
    const box=await page.locator('dialog.settings-help-dialog').boundingBox();
    assert(box.x>=0 && box.x+box.width<=390, 'help dialog overflows narrow viewport');
    await page.mouse.click(2,2);
    await page.locator('dialog.settings-help-dialog').waitFor({state:'detached'});
    assert.deepEqual(errors, []);
    console.log(`PASS ${total} rendered help buttons across nine real settings pages/dialogs; dialog content, Escape/close, focus return and no settings changes`);
  } finally { await browser.close(); }
})().catch(error=>{console.error(error);process.exitCode=1;});
