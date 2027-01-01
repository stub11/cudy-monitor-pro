'use strict';
const assert=require('node:assert/strict');
const {chromium,webkit}=require('playwright');
const base=process.env.CUDY_BROWSER_TEST_URL||'http://127.0.0.1:18247';
async function check(engine,label){
 const browser=await engine.launch({headless:true,...(label==='Chromium'&&process.env.CUDY_TEST_CHROMIUM_PATH?{executablePath:process.env.CUDY_TEST_CHROMIUM_PATH}: {})});
 try{
  const page=await browser.newPage({viewport:{width:390,height:844}});
  // Freeze API calls: this is a deterministic rendering fixture, not device data.
  await page.route('**/api/**',route=>route.abort());
  await page.goto(base+'/',{waitUntil:'domcontentloaded'});
  await page.waitForFunction(()=>typeof renderServiceState==='function');
  const result=await page.evaluate(()=>{
   const service={id:'d2k',name:'D2K',installed:true,desc:'',category:'d2k_doq',state:'stopped',running:false,enabled:true,daemon:true};
   const unknown={id:'mystery',name:'Mystery',installed:true,desc:'',category:'extra',state:'unknown',running:false,enabled:null,daemon:false};
   const absent={id:'doqd',name:'DoQ',installed:false,state:'unknown'};
   const render=(rows,scanStatus='complete')=>renderServiceState(rows,true,{manager:'entware',scanStatus});
   const content=()=>['servicebadges','servicebrief','servicerows'].map(id=>document.getElementById(id).textContent);
   document.body.classList.remove('telemetry-stale');
   render([service,unknown,absent]);
   const rowsBefore=content();
   const row=document.querySelector('[data-service-row="d2k"]');
   render([service,unknown,absent]);
   const stable=row===document.querySelector('[data-service-row="d2k"]');
   const unknownControls=[...document.querySelectorAll('[data-service-row="mystery"] [data-action]')].map(b=>b.dataset.action);
   render([unknown]);
   const afterRemoval=content();
   render([],'unavailable');
   return {rowsBefore,stable,unknownControls,afterRemoval,unavailable:content(),count:document.getElementById('servicescount').textContent,bulkDisabled:[...document.querySelectorAll('[data-bulk]')].every(b=>b.disabled)};
  });
  assert.ok(result.rowsBefore.every(t=>t.includes('D2K')&&t.includes('Остановлена')&&t.includes('Статус недоступен')&&!t.includes('DoQ')));
  assert.ok(result.stable);
  assert.deepEqual(result.unknownControls,['logs']);
  assert.ok(result.afterRemoval.every(t=>!t.includes('D2K')&&!t.includes('DoQ')));
  assert.match(result.unavailable[0],/Список служб недоступен/);
  assert.match(result.unavailable[1],/Список служб недоступен/);
  assert.match(result.count,/Список служб недоступен/);
  assert.ok(result.bulkDisabled);
  console.log('PASS '+label+' shared service discovery representations');
 }finally{await browser.close();}
}
(async()=>{await check(chromium,'Chromium');if(!process.env.CUDY_TEST_CHROMIUM_ONLY)await check(webkit,'WebKit');})().catch(e=>{console.error(e);process.exitCode=1;});
