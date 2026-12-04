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
    const cells=first?[...first.children].map(cell=>cell.textContent.trim()):[];
    const controlActions=document.querySelectorAll('[data-action="start"],[data-action="stop"],[data-action="restart"],[data-action="toggle-autostart"]').length;
    renderServiceState(source,false);
    const stopped=document.querySelector('tr[data-service-row="doqd"]');
    return {
      cells,
      same:row()===first,
      controlActions,
      logButtons:document.querySelectorAll('tr[data-service-row] [data-action="logs"]').length,
      rows:document.querySelectorAll('tr[data-service-row]').length,
      stoppedCells:stopped?[...stopped.children].map(cell=>cell.textContent.trim()):[],
      stoppedProtected:/защищена/.test(stopped?.textContent||''),
      overflow:document.documentElement.scrollWidth-document.documentElement.clientWidth
    };
  });
  assert.ok(result.cells.length>=5,label+' service row has five cells');
  assert.match(result.cells[0],/d2k/,label+' service name cell');
  assert.match(result.cells[1],/Работает/,label+' service state cell');
  assert.match(result.cells[1],/2 ч\. 0 мин\./,label+' service uptime cell');
  assert.match(result.cells[2],/812/,label+' service PID cell');
  assert.match(result.cells[2],/2 проц\./,label+' service process count cell');
  assert.match(result.cells[3],/Включён/,label+' autostart cell');
  assert.match(result.cells[4],/Логи/,label+' log action cell');
  assert.ok(result.same,label+' service rows must not be recreated on identical polls');
  assert.equal(result.controlActions,0,label+' control actions are disabled by default');
  assert.equal(result.logButtons,2,label+' log button stays available without control permission');
  assert.equal(result.rows,2,label+' every discovered service gets a row');
  assert.match(result.stoppedCells[1],/Остановлена/,label+' stopped service state');
  assert.equal(result.stoppedCells[2],'—',label+' stopped service has no PID');
  assert.ok(result.stoppedProtected,label+' protected service is marked');
  assert.ok(result.overflow<=2,label+' no mobile document horizontal overflow');
  // Category chips and the search box must filter the rendered table.
  const filtered=await page.evaluate(()=>{
    servicesCache=[
      {id:'alpha',name:'alpha',desc:'',category:'network',state:'running',running:true,
       enabled:true,protected:false,daemon:true,pid:11,processes:1,uptime_sec:60},
      {id:'beta',name:'beta',desc:'',category:'extra',state:'running',running:true,
       enabled:true,protected:false,daemon:true,pid:12,processes:1,uptime_sec:60}
    ];
    renderServiceState(servicesCache,false);
    const rows=()=>document.querySelectorAll('tr[data-service-row]').length;
    const before=rows();
    document.querySelector('#servicecategories button[data-category="network"]').click();
    const network=rows();
    document.querySelector('#servicecategories button[data-category="all"]').click();
    const all=rows();
    const input=document.querySelector('#servicefilter');
    input.value='beta';
    input.dispatchEvent(new Event('input',{bubbles:true}));
    const searched=rows();
    input.value='';
    input.dispatchEvent(new Event('input',{bubbles:true}));
    return {before,network,all,searched,restored:rows()};
  });
  assert.equal(filtered.before,2,label+' both services rendered');
  assert.equal(filtered.network,1,label+' category chip filters the table');
  assert.equal(filtered.all,2,label+' "all" restores every row');
  assert.equal(filtered.searched,1,label+' search filters the table');
  assert.equal(filtered.restored,2,label+' clearing the search restores every row');
  console.log('PASS '+label+' service table');
 }finally{await browser.close();}
}
(async()=>{await check(chromium,'Chromium');await check(webkit,'WebKit');})().catch(e=>{console.error(e);process.exitCode=1;});
