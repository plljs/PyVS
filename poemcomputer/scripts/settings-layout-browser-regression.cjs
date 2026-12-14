const assert=require('node:assert/strict');
const path=require('node:path');
const zh=require('../crates/poem-gui/ui/src/locales/zh-CN.json');
const {chromium}=require('C:/Users/ljs/.cache/codex-runtimes/codex-primary-runtime/dependencies/node/node_modules/playwright');
const label=key=>zh['settings.redesign.'+key];
(async()=>{
 const browser=await chromium.launch({executablePath:'C:/Program Files/Google/Chrome/Application/chrome.exe',headless:true});
 try {
 const page=await browser.newPage({viewport:{width:1440,height:1000}});const errors=[];page.on('pageerror',e=>errors.push(e.message));
 await page.goto('http://127.0.0.1:1441/settings-layout-regression.html');
 const modal=page.locator('.settings-modal-shell');await modal.waitFor();
 await page.locator('#default-work-directory').fill('D:/changed-settings-test');
 await page.locator('.settings-footer').getByRole('button',{name:label('discard'),exact:true}).click();
 assert.notEqual(await page.locator('#default-work-directory').inputValue(),'D:/changed-settings-test');
 await page.locator('.settings-navigation').getByRole('button',{name:zh['settings.search.appearance'],exact:true}).click();
 await page.locator('#appearance-chatSize').fill('19');
 await page.locator('.settings-footer').getByRole('button',{name:label('save'),exact:true}).click();
 await page.waitForFunction(()=>window.settingsTest.saved().appearance?.chatSize===19);
 assert(await modal.isVisible(),'Save should retain the settings page');
 await page.locator('#appearance-chatSize').fill('21');
 await page.locator('.settings-modal-shell').getByRole('button',{name:zh['settings.page.back'],exact:true}).click();
 await page.getByRole('alertdialog').waitFor();
 await page.getByRole('button',{name:label('keepEditing')}).click();
 assert.equal(await page.locator('#appearance-chatSize').inputValue(),'21');
 await page.locator('.settings-footer').getByRole('button',{name:label('discard'),exact:true}).click();
 assert.equal(await page.locator('#appearance-chatSize').inputValue(),'19');
 await page.locator('.settings-content').evaluate(el=>el.scrollTop=0);
 await page.screenshot({path:'C:/Users/ljs/.codex/visualizations/2026/10/29/01a1878f-69cb-7863-93b1-2fe09e38d8e6/settings-overview.png'});
 const search=page.getByRole('searchbox');
 await search.fill(zh['appearance.surface.backgroundOpacity']);
 await page.locator('.settings-search-result').filter({hasText:zh['appearance.surface.backgroundOpacity']}).first().click();
 await page.locator('#surface-background-opacity').waitFor({state:'visible'});
 assert(await page.locator('#surface-background-opacity').isDisabled());
 await page.locator('#surface-transparent').check();
 await page.locator('#surface-background-opacity').fill('0.3');
 await page.locator('.settings-footer').getByRole('button',{name:label('discard'),exact:true}).click();
 assert.equal(await page.locator('#surface-transparent').isChecked(),false);
 assert(await page.locator('.settings-page-outline button').count()>3);
 await page.keyboard.press('Control+f');
 assert(await search.evaluate(el=>document.activeElement===el));
 const last=page.locator('.settings-footer').getByRole('button',{name:label('save'),exact:true});
 await last.focus();await page.keyboard.press('Tab');
 assert(await search.evaluate(el=>document.activeElement===el),'Tab should wrap inside settings');
 await page.screenshot({path:'C:/Users/ljs/.codex/visualizations/2026/10/29/01a1878f-69cb-7863-93b1-2fe09e38d8e6/settings-appearance.png'});
 // All navigation entries remain reachable. Errors raised by intentionally unsupported mock commands are handled by the application.
 const navigation=page.locator('.settings-navigation button');assert.equal(await navigation.count(),12);
 for(let i=0;i<12;i++){await navigation.nth(i).click();await page.waitForTimeout(80);assert.equal(await page.locator('[data-settings-active="true"]').count(),1);}
 await page.locator('.settings-navigation').getByRole('button',{name:zh['settings.search.appearance'],exact:true}).click();
 for(const size of [{width:390,height:844},{width:768,height:700},{width:1100,height:760}]){
  await page.setViewportSize(size);await page.waitForTimeout(80);
  const box=await modal.boundingBox();assert(box.x>=0&&box.y>=0&&box.x+box.width<=size.width+1&&box.y+box.height<=size.height+1,JSON.stringify(box));
  assert(await page.locator('.settings-content').evaluate(el=>el.clientHeight>100),'Content must remain usable');
  assert(await modal.evaluate(el=>el.scrollWidth<=el.clientWidth+1),'Modal horizontal overflow');
  assert(await page.locator('.settings-content').evaluate(el=>el.scrollWidth<=el.clientWidth+1),'Content horizontal overflow');
 }
 await page.setViewportSize({width:390,height:844});await page.screenshot({path:'C:/Users/ljs/.codex/visualizations/2026/10/29/01a1878f-69cb-7863-93b1-2fe09e38d8e6/settings-mobile.png'});
 // Full-page settings use their own image layer; text and controls remain opaque.
 assert.equal(await modal.getAttribute('role'),'region');
 assert.equal(await page.locator('.settings-modal-overlay').count(),0);
 await page.evaluate(()=>{
   const image='data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jVioAAAAASUVORK5CYII=';
   window.settingsTest.store.getState().updateConfig({appearance:{surfaces:{dark:{settings:{image,imageOpacity:.35,fit:'repeat'}},light:{settings:{image,imageOpacity:.35,fit:'repeat'}}}}});
 });
 const background=await modal.evaluate(el=>{const layer=getComputedStyle(el,'::before');return {image:layer.backgroundImage,opacity:layer.opacity,repeat:layer.backgroundRepeat,textOpacity:getComputedStyle(el).opacity};});
 assert(background.image.includes('data:image/png;base64,'));
 assert.equal(background.opacity,'0.35');assert.equal(background.repeat,'repeat');assert.equal(background.textOpacity,'1');
 await page.locator('.settings-footer').getByRole('button',{name:label('save'),exact:true}).click();
 await page.waitForFunction(()=>window.settingsTest.saved().appearance?.surfaces?.dark?.settings?.imageOpacity===.35);
 await page.locator('.settings-back-button').click();
 await modal.waitFor({state:'detached'});
 assert(await page.getByRole('button',{name:'Open settings',exact:true}).isVisible());
 assert.deepEqual(errors,[]);
 console.log('PASS: navigation, save without closing, draft discard, close guard, search into collapsed sections, transparency controls, section shortcuts and responsive layout');
 }finally{await browser.close();}
})().catch(error=>{console.error(error);process.exitCode=1;});
