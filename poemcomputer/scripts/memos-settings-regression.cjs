const {chromium} = require('C:/Users/ljs/.cache/codex-runtimes/codex-primary-runtime/dependencies/node/node_modules/playwright');
const assert = require('node:assert/strict');
(async () => {
  const browser = await chromium.launch({executablePath:'C:/Program Files/Google/Chrome/Application/chrome.exe',headless:true});
  try {
    const page = await browser.newPage({viewport:{width:1100,height:1000}});
    const errors=[];page.on('pageerror',error=>errors.push(error.message));
    const url = `${process.env.MEMOS_REGRESSION_BASE_URL || 'http://127.0.0.1:1440'}/memos-dependencies-regression.html`;
    await page.goto(url);
    for (const name of ['Erlang','Java','Neo4j','PostgreSQL','Qdrant','RabbitMQ','Redis']) {
      const checkbox = page.getByRole('checkbox',{name:`启用 ${name}`,exact:true});
      await checkbox.waitFor(); assert.equal(await checkbox.isChecked(),false,`${name} defaults off`);
    }
    const toggle = async (label,key,value) => {
      const checkbox = page.getByRole('checkbox',{name:`启用 ${label}`,exact:true});
      await checkbox.setChecked(value);
      await page.waitForFunction(([key,value])=>window.memosTest.saved().memory_local_services?.[key] === value,[key,value]);
      await page.waitForFunction(() => !document.querySelector('fieldset')?.disabled);
    };
    await toggle('Neo4j','neo4j',true);
    assert.equal(await page.getByRole('checkbox',{name:'启用 Java',exact:true}).isChecked(),true);
    await toggle('Java','java',false);
    assert.equal(await page.getByRole('checkbox',{name:'启用 Neo4j',exact:true}).isChecked(),false);
    await toggle('RabbitMQ','rabbitmq',true);
    assert.equal(await page.getByRole('checkbox',{name:'启用 Erlang',exact:true}).isChecked(),true);
    await toggle('Erlang','erlang',false);
    assert.equal(await page.getByRole('checkbox',{name:'启用 RabbitMQ',exact:true}).isChecked(),false);
    await toggle('Redis','redis',true);
    await toggle('PostgreSQL','postgres',true);
    assert.equal(await page.evaluate(()=>window.memosTest.saved().memory_scheduler.enabled),false,'Redis must not enable the scheduler');
    await page.evaluate(()=>window.memosTest.reload());
    await page.getByRole('checkbox',{name:'启用 Redis',exact:true}).waitFor();
    assert.equal(await page.getByRole('checkbox',{name:'启用 Redis',exact:true}).isChecked(),true,'reload must restore the persisted flags');
    assert.equal(await page.getByRole('checkbox',{name:'启用 PostgreSQL',exact:true}).isChecked(),true);
    assert.equal(await page.evaluate(()=>Object.keys(window.memosTest.saved().memory_local_services).length),7);
    await page.evaluate(()=>window.memosTest.fail());
    await page.getByRole('checkbox',{name:'启用 Qdrant',exact:true}).click();
    await page.getByRole('alert').filter({hasText:'simulated save failure'}).waitFor();
    assert.equal(await page.getByRole('checkbox',{name:'启用 Qdrant',exact:true}).isChecked(),false);
    await toggle('Qdrant','qdrant',true);
    await toggle('Qdrant','qdrant',false);
    await page.getByRole('combobox',{name:'快捷切换记忆模式'}).selectOption('native');
    await page.getByRole('button',{name:'确认切换',exact:true}).click();
    await page.waitForFunction(()=>window.memosTest.saved().memory_mode==='native');
    await page.getByRole('button',{name:'关闭',exact:true}).click();
    assert.equal(await page.evaluate(()=>window.memosTest.saved().memory_local_services.redis),true);
    const commands = await page.evaluate(()=>window.memosTest.calls.map(call=>call.command));
    assert(!commands.some(command=>/start.*service|apply.*service|restart.*service/.test(command)),'settings edits must never launch daemons');
    assert.deepEqual(errors,[]);
    console.log('PASS seven defaults off, Java/Neo4j and Erlang/RabbitMQ dependencies, automatic persistence, Redis leaves scheduler disabled, save failure rollback, persisted mode switch, no process-start commands.');
  } finally {await browser.close();}
})().catch(error=>{console.error(error);process.exitCode=1;});
