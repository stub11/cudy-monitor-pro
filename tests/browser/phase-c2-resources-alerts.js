'use strict';
// C.2 contract fixtures only. No router operations, network probes or external publication.
const assert=require('node:assert/strict');
const {chromium,webkit}=require('playwright');
const path=require('node:path');
const base=process.env.CUDY_BROWSER_TEST_URL||'http://127.0.0.1:8238';
const output=process.env.CUDY_PHASE_C2_SCREENSHOTS;
const sizes=[[320,720],[390,844],[768,1024],[1440,900]];
const resource={cpu_pct:0,rss_mb:2.5,disk_bytes:1048576,sample_age_sec:0,quality:{cpu:'ok',rss:'ok',disk:'ok'},source:{cpu:'/proc/self/stat / /proc/stat',rss:'/proc/self/status',disk:'/proc/self/exe'},disk_scope:'running_executable_logical_bytes',package_bytes:null,data_bytes:null,logs_bytes:null};
const checks={cpu:'ok',ram:'ok',storage:'ok',dns:'unavailable',wan:'unavailable',logs:'unavailable'};
const item=(id,kind,state,title,value)=>({id,kind,severity:'warning',source:'Фикстура API',title,detail:'Условный факт только для теста интерфейса',state,since_sec:3,updated_sec:7,count:1,evidence:{value_pct:value,trigger_pct:90,recovery_pct:85}});
const list=[item('cpu','high_cpu','active','Условное превышение CPU',92),item('ram','high_ram','recovered','Условное восстановление RAM',80),item('storage','high_storage','unconfirmed','Условное хранилище',null)];
const fixtureAlerts={availability:'ok',sample_age_sec:0,checks,items:list};
async function run(engine,label){
 const browser=await engine.launch({headless:true});
 try{for(const [width,height] of sizes){
  const context=await browser.newContext({viewport:{width,height},deviceScaleFactor:1});
  const page=await context.newPage();const errors=[];page.on('pageerror',e=>errors.push(String(e)));
  try{
   const actual=await (await context.request.get(base+'/api/status')).json();
   let data={...actual};delete data.monitor_resources;delete data.alerts;
   let auth=false;
   await page.route('**/api/status',route=>route.fulfill(auth?{status:401,body:'{}'}:{status:200,json:data}));
   await page.goto(base+'/',{waitUntil:'domcontentloaded'});
   await page.waitForFunction(()=>document.querySelector('#online').textContent.includes('Работает'));
   assert.equal(await page.locator('#monitor-alerts').isVisible(),false,'no typed API, no synthetic alerts');
   assert.equal(await page.locator('#monitorcpu').textContent(),'Не измеряется');
   const refresh=async(next)=>{data={...actual,...next};await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());};
   await refresh({monitor_resources:resource,alerts:fixtureAlerts});
   assert.equal(await page.locator('#monitorcpu').textContent(),'0.0%');
   assert.equal(await page.locator('#monitorrss').textContent(),'2.50 МиБ');
   assert.equal(await page.locator('#monitordisk').textContent(),'1.00 МиБ');
   assert.match(await page.locator('#monitordisk').getAttribute('title'),/исполняемого файла/);
   assert.equal(await page.locator('#monitor-alerts details').count(),3);
   assert.match(await page.locator('#monitor-alerts-status').textContent(),/Активно: 1/);
   assert.match(await page.locator('[data-alert-id="storage"] .monitor-alert-cause').textContent(),/Текущее значение не подтверждено/);
   assert.match(await page.locator('[data-alert-id="cpu"] .monitor-alert-facts').textContent(),/Последнее изменение с запуска/);
   assert.match(await page.locator('#monitor-alerts-checks').textContent(),/DNS, WAN и системные журналы: проверка не выполнялась/);
   await page.locator('[data-alert-id="cpu"] summary').click();
   assert.equal(await page.locator('[data-alert-id="cpu"]').getAttribute('open'),'');
   assert.match(await page.locator('[data-alert-id="cpu"] .monitor-alert-detail').textContent(),/Причина не установлена/);
   assert.match(await page.locator('[data-alert-id="cpu"] .monitor-alert-detail').textContent(),/92%/);
   assert.match(await page.locator('[data-alert-id="cpu"] .monitor-alert-detail').textContent(),/только просмотр/);
   for(const theme of ['soft','dark']){
    await page.locator('[data-theme-choice="'+theme+'"]').click();
    const geometry=await page.evaluate(()=>{const root=document.documentElement;const strip=document.querySelector('.own-resource-strip'),panel=document.querySelector('#monitor-alerts');return {overflow:root.scrollWidth-root.clientWidth,strip:strip.scrollWidth-strip.clientWidth,alerts:panel.scrollWidth-panel.clientWidth};});
    assert.ok(geometry.overflow<=2&&geometry.strip<=2&&geometry.alerts<=2,label+' '+theme+' '+width+' '+JSON.stringify(geometry));
    if(output&&label==='Chromium'&&[390,1440].includes(width))await page.screenshot({path:path.join(output,theme+'-typed-fixture-'+width+'.png'),fullPage:true});
   }
   await refresh({monitor_resources:{...resource,cpu_pct:76},alerts:{...fixtureAlerts,items:[{...list[0],detail:'Обновлено: <img src=x onerror=alert(1)>',count:2},...list.slice(1)]}});
   assert.equal(await page.locator('[data-alert-id="cpu"]').getAttribute('open'),'');assert.equal(await page.locator('[data-alert-id="cpu"] img').count(),0);
   assert.match(await page.locator('[data-alert-id="cpu"] .monitor-alert-detail').textContent(),/<img src=x/);
   assert.equal(await page.locator('#monitorcpu').textContent(),'76.0%');
   await page.locator('[data-alert-id="cpu"] button').click();
   assert.equal(await page.locator('#processes').isVisible(),true,'read-only action navigates');
   if(await page.locator('#menutoggle').isVisible())await page.locator('#menutoggle').click();await page.locator('nav [data-page="overview"]').click();
   await refresh({monitor_resources:{...resource,cpu_pct:0,rss_mb:null,disk_scope:'whole_package',quality:{cpu:'warming',rss:'unavailable',disk:'ok'}},alerts:{...fixtureAlerts,availability:'partial',checks:{...checks,ram:'unavailable'},items:[]}});
   assert.equal(await page.locator('#monitorcpu').textContent(),'Накопление данных');
   assert.equal(await page.locator('#monitorrss').textContent(),'Нет данных');
   assert.equal(await page.locator('#monitordisk').textContent(),'Нет данных');
   assert.match(await page.locator('#monitor-alerts-status').textContent(),/Часть проверок недоступна/);
   await refresh({monitor_resources:{...resource,sample_age_sec:7},alerts:{...fixtureAlerts,sample_age_sec:7}});
   assert.equal(await page.locator('#monitorcpu').textContent(),'Данные устарели');
   assert.equal(await page.locator('#monitorrss').textContent(),'Данные устарели');
   assert.match(await page.locator('#monitor-alerts-status').textContent(),/Нет свежих данных/);
   await refresh({monitor_resources:resource,alerts:{...fixtureAlerts,items:[{...list[0],kind:'unknown'}]}});
   assert.equal(await page.locator('#monitor-alerts details').count(),0);
   assert.match(await page.locator('#monitor-alerts-status').textContent(),/Часть предупреждений не прочитана/);
   await refresh({monitor_resources:resource,alerts:{...fixtureAlerts,items:[]}});
   assert.match(await page.locator('#monitor-alerts-status').textContent(),/Нет активных предупреждений по трём проверкам/);
   await refresh({disk_total:10,disk_used:1,disk_pct:10.1,telemetry:{...actual.telemetry,disk:'ok'},monitor_resources:resource,alerts:fixtureAlerts});
   assert.equal(await page.locator('#disk').textContent(),'10.1%');
   await refresh({disk_total:10,disk_used:1,disk_pct:10.1,telemetry:{...actual.telemetry,disk:'stale'}});
   assert.equal(await page.locator('#disk').textContent(),'Данные устарели');
   assert.equal(await page.locator('#diskringvalue').textContent(),'—');
   auth=true;await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());
   assert.equal(await page.locator('#monitorrss').textContent(),'Нет свежих данных');
   assert.match(await page.locator('#monitor-alerts-status').textContent(),/Нет свежих данных/);
   assert.equal(await page.locator('#applyupdate').isDisabled(),true);
   assert.deepEqual(errors,[]);
   console.log('PASS '+label+' '+width+'x'+height+' typed zero/null/stale/401, known alert facts, unconfirmed/recovered, safe details, mutation-free navigation, redraw persistence, both themes, geometry');
  }finally{await context.close()}
 }}finally{await browser.close()}
}
(async()=>{await run(chromium,'Chromium');await run(webkit,'WebKit')})().catch(e=>{console.error(e);process.exitCode=1});
