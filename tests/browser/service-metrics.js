'use strict';
const assert=require('node:assert/strict');
const {chromium,webkit}=require('playwright');
const base=process.env.CUDY_BROWSER_TEST_URL||'http://127.0.0.1:18247';
async function check(engine,label){
 const browser=await engine.launch({headless:true});
 try{
  const page=await browser.newPage({viewport:{width:390,height:844}});
  await page.goto(base+'/',{waitUntil:'domcontentloaded'});
  await page.waitForFunction(()=>typeof renderServiceState==='function');
  const result=await page.evaluate(()=>{
    const source=[
      {id:'d2k',name:'d2k',desc:'обход DPI',category:'d2k_doq',state:'running',running:true,
       enabled:true,protected:false,daemon:true,pid:812,processes:2,ram_mb:18.2,cpu_pct:1.3,uptime_sec:7200},
      {id:'doqd',name:'doqd',desc:'',category:'d2k_doq',state:'stopped',running:false,
       enabled:true,protected:true,daemon:true,pid:null,processes:0,uptime_sec:null}
    ];
    renderServiceState(source,false);
    const row=()=>document.querySelector('tr[data-service-row="d2k"]');
    const first=row();
    const text=first?.textContent||'';
    const controlActions=document.querySelectorAll('[data-action="start"],[data-action="stop"],[data-action="restart"],[data-action="toggle-autostart"]').length;
    renderServiceState(source,false);
    return {
      text,
      same:row()===first,
      controlActions,
      logButtons:document.querySelectorAll('tr[data-service-row] [data-action="logs"]').length,
      rows:document.querySelectorAll('tr[data-service-row]').length,
      stopped:document.querySelector('tr[data-service-row="doqd"]')?.textContent||'',
      overflow:document.documentElement.scrollWidth-document.documentElement.clientWidth
    };
  });
  assert.match(result.text,/PID 812/,label+' service PID');
  assert.match(result.text,/2 ч\. 0 мин\./,label+' service uptime');
  assert.match(result.text,/Работает/,label+' service state');
  assert.ok(result.same,label+' service rows must not be recreated on identical polls');
  assert.equal(result.controlActions,0,label+' control actions are disabled by default');
  assert.equal(result.logButtons,2,label+' log button stays available without control permission');
  assert.equal(result.rows,2,label+' every discovered service gets a row');
  assert.match(result.stopped,/Остановлена/,label+' stopped service state');
  assert.ok(result.overflow<=2,label+' no mobile document horizontal overflow');
  console.log('PASS '+label+' service table');
 }finally{await browser.close();}
}
(async()=>{await check(chromium,'Chromium');await check(webkit,'WebKit');})().catch(e=>{console.error(e);process.exitCode=1;});
