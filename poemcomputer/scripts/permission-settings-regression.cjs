const { chromium } = require('C:/Users/ljs/.cache/codex-runtimes/codex-primary-runtime/dependencies/node/node_modules/playwright');
const assert = require('node:assert/strict');
(async () => {
 const browser = await chromium.launch({ executablePath: 'C:/Program Files/Google/Chrome/Application/chrome.exe', headless: true });
 try {
  const page = await browser.newPage({viewport:{width:1100,height:900}});
  page.on('pageerror', error => console.error('PAGE ERROR', error.message));
  await page.goto(`${process.env.PERMISSION_REGRESSION_BASE_URL || 'http://127.0.0.1:1437'}/settings-regression.html`);
  for (const [label, preset] of [['请求批准','ask_external'],['帮我批准','risk_only'],['完全访问权限','full_access']]) {
    const button = page.getByRole('button', {name:new RegExp('^'+label)});
    await button.click();
    await page.waitForFunction(preset => window.settingsTest.saved().sandbox.permissionPreset === preset, preset);
    await button.waitFor({state:'visible'});
    await page.waitForFunction(label => [...document.querySelectorAll('button')].some(button => button.textContent.startsWith(label) && !button.disabled), label);
    assert.equal(await button.getAttribute('aria-pressed'), 'true');
  }
  await page.getByRole('combobox').first().selectOption('deny');
  await page.waitForFunction(() => window.settingsTest.saved().permission_rules.some(rule => rule.tool_name === 'Read' && rule.behavior === 'deny'));
  assert.equal(await page.evaluate(() => window.settingsTest.saved().sandbox.permissionPreset), 'full_access');
  const rules = await page.evaluate(() => window.settingsTest.saved().permission_rules);
  assert(rules.some(rule => rule.tool_name === 'mcp__offline__modify' && rule.behavior === 'deny'));
  assert(rules.some(rule => rule.tool_name === 'mcp__restricted__*' && rule.behavior === 'deny'));
  await page.evaluate(() => window.settingsTest.concurrent());
  const merged = await page.evaluate(() => window.settingsTest.saved());
  assert.equal(merged.auto_persist_always_allow_terminal_commands, false);
  assert.equal(merged.permission_response_timeout_secs, 42);
  await page.getByRole('button',{name:'安全页',exact:true}).click();
  await page.getByRole('checkbox').nth(0).locator('..').click();
  await page.waitForFunction(() => window.settingsTest.saved().attachment_access_restricted === false);
  await page.getByRole('checkbox').nth(1).locator('..').click();
  await page.waitForFunction(() => window.settingsTest.saved().sandbox.enabled === true);
  if (!(await page.getByRole('checkbox').nth(2).isChecked())) await page.getByRole('checkbox').nth(2).locator('..').click();
  await page.waitForFunction(() => window.settingsTest.saved().sandbox.failIfUnavailable === true && window.settingsTest.saved().sandbox.allowUnsandboxedCommands === false);
  await page.getByRole('checkbox').nth(3).locator('..').click();
  await page.waitForFunction(() => window.settingsTest.saved().sandbox.allowUnsandboxedCommands === true && window.settingsTest.saved().sandbox.failIfUnavailable === false);
  await page.getByRole('checkbox').nth(1).locator('..').click();
  await page.waitForFunction(() => window.settingsTest.saved().sandbox.enabled === false);
  assert((await page.evaluate(() => window.settingsTest.calls.filter(call => call.command === 'save_config_to_workspace').length)) >= 4);
  await page.screenshot({path:'artifacts/permission-settings-regression.png',fullPage:true});
  console.log('PASS three preset selections, automatic tool-rule saves, workspace saves, concurrent field preservation, attachment and sandbox toggles');
 } finally {await browser.close();}
})().catch(error => {console.error(error);process.exitCode=1;});
